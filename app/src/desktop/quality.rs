//! Live display settings. Keep rendering the current scene until the requested
//! pipelines, texture levels or replacement device have been prepared.
use super::*;
use crate::render::{LiveFilter, MipmapUpdate, MsaaUpdate, ToonUpdate};
use serde::Serialize;

#[derive(Clone,Copy,Debug,PartialEq,Default,Deserialize,Serialize)]
#[serde(rename_all="camelCase")]
pub(super) enum Device { #[default] Auto, Dx12, Vulkan, Software }
impl Device {
    pub fn specified()->Option<Self>{
        match std::env::var("M3WE_GPU").as_deref(){
            Ok("dx12")=>Some(Self::Dx12), Ok("vulkan")=>Some(Self::Vulkan),
            Ok("software")=>Some(Self::Software), Ok("auto")=>Some(Self::Auto),
            _=>None,
        }
    }
    pub fn create(self,quality:LiveQuality)->Result<Box<Renderer>>{
        let api=match self{
            Self::Dx12=>Some(wgpu::Backends::DX12),
            Self::Vulkan=>Some(wgpu::Backends::VULKAN),
            _=>None,
        };
        let adapter=if self==Self::Software{PreviewDevice::Software}else{PreviewDevice::Automatic};
        Renderer::create_with_api(Some(quality),adapter,api).map(Box::new)
    }
}

#[derive(Deserialize)]
#[serde(tag="kind",rename_all="camelCase")]
pub(super) enum Change {
    Msaa{enable:bool}, Filter{filter:LiveFilter}, Device{device:Device},
    Color{profile:crate::render::present::DisplayColor},
    Deform{enable:bool}, Toon, AutoToon, Refresh, Clear, ReloadTextures, Cap{pixels:u32},
    Springs{enable:bool}, Rays{enable:bool}, Dxr{style:crate::render::DxrStyle},
}

pub(super) enum Prepared {
    Msaa(MsaaUpdate), Levels(LiveFilter,MipmapUpdate), Springs((u64,u64)), RestoredSprings,
    Toon(u64,Option<PathBuf>,bool,ToonUpdate),
    Textures(u64,ToonUpdate),
    Device(Device,(u64,u64),Instant,Box<Renderer>),
}
#[derive(Default)]
pub(super) struct Live {
    pub device:Device,pub pending:bool,pub cpu_skin:bool,pub springs:bool,
    pub preparing_springs:bool,
    checked_springs:Option<(u64,u64)>,
    pub spring_count:u32,pub spring_updates:u64,pub spring_status:&'static str,
    pub rays:bool,pub ray_models:u32,pub ray_triangles:u64,
    // Keep a failed attempt local to the uploaded geometry and deformation plan.
    // A device, model or shadow change can make the same option usable again.
    pub spring_skip:Skip,
    pub ray_skip:Skip,
}

#[derive(Default)]
pub(super) struct Skip(Option<((u64,u64),Vec<bool>)>);
impl Skip {
    pub fn matches(&self,key:(u64,u64),mask:&[bool])->bool {
        self.0.as_ref().is_some_and(|(id,plan)|*id==key && plan==mask)
    }
    pub fn remember(&mut self,key:(u64,u64),mask:&[bool]){
        self.0=Some((key,mask.to_vec()));
    }
    pub fn clear(&mut self){self.0=None;}
}

fn requested(override_value:Option<&str>,saved:bool)->bool {
    match override_value {Some("on")=>true,Some("off")=>false,_=>saved}
}

impl Live {
    pub fn from_prefs(prefs:&stage::Prefs)->Self {
        let cpu_skin=match std::env::var("M3WE_DEFORM").as_deref(){
            Ok("cpu")=>true, Ok("gpu")=>false, _=>prefs.cpu_skin,
        };
        Self {
            cpu_skin,
            springs:requested(std::env::var("M3WE_GPU_CHAINS").ok().as_deref(),prefs.gpu_physics),
            rays:requested(std::env::var("M3WE_RAYS").ok().as_deref(),prefs.model_occlusion),
            ..Default::default()
        }
    }
    pub fn reset_support(&mut self) {
        self.spring_skip.clear();
        self.ray_skip.clear();
        self.spring_count=0;
        self.checked_springs=None;
        self.spring_updates=0;
        self.spring_status="";
        self.ray_models=0;
        self.ray_triangles=0;
    }
    pub fn use_springs(&self)->bool {
        self.springs && !self.cpu_skin && !self.preparing_springs && !matches!(self.spring_status,"vertices"|"unsupported")
    }
}

impl Editor {
    // Only user changes that reached the renderer are preferences. In particular,
    // diagnostic overrides, capability reductions and temporary fallbacks are not.
    fn store_graphics(&mut self) {
        if let Err(err)=self.prefs.save(){
            self.messages.push(if self.prefs.english(){format!("Could not save display settings. {err}")}
                else{format!("描画設定を保存できませんでした。{err}")});
        }
    }
    pub(super) fn quality_state(&self)->Value {
        let support=self.gpu.as_ref().and_then(|r|r.live_support());
        let job=&self.d().output;
        let path=job.toon_folder().as_deref().and_then(Path::to_str)
            .map(|name|name.strip_prefix(r"\\?\").unwrap_or(name));
        json!({"device":self.live.device,"profile":self.prefs.display_color,"busy":self.live.pending,"autoToon":job.auto_toon(),"toon":path,
            "deform":!self.live.cpu_skin, "models":self.gpu.as_ref().map_or(0,|gpu|gpu.gpu_actors()),
            "springs":self.live.springs,"preparingSprings":self.live.preparing_springs,"springCount":self.live.spring_count,
            "gpuBake":self.live.use_springs()&&self.owner==Some(self.d().mcp_id),
            "springUpdates":self.live.spring_updates,"springStatus":self.live.spring_status,
            "dxr":self.d().output.style.dxr,"dxrAvailable":self.gpu.as_ref().is_some_and(|r|r.supports_dxr()),
            "rays":self.live.rays,"rayModels":self.live.ray_models,"rayTriangles":self.live.ray_triangles,
            "accelerated":self.gpu.as_ref().filter(|_|!self.live.cpu_skin).map_or(0,
                |gpu|gpu.deformation_plan().into_iter().filter(|&on|on).count()),
            "memoryCap":self.memory.active().then(||self.memory.cap(self.prefs.preview_cap)),
            "support":support.map(|s|json!({"msaa":s.msaa,"aniso":s.anisotropy,"active":s.active}))})
    }
    fn background_quality(&mut self,op:impl FnOnce()->Result<Prepared>+Send+'static)->Result<()>{
        let tx=self.tx.clone();
        let session=self.dialog.as_ref().filter(|d|d.tool==dialog::Tool::Quality).map(|d|d.id.clone());
        std::thread::Builder::new().name("M3WE preview options".into()).spawn(move||{
            let _=tx.send(Mail::Quality(session,super::uploads::safely(op).map(Box::new)));
        })?;
        self.live.pending=true;
        Ok(())
    }
    // Restoring a preference must not stall the first visible frame. This
    // job only populates the device cache. It never writes preferences or
    // holds a binding to a project that could have been closed in the meantime.
    pub(super) fn restore_springs(&mut self){
        if !self.live.springs||self.live.cpu_skin||self.live.pending{return}
        let d=&self.tabs[self.index];
        let key=self.residency.key(d.mcp_id);
        if self.live.checked_springs==Some(key){return}
        let Some(gpu)=&mut self.gpu else{return};
        self.live.checked_springs=Some(key);
        if d.scene.actors.is_empty()||d.scene.actors.iter().any(|a|!a.motion.physics_off.is_empty()){return}
        // Unsupported models are handled by the normal per-scene fallback.
        let Ok(Some(prepare))=gpu.prepare_chain_pipelines(&d.scene) else{return};
        startup::mark("springs-start");
        match self.background_quality(move||{
            let result=prepare();
            startup::mark("springs-ready");
            result.map(|_|Prepared::RestoredSprings)
        }){
            Ok(())=>self.live.preparing_springs=true,
            Err(e)=>self.messages.push(format!("{e:#}")),
        }
    }
    fn set_springs(&mut self,enable:bool)->Result<()>{
        let d=&self.tabs[self.index];
        let gpu=self.gpu.as_mut().context("プレビューを準備中です")?;
        self.live.spring_count=if enable{gpu.try_chains(&d.scene,&gpu.deformation_plan())?}else{0};
        gpu.reset_chains();
        self.live.spring_skip.clear();
        self.live.springs=enable;
        self.live.checked_springs=Some(self.residency.key(d.mcp_id));
        self.live.spring_updates=0;
        self.live.spring_status="";
        self.prefs.gpu_physics=enable;
        Ok(())
    }
    pub(super) fn restore_display_settings(&mut self,saved:&stage::Prefs,live:(Device,bool,bool,bool))->Result<()>{
        let (device,cpu,springs,rays)=live;
        let device_changed=self.live.device!=device;
        let quality_changed=self.prefs.quality!=saved.quality;
        let toon_changed=self.gpu.as_ref().is_some_and(|g|g.shared_toon!=self.d().output.toon_source());
        let pipeline_changed=quality_changed||device_changed||toon_changed;
        let reset=pipeline_changed || (self.live.cpu_skin,self.live.springs,self.live.rays)!=(cpu,springs,rays);
        self.prefs.display_color=saved.display_color;
        self.prefs.preview_cap=saved.preview_cap;
        self.prefs.overlay=saved.overlay.clone();
        self.prefs.quality=saved.quality;
        self.prefs.cpu_skin=saved.cpu_skin;
        self.prefs.gpu_physics=saved.gpu_physics;
        self.prefs.model_occlusion=saved.model_occlusion;
        self.prefs.preview_device=saved.preview_device;
        if reset {
            self.live.reset_support();
            self.live.cpu_skin=cpu;
            self.live.springs=springs;
            self.live.rays=rays;
            if let Some(gpu)=&mut self.gpu{gpu.reset_chains();gpu.reset_rays();}
        }
        if device_changed {
            // Return to the original backend using the normal, asynchronous
            // device switch. Stale jobs from a cancelled dialog are ignored.
            self.live.device=device;
            self.invalidate_preview(self.d().mcp_id,false);
            self.display=None;
            if let Some(m)=&mut self.monitor {m.surface=None;}
            self.gpu=None;
        }else if pipeline_changed {
            if let Some(gpu)=&mut self.gpu{
                if let Some(task)=gpu.msaa_change(saved.quality.msaa){gpu.accept_msaa(task.prepare());}
                gpu.set_live_filter(saved.quality.filter);
            }
            if toon_changed{
                self.invalidate_preview(self.d().mcp_id,false);
            }
        }
        Ok(())
    }
    pub(super) fn quality_request(&mut self,change:Change)->Result<()>{
        ensure!(!self.live.pending,"前の描画設定を反映中です");
        let id=self.d().mcp_id;
        let d=&self.tabs[self.index];
        if let Change::Device{device}=change{
            ensure!(self.residency.available(),"プレビューを準備中です");
            if self.live.device==device&&self.gpu.is_some()&&self.display.is_some(){
                self.prefs.preview_device=device;
                self.store_graphics();
                return Ok(())
            }
            let key=self.residency.key(id);
            let quality=self.prefs.quality;
            let models=d.scene.actors.iter().map(|a|a.model.preview_copy()).collect::<Vec<_>>();
            let source=d.output.toon_source();
            return self.background_quality(move||{
                let start=Instant::now();
                let mut next=device.create(quality)?;
                next.shared_toon=source;
                next.upload(&models.iter().collect::<Vec<_>>())?;
                Ok(Prepared::Device(device,key,start,next))
            })
        }
        ensure!(self.owner==Some(id),"この作品のプレビューを準備中です");
        let gpu=self.gpu.as_mut().context("プレビューを準備中です")?;
        let support=gpu.live_support().context("プレビューの設定を利用できません")?;
        match change{
            Change::Color{profile}=>{
                let old=self.prefs.display_color;
                if old==profile{return Ok(())}
                self.prefs.display_color=profile;
                if self.play.is_none() && let Err(error)=self.display_current(){
                    self.prefs.display_color=old;
                    return Err(error);
                }
                self.store_graphics();
                Ok(())
            }
            Change::Cap{pixels}=>{
                ensure!(matches!(pixels,0|960|1440|1920|4096),"プレビューの長辺を確認してください");
                self.prefs.preview_cap=pixels;
                self.prefs.save()?;
                if self.play.is_none(){self.display_current()?;}
                Ok(())
            }
            Change::Springs{enable}=>{
                if enable{
                    ensure!(!self.live.cpu_skin,"GPU頂点変形を有効にしてください");
                    if let Some(prepare)=gpu.prepare_chain_pipelines(&d.scene)?{
                        let key=self.residency.key(id);
                        self.background_quality(move||{prepare()?;Ok(Prepared::Springs(key))})?;
                        self.live.preparing_springs=true;
                        return Ok(())
                    }
                }
                self.set_springs(enable)?;
                self.store_graphics();
                if self.play.is_none(){self.display_current()?;}
                Ok(())
            }
            Change::Dxr{style}=>{
                ensure!(style.strength.is_finite() && (0.0..=1.).contains(&style.strength),"反射の強さは0～100%の範囲で指定してください");
                ensure!(style.spread.is_finite() && (0.0..=0.1).contains(&style.spread) && matches!(style.samples,2|4|8|16),"影の柔らかさとサンプル数を確認してください");
                ensure!(!style.enabled()||gpu.supports_dxr(),"DXR 1.1 対応のGPUで DirectX 12 を選択してください");
                self.dm().set_dxr(style);
                if self.play.is_none(){self.display_current()?;}
                Ok(())
            }
            Change::Rays{enable}=>{
                ensure!(!enable||!self.live.cpu_skin,"GPU頂点変形を有効にしてください");
                let (models,triangles)=if enable {
                    match gpu.prepare_rays(&d.scene,&gpu.deformation_plan()){
                        Ok(counts)=>counts,
                        Err(err)=>{gpu.reset_rays();return Err(err)}
                    }
                }else{gpu.reset_rays();(0,0)};
                self.live.ray_skip.clear();
                self.live.rays=enable;
                self.live.ray_models=models;
                self.live.ray_triangles=triangles;
                self.prefs.model_occlusion=enable;
                self.store_graphics();
                if self.play.is_none(){self.display_current()?;}
                Ok(())
            }
            Change::Deform{enable}=>{
                ensure!(!enable||gpu.gpu_actors()>0,"このモデルでは GPU 頂点変形を利用できません");
                self.live.cpu_skin=!enable;
                self.live.reset_support();
                if !enable{gpu.reset_chains();gpu.reset_rays();}
                self.prefs.cpu_skin=!enable;
                self.store_graphics();
                if self.play.is_none(){self.display_current()?;}
                Ok(())
            }
            Change::Msaa{enable}=>{
                ensure!(!enable||support.msaa,"この環境ではアンチエイリアスを利用できません");
                let Some(task)=gpu.msaa_change(enable) else{return Ok(())};
                self.background_quality(move||Ok(Prepared::Msaa(task.prepare())))
            }
            Change::Filter{filter}=>{
                ensure!(support.supports(filter),"この環境では異方性フィルタリングを利用できません");
                if gpu.set_live_filter(filter){
                    self.prefs.quality.filter=filter;
                    self.store_graphics();
                    if self.play.is_none(){self.display_current()?;}
                    return Ok(())
                }
                let models=d.scene.actors.iter().map(|a|&a.model).collect::<Vec<_>>();
                let task=gpu.mipmap_request(&models).context("テクスチャを準備中です")?;
                self.background_quality(move||Ok(Prepared::Levels(filter,task.prepare())))
            }
            Change::Device{..}=>unreachable!(),
            Change::ReloadTextures=>{
                let models=d.scene.actors.iter().map(|a|&a.model).collect::<Vec<_>>();
                let task=gpu.reload_request(&models).context(if self.prefs.english(){"Textures are still loading."}else{"テクスチャを準備中です"})?;
                self.background_quality(move||Ok(Prepared::Textures(id,task.reload()?)))
            }
            Change::Toon|Change::AutoToon|Change::Refresh|Change::Clear=>{
                let auto=matches!(change,Change::AutoToon)
                    || (matches!(change,Change::Refresh) && d.output.auto_toon());
                let path=match change{
                    Change::Toon=>{
                        let mut picker=rfd::FileDialog::new().set_parent(&self.window)
                            .set_title(if self.prefs.english(){"Folder containing toon01.bmp – toon10.bmp"}else{"toon01.bmp ～ toon10.bmp のフォルダー"});
                        if let Some(dir)=d.output.toon_folder().as_ref(){picker=picker.set_directory(dir);}
                        let Some(dir)=picker.pick_folder() else{return Ok(())};
                        Some(dir)
                    }
                    _ if auto=>crate::project::find_toon(d.path.as_deref().or(d.imported_project.as_deref()),&d.scene.actors),
                    Change::Refresh=>Some(d.output.shared_toon.clone().context("トゥーンのフォルダーを選択してください")?),
                    _=>None,
                };
                let models=d.scene.actors.iter().map(|a|&a.model).collect::<Vec<_>>();
                let task=gpu.toon_request(&models).context("素材の転送中です")?;
                self.background_quality(move||{
                    let dir=path.map(|p|crate::project::toon_dir(&p)).transpose()?;
                    let update=task.prepare(crate::render::ToonSource::new(dir.clone(),auto))?;
                    Ok(Prepared::Toon(id,dir,auto,update))
                })
            }
        }
    }
    pub(super) fn quality_ready(&mut self,result:Result<Box<Prepared>>){
        self.live.pending=false;
        self.live.preparing_springs=false;
        if let Err(e)=result.and_then(|ready|self.apply_quality(*ready)){
            self.messages.push(format!("{e:#}"));
        }
        self.send_state();
    }
    fn apply_quality(&mut self,item:Prepared)->Result<()> {
        let persist=!matches!(item,Prepared::Toon(..)|Prepared::Textures(..)|Prepared::RestoredSprings);
        let id=self.d().mcp_id;
        let unavailable="表示中の作品が変わりました。もう一度お試しください";
        let renderer=||anyhow::anyhow!("描画装置が切り替わりました");
        match item {
            Prepared::RestoredSprings=>{},
            Prepared::Springs(key)=>{
                ensure!(self.residency.key(id)==key && self.owner==Some(id),"{unavailable}");
                self.set_springs(true)?;
            }
            Prepared::Msaa(update)=>{
                let gpu=self.gpu.as_mut().ok_or_else(renderer)?;
                ensure!(gpu.accept_msaa(update),"描画設定が変更されました");
                if let Some(view)=gpu.live_support(){self.prefs.quality.msaa=view.active.msaa;}
            }
            Prepared::Levels(filter,update)=>{
                let gpu=self.gpu.as_mut().ok_or_else(renderer)?;
                ensure!(gpu.accept_mipmaps(update,filter)?,"{unavailable}");
                self.prefs.quality.filter=filter;
            }
            Prepared::Textures(tab,update)=>{
                ensure!(id==tab&&self.owner==Some(tab),"{unavailable}");
                let gpu=self.gpu.as_mut().ok_or_else(renderer)?;
                ensure!(gpu.accept_toon(update),"{unavailable}");
                let (count,missing)=gpu.texture_counts;
                self.shot=None;
                self.messages.push(match (self.prefs.english(),missing){
                    (true,0)=>format!("Reloaded {count} {}.",if count==1{"texture"}else{"textures"}),
                    (false,0)=>format!("テクスチャを {count} 枚読み込み直しました。"),
                    (true,_)=>format!("Reloaded {count} {}. Could not load {missing} more.",if count==1{"texture"}else{"textures"}),
                    (false,_)=>format!("テクスチャを {count} 枚読み込み直しました。{missing} 枚は読み込めませんでした。"),
                });
            }
            Prepared::Toon(tab,dir,auto,update)=>{
                ensure!(id==tab&&self.owner==Some(tab),"{unavailable}");
                ensure!(self.gpu.as_mut().ok_or_else(renderer)?.accept_toon(update),"{unavailable}");
                let d=self.dm();
                d.set_shared_toon(dir,auto);
            }
            Prepared::Device(device,key,start,next)=>{
                ensure!(self.residency.key(id)==key,"{unavailable}");
                // Finish queued surface textures before DXGI releases its flip
                // chain. A still-live buffer prevents Vulkan from taking this HWND.
                let host=self.preview_window()?;
                if let Some(renderer)=self.gpu.as_ref(){
                    renderer.finish_presenting();
                }
                self.display=None;
                if let Some(m)=&mut self.monitor{m.surface=None;}
                if let Some(renderer)=self.gpu.as_ref(){
                    renderer.finish_presenting();
                }
                let open=|gpu:&Renderer|super::uploads::safely(|| Display::open(host.clone(),gpu,self.rect));
                match open(&next) {
                    Ok(display)=>self.display=Some(display),
                    Err(e)=>{
                        if let Some(old)=self.gpu.as_ref(){
                            self.display=Some(open(old).context("元の描画方式に戻せませんでした")?);
                        }
                        if self.play.is_none(){self.display_current()?;}
                        return Err(e.context(if self.prefs.english(){
                            "Could not switch renderers. The previous renderer is still in use."
                        }else{
                            "描画方式を切り替えられませんでした。引き続き元の描画方式を使います。"
                        }))
                    }
                }
                self.gpu=Some(*next);
                self.live.reset_support();
                self.live.device=device;
                self.prefs.preview_device=device;
                self.residency.reset_display(start);
                self.owner=Some(id);
                self.shot=None;
            }
        }
        if persist {self.store_graphics();}
        if self.play.is_none(){self.display_current()?;}
        else if self.shot.is_none(){self.draw(self.last_frame,true)?;}
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn desk_restores_preview_settings_and_accepts_existing_files(){
        let mut p:stage::Prefs=serde_json::from_str(r#"{"theme":2}"#).unwrap();
        assert_eq!(p.preview_device,Device::Auto);
        use crate::render::present::DisplayColor;
        assert_eq!(p.display_color,DisplayColor::Srgb);
        for (value,expected) in [("srgb",DisplayColor::Srgb),("displayP3",DisplayColor::DisplayP3),("rec709",DisplayColor::Rec709)] {
            let action=serde_json::json!({"kind":"color","profile":value});
            let Change::Color{profile}=serde_json::from_value(action).unwrap() else{panic!("display color request")};
            p.display_color=profile;
            let copy:stage::Prefs=serde_json::from_value(serde_json::to_value(&p).unwrap()).unwrap();
            assert_eq!(copy.display_color,expected);
        }
        assert!(!p.cpu_skin && !p.gpu_physics && !p.model_occlusion);
        p.gpu_physics=true;
        p.model_occlusion=true;
        p.cpu_skin=true;
        p.quality.msaa=false;
        p.quality.filter=LiveFilter::Anisotropic;
        p.preview_cap=1440;
        for mode in [Device::Dx12,Device::Vulkan,Device::Software,Device::Auto]{
            p.preview_device=mode;
            let q:stage::Prefs=serde_json::from_slice(&serde_json::to_vec(&p).unwrap()).unwrap();
            assert_eq!((q.theme,q.preview_device,q.cpu_skin,q.quality,q.preview_cap),(2,mode,true,p.quality,1440));
            assert!(q.gpu_physics && q.model_occlusion);
            assert!(requested(None,q.gpu_physics));
            assert!(!requested(Some("off"),q.model_occlusion));
            assert!(requested(Some("on"),false));
        }
    }
}
