use super::*;
use crate::export::{self,Format,Job,MatteMode,progress::{Feed,Reporter}};
use image::{ImageEncoder,RgbaImage};
use base64::{Engine,engine::general_purpose::STANDARD};

#[derive(Deserialize)]
#[serde(rename_all="camelCase")]
pub(super) struct Settings {
    width:u32,height:u32,start:u32,end:u32,fps:u32,scale:u32,format:Format,
    mode:String,ae_scene:bool,bitrate:u32,avi_limit:u32,mipmaps:bool,
    mattes:Vec<(usize,MatteMode)>,audio:bool,transparent:bool,simulate:bool,background:bool,
    #[serde(default)] ae_data:export::AeOptions,
    #[serde(default)] shadow_mattes:export::ShadowOutput,
    shadow:Option<export::ShadowPass>,
    #[serde(default)] maps:export::MapOutput,
    map:Option<export::RenderMap>,
    composite:Option<bool>,
    look:Option<crate::render::Look>,
    destination:Option<Destination>,
    // Set only from a grant made using the editor's native folder picker.
    #[serde(skip)] pub(super) client_dir:Option<PathBuf>,
    // Permission to omit only the drafts explicitly reviewed for this job.
    pending_review:Option<(String,u32,usize)>,
}
#[derive(Deserialize)]
struct Destination {
    directory:String,
    name:String,
}
pub(super) struct Active{
    client:bool,
    pub(super) owner:u64,
    pub(super) id:u64,
    cancel:Arc<AtomicBool>,
    pub(super) feed:Arc<Feed>,
    snapshot:bool,
    mode:Option<String>,
    settings:Option<Value>,
    name:String,
    total:u32,
}
pub(super) struct Finished{
    pub(super) id:u64,
    pub(super) path:Option<PathBuf>,
    preview:Option<export::PreviewFrame>,
    pub(super) frame:Option<String>,
}
impl Active{
    pub(super) fn status(&self)->Value{
        json!({"id":self.id,"owner":self.owner.to_string(),"total":self.total,"name":self.name,
            "mode":self.mode,"settings":self.settings,"preview":self.snapshot,"stopping":self.cancel.load(Ordering::Relaxed),"visible":self.feed.visible()})
    }
    pub(super) fn stop(&self){
        self.cancel.store(true,Ordering::Relaxed);
    }
}

impl Editor{
    pub(super) fn run_asset_export(&mut self, kind:&str, selection:Option<crate::ui::assign::model_export::Selection>)->Result<Value>{
        use crate::ui::assign::model_export::Review;
        let d=self.d();
        ensure!(self.exporting.is_none(),"現在の書き出しが終わるまでお待ちください");
        if kind=="credits" && d.credit_sheet[0].trim().is_empty(){
            return Ok(json!({"editCredits":d.mcp_id.to_string()}));
        }
        let mut prepared=None;
        if kind=="vmd" {
            ensure!(!d.has_drafts(),"未登録の編集を先に登録するか、取り消してください");
            if let Some(mut review)=Review::open(d)? {
                let Some(selection)=selection else {
                    return Ok(json!({"vmdReview":review.describe(d)}))
                };
                review.accept(selection)?;
                prepared=Some(crate::app::file_queue::FileOutput::model_vmd(d,Some(review.snapshot(d)?))?);
            } else {
                ensure!(selection.is_none(),"トラックが変わりました。書き出しを開き直してください");
            }
        } else {
            ensure!(selection.is_none(),"書き出し形式が変わりました");
        }
        self.save_asset(kind,prepared)?;
        Ok(self.snapshot())
    }
    pub(super) fn save_asset(&mut self,kind:&str,prepared:Option<crate::app::file_queue::FileOutput>)->Result<()>{
        use crate::{app::{file_queue::FileOutput,Cmd},project,camera_follow::vmd::CameraSnapshot};
        ensure!(self.exporting.is_none(),"現在の書き出しが終わるまでお待ちください");
        let d=self.d();
        let (action,ext)=match kind{
            "vmd"=>(Cmd::Vmd,"vmd"),"camera"|"outputCamera"=>(Cmd::CameraVmd,"vmd"),
            "pose"=>(Cmd::Vpd,"vpd"),"selection"=>(Cmd::SaveSelection,"vmd"),
            "vac"=>(Cmd::Vac,"vac"),"pmm"=>(Cmd::Pmm,"pmm"),"pmmCopy"=>(Cmd::PmmCopy,"pmm"),
            "credits"=>(Cmd::CreditText,"txt"),_=>anyhow::bail!("ファイル形式が不正です")
        };
        let en=d.english_ui;
        ensure!(!d.has_drafts()||matches!(action,Cmd::Vpd|Cmd::CreditText),"未登録の編集を先に登録するか、取り消してください");
        if kind=="outputCamera" && let Some(info)=crate::camera_follow::vmd::dissolve_notice(&d.scene,en) {
            let title=if en{"Camera dissolves in VMD"}else{"VMDのカメラ切り替え"};
            if rfd::MessageDialog::new().set_parent(&self.window).set_title(title).set_description(info)
                .set_buttons(rfd::MessageButtons::OkCancel).show()!=rfd::MessageDialogResult::Ok{return Ok(())}
        }
        if matches!(action,Cmd::PmmCopy){
            // Refuse ineligible documents before showing either file picker.
            crate::pmm_out::check_copy(d)?;
        }else if matches!(action,Cmd::Pmm){
            crate::pmm_out::check_scene(d)?;
        }
        if crate::gaze::vmd::active(&d.scene,d.actor)
            && (kind=="vmd" || (kind=="selection" && !crate::transfer::selection_options(d)?.0)) {
            let title=if en{"Gaze tracking in VMD"}else{"視線の追従とVMD出力"};
            let info=match (kind=="selection",en) {
                (true,true)=>"Only the selected keys will be saved. To include gaze tracking, export the entire model motion as VMD.".to_owned(),
                (true,false)=>"選択したキーだけを書き出します。視線の追従も含める場合は、モデル全体のモーションをVMDに書き出してください。".to_owned(),
                (false,true)=>format!("Gaze tracking will be converted to rotation keys on the affected bones at every frame from 0 to {}. The original keys in the project will stay unchanged.",d.scene.end),
                (false,false)=>format!("0～{} Fの各フレームで、視線の追従を対象ボーンの回転キーに変換します。作品内の元のキーは変わりません。",d.scene.end),
            };
            if rfd::MessageDialog::new().set_parent(&self.window).set_title(title).set_description(info)
                .set_buttons(rfd::MessageButtons::OkCancel).show()!=rfd::MessageDialogResult::Ok{return Ok(())}
        }
        if kind=="vmd" && d.scene.actors.get(d.actor).is_some_and(|a| a.accessory.iter().any(|k|k.parent.is_some())) {
            let title=if en{"Accessory motion"}else{"アクセサリのモーション"};
            if rfd::MessageDialog::new().set_parent(&self.window).set_title(title)
                .set_description(crate::track::accessory_vmd_note(en))
                .set_buttons(rfd::MessageButtons::OkCancel).show()!=rfd::MessageDialogResult::Ok{return Ok(())}
        }
        if ext=="pmm"{
            let mut info=crate::pmm_out::omissions(d);
            let omissions=!info.is_empty();
            if let Some(t)=crate::pmm_out::encoding_notice(d){info.push(t)}
            if !info.is_empty(){
                let title=if en{"Some settings cannot be saved in PMM"}else{"PMM にそのまま保存できない項目があります"};
                if omissions{
                    info.push(if en{"\nSave the project as .m3we to keep all settings."}
                        else{"\n現在の設定を残すには、作品を .m3we で保存してください。"}.into());
                }
                info.push(if en{"\nContinue exporting to PMM?"}else{"\nこのまま PMM に書き出しますか？"}.into());
                if rfd::MessageDialog::new().set_parent(&self.window).set_title(title).set_description(info.join("\n"))
                    .set_buttons(rfd::MessageButtons::OkCancel).show()!=rfd::MessageDialogResult::Ok{return Ok(())}
            }
        }
        let source=if matches!(action,Cmd::PmmCopy){
            let original=d.imported_project.as_deref().filter(|p|project::extension(p)=="pmm"&&p.is_file());
            if let Some(p)=original{Some(p.to_owned())}else{
                let Some(p)=self.picker(self.d(),"open")
                    .set_title(if en{"Source PMM"}else{"複製元のPMMを選択"}).add_filter("PMM",&["pmm"]).pick_file()else{return Ok(())};
                Some(project::local(&p,false)?)
            }
        }else{None};
        let stem=Path::new(&d.name).file_stem().unwrap_or_default().to_string_lossy();
        let dialog=self.picker(self.d(),"export").add_filter(ext.to_uppercase(),&[ext])
            .set_file_name(format!("{stem}_{:06}.{ext}",d.frame));
        let dialog=match source.as_deref().and_then(Path::parent){
            Some(dir)=>dialog.set_directory(dir),
            None=>dialog
        };
        let Some(mut path)=dialog.save_file()else{return Ok(())};
        if path.extension().is_none(){path.set_extension(ext);}
        ensure!(project::extension(&path)==ext,"{}",if en{format!("Use the .{ext} extension for this file.")}else{format!("ファイル名の末尾に .{ext} を付けてください。")});
        let path=project::local(&path,true)?;
        ensure!(!path.try_exists()?,if en{"A file or folder with that name already exists. Choose a different name."}else{"同じ名前のファイルまたはフォルダーがあります。別の名前を指定してください。"});
        let camera=if kind=="outputCamera"{Some(CameraSnapshot::output(d)?)}
            else if matches!(action,Cmd::CameraVmd|Cmd::SaveSelection){CameraSnapshot::new(d,matches!(action,Cmd::SaveSelection))?}else{None};
        let data=if camera.is_some(){None}
            else if prepared.is_some(){prepared}
            else if let Some(p)=source{Some(FileOutput::copy_of(d,p)?)}
            else{Some(FileOutput::snapshot(d,&action)?)};
        let owner=d.mcp_id;
        let name=d.name.clone();
        let total=if camera.is_some(){d.scene.end+1}else{data.as_ref().map_or(1,FileOutput::frames)};
        let stop=Arc::new(AtomicBool::new(false));
        self.ticket+=1;
        let id=self.ticket;
        let task=Active{client:false,owner,id,cancel:stop.clone(),feed:Arc::new(Feed::default()),snapshot:false,mode:None,settings:None,name,total};
        let tx=self.tx.clone();
        let window=self.window.clone();
        std::thread::Builder::new().name("M3WE asset export".into()).spawn(move||{
            let result=(||->Result<Finished>{
                ensure!(!stop.load(Ordering::Relaxed),"中止しました");
                let publish=|i:u32,n:u32|{
                    let _=window.emit("output-progress",json!({"id":id,"frame":i,"number":i,
                        "percent":i*100/n.max(1),"part":1,"parts":1,"canCancel":true}));
                };
                if let Some(vmd)=camera{
                    vmd.write(&path,&stop,publish)?;
                }else if let Some(file)=data{file.write_with_progress(&path,&stop,publish)?;}
                Ok(Finished{id,path:Some(path),preview:None,frame:None})
            })();
            let _=tx.send(Mail::Exported(result));
        })?;
        self.exporting=Some(task);
        Ok(())
    }
}

impl Settings {
    pub(super) fn build(&self,d:&Document)->Result<Job>{
        let mut j=d.job(&crate::app::Cmd::RenderJob);
        if d.is_sequence(){
            ensure!(self.mode!="ae","After Effects用データは元シーンから書き出してください");
            ensure!(self.maps.passes.is_empty()&&self.mattes.is_empty(),"マップとマットは元シーンから書き出してください");
            ensure!(j.reel.as_ref().is_some_and(|r|!r.spans.is_empty()),"シーケンスにシーンを配置してください");
            j.omit_scene_audio=!self.audio||!j.scene_sound();
        }
        j.width=self.width;j.height=self.height;
        if !d.is_sequence() && let Some(look)=self.look {j.style.look=look;}
        j.start=self.start;j.end=self.end;
        j.fps=self.fps;j.scale=self.scale;j.format=self.format;
        j.mattes=self.mattes.clone();
        j.shadow_mattes=self.shadow_mattes.clone();
        j.maps=self.maps.clone();
        j.ae_scene=self.ae_scene;
        j.ae_data=self.ae_data.clone();
        j.avi_limit=self.avi_limit;
        j.bitrate=self.bitrate;
        j.mipmaps=self.mipmaps;
        j.simulate_still=self.simulate;
        j.sequence=false;j.ae=false;
        match self.mode.as_str(){
            "movie"=>ensure!(j.format.movie(),"動画の形式を選択してください"),
            "still"|"sequence"=>{
                ensure!(!j.format.movie(),"画像の形式を選択してください");
                j.sequence=self.mode=="sequence";
                if !j.sequence{j.end=j.start;}
            }
            "ae"=>{
                j.ae=true;
                j.sequence=true;
                j.format=Format::Png;
                j.ae_ranges.clone_from(&d.work_ranges);
                if j.script_only(){
                    j.scale=1;j.mattes.clear();j.shadow_mattes=Default::default();j.maps=Default::default();
                    j.audio=None;j.use_plate=false;
                }
            }
            _=>anyhow::bail!("書き出しの種類を確認してください"),
        }
        if !self.audio||(!j.ae&&!j.format.movie()){j.audio=None;j.offset=0;}
        if self.composite==Some(false){j.compositing=Default::default();}
        j.use_plate &= self.background;
        j.transparent=self.transparent&&j.format.alpha()&&!j.use_plate;
        j.check(&d.scene)?;
        Ok(j)
    }
}
pub(super) fn image_url(p:&RgbaImage,side:u32,matte:bool)->Result<String>{
    let mut thumb=if p.width()>side||p.height()>side{
        let max=p.width().max(p.height());
        image::imageops::thumbnail(p,(p.width()*side/max).max(1),(p.height()*side/max).max(1))
    }else{p.clone()};
    for c in thumb.pixels_mut(){
        if matte{
            let alpha=c[3];
            *c=image::Rgba([alpha,alpha,alpha,255]);
        }else{
            c.0.swap(0,2);
            let a=u32::from(c[3]);
            if a>0&&a<255{
                for i in 0..3{c[i]=((c[i] as u32*255+a/2)/a).min(255) as u8;}
            }
        }
    }
    let mut bytes=Vec::new();
    image::codecs::png::PngEncoder::new(&mut bytes).write_image(&thumb,thumb.width(),thumb.height(),image::ExtendedColorType::Rgba8)?;
    Ok(format!("data:image/png;base64,{}",STANDARD.encode(bytes)))
}
impl Editor{
    // Only directories selected by the native picker, a project location, or
    // the last successful render can become the parent of a new output.
    fn render_dir(&self)->Option<&Path>{
        let d=self.d();
        let project=d.path.as_deref().or(d.imported_project.as_deref()).and_then(Path::parent);
        let last=self.prefs.export_dir.as_deref();
        self.render_dirs.get(&d.mcp_id).map(PathBuf::as_path).or_else(||
            if self.prefs.project_folders{project.or(last)}else{last.or(project)})
    }
    pub(super) fn pick_render_folder(&mut self)->Result<()>{
        let mut picker=self.picker(self.d(),"export").set_title(if self.prefs.english(){
            "Choose render destination"
        }else{"レンダリングの保存先を選択"});
        if let Some(dir)=self.render_dir().filter(|d|d.is_dir()){picker=picker.set_directory(dir);}
        if let Some(dir)=picker.pick_folder(){
            ensure!(dir.is_absolute()&&dir.is_dir(),"保存先のフォルダーを選択してください");
            self.render_dirs.insert(self.d().mcp_id,dir);
        }
        Ok(())
    }

    fn render_path(&self,dest:&Destination,folder:bool,ext:&str)->Result<PathBuf>{
        let en=self.prefs.english();
        let dir=self.render_dir().filter(|d|d.to_str()==Some(&dest.directory))
            .context(if en{"Choose a destination folder."}else{"保存先のフォルダーを選択してください。"})?;
        let name=&dest.name;
        let base=name.split('.').next().unwrap_or("").trim().to_ascii_uppercase();
        ensure!(!name.trim().is_empty()&&!name.ends_with([' ','.'])
            && !name.chars().any(|c|c.is_control()||r#"\/:*?"<>|"#.contains(c))
            && !matches!(base.as_str(),"CON"|"PRN"|"AUX"|"NUL"|"CONIN$"|"CONOUT$")
            && !(base.len()==4&&(base.starts_with("COM")||base.starts_with("LPT"))&&base.as_bytes()[3].is_ascii_digit()),
            "{}",if en{"Enter a valid file or folder name. Avoid reserved names, slashes and trailing spaces or periods."}else{"使用できるファイル名またはフォルダー名を入力してください。予約名やスラッシュ、末尾の空白やピリオドは使えません。"});
        let leaf=if folder||name.to_ascii_lowercase().ends_with(&format!(".{ext}")){name.clone()}else{format!("{name}.{ext}")};
        let path=dir.join(leaf);
        ensure!(path.parent()==Some(dir),if en{"Choose a file or folder inside the destination folder."}else{"選択した保存先の中にファイルまたはフォルダーを作成してください。"});
        ensure!(!path.try_exists()?,"{}",if en{"A file or folder with that name already exists. Choose a different name."}else{"同じ名前のファイルまたはフォルダーがあります。別の名前を指定してください。"});
        crate::project::local(&path,true)
    }
    pub(super) fn render_target(&self,settings:&Settings)->Result<Value>{
        let j=settings.build(self.d())?;
        let folder=j.uses_folder(&self.d().scene);
        let ext=if j.script_only(){"jsx"}else{j.format.ext()};
        let error=settings.destination.as_ref().and_then(|dest|self.render_path(dest,folder,ext).err());
        let space=j.storage(&self.d().scene,self.render_dir());
        Ok(json!({"folder":folder,"ext":ext,"space":space,"error":error.map(|e|feedback::display(format!("{e:#}"),self.prefs.english()))}))
    }

    pub(super) fn output_snapshot(&self)->Value{
        let d=self.d();
        let j=&d.output;
        let size=j.size(&d.scene);
        json!({"width":size.0,"height":size.1,"fps":j.fps,"scale":j.scale,"format":j.format,
            "directory":self.render_dir(),"result":self.last_render.as_ref().filter(|r|r["owner"]==d.mcp_id.to_string()),
            "mattes":j.mattes,"aeScene":j.ae_scene,"bitrate":j.bitrate,"aviLimit":j.avi_limit,
            "shadowMattes":j.shadow_mattes,"maps":j.maps,
            "mipmaps":j.mipmaps,"transparent":j.transparent,"simulate":j.simulate_still,
            "active":self.exporting.as_ref().map(Active::status),
            "hasPreview":self.rendered.as_ref().is_some_and(|(id,_)|*id==d.mcp_id)})
    }

    pub(super) fn export_scene(&mut self,settings:Settings,preview:bool,index:Option<u32>,target:Option<usize>)->Result<()>{
        ensure!(self.exporting.is_none(),"書き出し中です");
        let d=self.d();
        ensure!(!d.has_drafts() || settings.pending_review.as_ref().is_some_and(|(version,frame,count)|
            version==&d.version.to_string() && *frame==d.frame && *count==d.draft_count()),
            "書き出す前に、未登録の編集をキーに登録するか取り消してください");
        let j=settings.build(d)?;
        #[cfg(feature="mme-runtime")]
        let j={let mut job=j;self.scene_effects.authorize(&mut job);job};
        ensure!(!preview||!j.script_only(),"JSXのみの書き出しに画像プレビューはありません");
        let script_only=j.script_only();
        let shadow=settings.shadow;
        let map=settings.map;
        let client=settings.client_dir.is_some();
        let out=if preview{None}else if let Some(dir)=&settings.client_dir{
            let dir=crate::project::local_directory(dir).map_err(|_|anyhow::anyhow!("書き出し先を選び直してください"))?;
            let mut path=dir.join(format!("M3WE-{}",crate::project::guid()?));
            if !j.uses_folder(&d.scene){path.set_extension(j.format.ext());}
            ensure!(!path.try_exists()?,"保存先は使用中です");
            Some(crate::project::local(&path,true)?)
        }else if let Some(dest)=&settings.destination{
            let ext=if script_only{"jsx"}else{j.format.ext()};
            Some(self.render_path(dest,j.uses_folder(&d.scene),ext)?)
        }else{
            let folder=j.uses_folder(&d.scene);
            let stem=Path::new(&d.name).file_stem().unwrap_or_default().to_string_lossy();
            let mut dialog=self.picker(d,"export");
            let ext=if script_only{"jsx"}else{j.format.ext()};
            dialog=if folder{dialog.set_title(if d.english_ui{"Name a new output folder"}else{"新しい出力フォルダー名を指定"}).set_file_name(format!("{stem}-output"))}
                else{dialog.add_filter(ext.to_ascii_uppercase(),&[ext]).set_file_name(if j.still(){format!("{stem}_{:06}.{ext}",j.start)}else{format!("{stem}.{ext}")})};
            let Some(mut path)=dialog.save_file()else{return Ok(())};
            if !folder&&path.extension().is_none(){path.set_extension(ext);}
            let path=crate::project::local(&path,true)?;
            ensure!(!path.try_exists()?,"保存先は使用中です。新しい名前を指定してください");
            Some(path)
        };
        if let Some(path)=&out {
            j.storage(&d.scene,path.parent()).check(self.prefs.english())?;
        }
        let frame=index.unwrap_or_else(||j.nearest(d.frame)).min(j.count().saturating_sub(1));
        let version=d.mcp_id;
        let total=j.count();
        let name=d.name.clone();
        let scene=d.scene.clone();
        let mut cache=d.cache.clone();
        let feed=Arc::new(Feed::default());
        let stop=Arc::new(AtomicBool::new(false));
        self.ticket+=1;
        let id=self.ticket;
        let summary=out.as_ref().map(|path|{
            let (width,height)=j.size(&scene);
            let extra=j.mattes.iter().filter(|(_,mode)|*mode!=MatteMode::None).count()
                +j.shadow_mattes.layers(&scene).len()+j.maps.passes.len();
            json!({"file":path.file_name().unwrap_or_default().to_string_lossy(),"directory":path.parent(),
                "format":if script_only{"JSX".to_owned()}else if j.ae{"JSX + PNG".to_owned()}else if j.format==Format::Prores4444{
                    if j.transparent{"ProRes 4444 + Alpha".to_owned()}else{"ProRes 4444".to_owned()}
                }else if j.format==Format::Prores422Hq{"ProRes 422 HQ".to_owned()}else{j.format.ext().to_uppercase()},
                "start":j.start,"end":j.end,"fps":j.fps,"width":width,"height":height,
                "folder":j.uses_folder(&scene),"passes":extra})
        });
        #[cfg(feature="mme-runtime")]
        let j = {
            let mut job = j;
            crate::mme_portable::output::watch_stop(&mut job, &stop);
            job
        };
        let task=Active{client,owner:version,id,cancel:stop.clone(),feed:feed.clone(),snapshot:preview,
            mode:Some(settings.mode),settings:summary,name,total};
        let tx=self.tx.clone();
        let window=self.window.clone();
        std::thread::Builder::new().name("M3WE export".into()).spawn(move||{
            let result=(||->Result<Finished>{
                if let Some(path)=out{
                    let mut reporter=Reporter::new(&feed,&j,&scene);
                    let mut previous=None;
                    export::write_observed(&scene,&path,&j,&mut cache,|n,total,event|{
                        if stop.load(Ordering::Relaxed){return false}
                        reporter.publish(n,total,event);
                        if previous.is_none_or(|t:Instant|t.elapsed()>=Duration::from_millis(200)){
                            previous=Some(Instant::now());
                            let (state,picture)=feed.poll();
                            let img=picture.and_then(|p|image_url(&p.pixels,440,false).ok());
                            let _=window.emit("output-progress",json!({"id":id,"frame":state.frame,"number":state.ordinal,
                                "percent":state.percent,"part":state.part,"parts":state.parts,"canCancel":state.stage.accepts_cancel(),"img":img}));
                        }
                        true
                    })?;
                    Ok(Finished{id,path:Some(path),preview:None,frame:None})
                }else{
                    let render=export::preview_layer(&scene,&j,&mut cache,frame,target,shadow,map,|_|!stop.load(Ordering::Relaxed))?;
                    ensure!(!stop.load(Ordering::Relaxed),"プレビューを中止しました");
                    let url=image_url(&render.pixels,1280,target.is_some())?;
                    Ok(Finished{id,path:None,preview:Some(render),frame:Some(url)})
                }
            })();
            let _=tx.send(Mail::Exported(result));
        })?;
        if !preview && !client && let Some(dir)=self.render_dir().map(Path::to_owned){
            self.render_dirs.insert(version,dir);
        }
        self.exporting=Some(task);
        if !preview&&!script_only&&!client{
            self.dm().assign_render_layers(settings.mattes,settings.shadow_mattes,settings.maps);
        }
        Ok(())
    }
    pub(super) fn export_done(&mut self,result:Result<Finished>){
        let Some(task)=self.exporting.take()else{return};
        if task.client{
            let done=result.as_ref().is_ok_and(|v|v.id==task.id && v.path.is_some());
            self.access.complete_export(task.id,done,task.cancel.load(Ordering::Relaxed),result.as_ref().err());
            // A client polls the job. Do not steal focus, override a manual
            // export result or publish the destination in the editor's notices.
            self.send_state();
            return;
        }
        match result{
            Ok(done) if done.id==task.id=>{
                if let Some(path)=done.path{
                    self.prefs.export_dir=path.parent().map(Path::to_owned);
                    if let Err(e)=self.prefs.save(){self.messages.push(format!("{e:#}"))}
                    let text=if self.prefs.english(){"Export finished."}else{"書き出しが完了しました。"};
                    if let Some(mode)=&task.mode{
                        self.last_render=Some(json!({"id":task.id,"owner":task.owner.to_string(),"path":path,
                            "name":task.name,"mode":mode,"total":task.total,"settings":task.settings}));
                        let _=self.window.emit("render-finished",json!({"owner":task.owner.to_string(),"path":path}));
                    }else{
                        self.messages.push(format!("{text}　{}\n{}",task.name,path.display()));
                    }
                }else if let Some(frame)=done.preview{
                    if self.tabs.iter().any(|d|d.mcp_id==task.owner){
                        let _=self.window.emit("output-image",json!({"tab":task.owner.to_string(),
                            "frame":frame.time,"img":done.frame,"devices":frame.devices}));
                        self.rendered=Some((task.owner,frame));
                    }
                }
            }
            Err(_) if task.snapshot && task.cancel.load(Ordering::Relaxed)=>{},
            Err(e)=>{
                let english=self.prefs.english();
                let message=if task.cancel.load(Ordering::Relaxed){
                    if english{"Export cancelled.".to_string()}else{"書き出しを中止しました。".to_string()}
                }else{format!("{e:#}")};
                if !task.snapshot && task.mode.is_some(){
                    let event=json!({"owner":task.owner.to_string(),"message":feedback::display(message.clone(),english)});
                    if self.window.emit("render-interrupted",event).is_err(){self.messages.push(message)}
                }else{
                    self.messages.push(message)
                }
            }
            _=>{}
        }
        self.send_state();
    }
    pub(super) fn compare_output(&mut self)->Result<()>{
        let id=self.d().mcp_id;
        let (_,frame)=self.rendered.as_ref().filter(|(owner,_)|*owner==id).context("先にプレビューを作成してください")?;
        let Some(path)=self.picker(self.d(),"background").add_filter("Image",&["png","jpg","jpeg","bmp","tif","tiff","tga"]).pick_file()else{return Ok(())};
        let (image,mean)=frame.compare(&path)?;
        let _=self.window.emit("output-compare",json!({"tab":id.to_string(),"img":image_url(&image,1280,false)?,"delta":mean}));
        Ok(())
    }
}
