//! GPU scene ownership is separate from document selection. Only geometry changes
//! invalidate a prepared scene. Keys and material controls are evaluated at display.
use super::*;
use crate::render::Uploaded;
use std::collections::BTreeMap;

type Key=(u64,u64);
pub(super) enum Ready {
    Device(Result<Box<Renderer>>,bool,bool),
    Display(Option<Box<Display>>),
    Scene(Key,Result<Box<Uploaded>>),
}

#[derive(Default)]
pub(super) struct Residency {
    epochs:BTreeMap<u64,u64>,
    // One handoff to the corresponding edit, never a persistent path cache.
    staged:Option<(Key,Arc<crate::render::ModelImages>)>,
    pub(super) starting:bool,
    pub(super) opening:bool,
    uploading:Option<Key>,
    requested:Option<Key>,
    start:Option<Instant>,
    pub failure:Option<String>,
    reused:bool,
    elapsed:Option<f64>,
    pub play:Option<(u64,Option<(u32,u32)>)>,
}
impl Residency {
    pub(super) fn stage_images(&mut self,id:u64,images:Option<Arc<crate::render::ModelImages>>){
        self.staged=images.map(|set|(self.key(id),set));
    }
    pub fn key(&self,id:u64)->Key{(id,self.epochs.get(&id).copied().unwrap_or(0))}
    pub fn available(&self)->bool{!self.starting&&!self.opening&&self.uploading.is_none()}
    pub fn reset_display(&mut self,start:Instant){
        self.failure=None;self.start=Some(start);self.elapsed=None;self.reused=false;
    }
}

type InitialHost=mpsc::Receiver<(WebviewWindow,tauri::PhysicalSize<u32>)>;

pub(super) fn start_device(device:quality::Device, quality:LiveQuality, tx:clock::Inbox, host:Option<InitialHost>)->Result<()> {
    std::thread::Builder::new().name("M3WE preview device".into()).spawn(move||{
        let mut result=safely(||device.create(quality));
        let fallback=result.is_err() && device!=quality::Device::Auto && quality::Device::specified().is_none();
        if fallback {
            result=safely(||quality::Device::Auto.create(quality));
        }
        startup::mark("device");
        // Open the surface concurrently with geometry/texture transfers. A
        // resize during first layout is handled by Display::acquire.
        let open=result.as_ref().ok().and_then(|gpu|{
            let (window,size)=host?.recv().ok()?;
            let rect=Rect{w:size.width,h:size.height,client_w:size.width,client_h:size.height,..Rect::default()};
            Some(Display::prepare(window,gpu,rect))
        });
        if tx.send(Mail::Preview(Ready::Device(result,open.is_some(),fallback))).is_ok() && let Some(open)=open {
            // If initial presentation failed, draw() will try the actual
            // panel bounds and report any error through the usual retry UI.
            let display=safely(open).ok().map(Box::new);
            let _=tx.send(Mail::Preview(Ready::Display(display)));
        }
    })?;
    Ok(())
}

pub(super) fn safely<T>(op:impl FnOnce()->Result<T>)->Result<T>{
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(op))
        .unwrap_or_else(|_|Err(anyhow::anyhow!("描画の準備が中断されました。もう一度お試しください")))
}
impl Editor {
    pub(super) fn preview_state(&self)->Value{
        let state=&self.residency;
        json!({"ready":self.owner==Some(self.d().mcp_id)&&self.shot.is_some(),
            "error":state.failure,"reused":state.reused,"ms":state.elapsed,
            "pending":state.play.is_some()})
    }
    pub(super) fn invalidate_preview(&mut self,id:u64,closing:bool) {
        #[cfg(all(feature="mme-runtime",any(windows,target_os="macos")))]
        self.scene_effects.forget(id);
        let state=&mut self.residency;
        if state.staged.as_ref().is_some_and(|((tab,_),_)|*tab==id){state.staged=None;}
        if closing {state.epochs.remove(&id);self.render_dirs.remove(&id);}
        else {*state.epochs.entry(id).or_default()+=1;}
        if let Some(g)=self.gpu.as_mut(){g.forget_tab(id);}
        if self.owner==Some(id){self.owner=None;self.shot=None;}
        if state.play.is_some_and(|(tab,_)|tab==id){state.play=None;}
        if state.requested.is_some_and(|(tab,_)|tab==id){
            state.requested=None;
            state.failure=None;
        }
    }
    pub(super) fn init_gpu(&mut self)->Result<()>{
        if self.residency.starting{return Ok(())}
        start_device(self.live.device,self.prefs.quality,self.tx.clone(),None)?;
        self.residency.starting=true;
        Ok(())
    }
    // One upload at a time. A rapid A → B → C can reuse A immediately if the
    // user returns while B is uploading. Stale completions never displace A.
    pub(super) fn ensure_preview(&mut self)->Result<bool>{
        let id=self.d().mcp_id;
        if self.owner==Some(id){
            return Ok(true)
        }
        self.shot=None;
        let state=&mut self.residency;
        let key=state.key(id);
        if state.requested!=Some(key) {
            state.requested=Some(key);
            state.elapsed=None;
            state.start=Some(Instant::now());
            state.reused=false;
            if self.gpu.is_some(){state.failure=None;}
            if state.play.is_some_and(|(tab,_)|tab!=id){state.play=None;}
        }
        if state.failure.is_some(){return Ok(false)}
        let Some(gpu)=self.gpu.as_mut() else{self.init_gpu()?;return Ok(false)};
        let d=&self.tabs[self.index];
        let toon=d.output.toon_source();
        if self.owner.is_some()||gpu.has_cached_tab(id){
            let outgoing=self.owner.take().map(|i|state.key(i));
            if gpu.switch_tab(outgoing,key,&toon){
                self.owner=Some(id);
                state.reused=true;
                return Ok(true)
            }
        }
        if d.scene.actors.is_empty(){
            gpu.shared_toon=toon;
            gpu.upload(&[])?;
            self.owner=Some(id);
            return Ok(true)
        }
        if state.uploading.is_some(){return Ok(false)}
        let models=d.scene.actors.iter().map(|a|&a.model).collect::<Vec<_>>();
        startup::mark("upload-start");
        let worker=gpu.tab_uploader(&models);
        let images=state.staged.take().and_then(|(target,set)|(target==key).then_some(set));
        let models=models.iter().map(|m|m.preview_copy()).collect::<Vec<_>>();
        let tx=self.tx.clone();
        std::thread::Builder::new().name("M3WE model transfer".into()).spawn(move||{
            let result=safely(||worker.with_images(images).prepare(&models.iter().collect::<Vec<_>>(),toon).map(Box::new));
            startup::mark("upload-finish");
            let _=tx.send(Mail::Preview(Ready::Scene(key,result)));
        })?;
        state.uploading=Some(key);
        Ok(false)
    }
    pub(super) fn received_preview(&mut self,event:Ready){
        if let Err(e)=self.activate_preview(event){
            self.residency.failure=Some(feedback::display(format!("{e:#}"),self.prefs.english()));
            self.residency.play=None;
            self.play=None;
            self.sync_audio();
        }else if self.residency.opening{
            // The first display completion will publish the usable preview.
            // Do not replace the whole workspace for an intermediate upload.
            return
        }
        self.send_state();
    }
    fn activate_preview(&mut self,event:Ready)->Result<()>{
        let id=self.d().mcp_id;
        match event {
            Ready::Device(result,opening,fallback)=>{
                self.residency.starting=false;
                self.residency.opening=opening;
                self.gpu=Some(*result?);
                if fallback {
                    self.live.device=quality::Device::Auto;
                    self.messages.push(if self.prefs.english(){
                        "The saved renderer is unavailable. Using automatic selection for this session."
                    }else{
                        "前回の描画方式が使えないため、今回は自動で選択しました。"
                    }.into());
                }
            }
            Ready::Display(display)=>{
                self.residency.opening=false;
                if !self.prefs.layout.detached.contains(&super::layout::Panel::View) {
                    self.display=display.map(|d|*d);
                }
            }
            Ready::Scene(key,result)=>{
                self.residency.uploading=None;
                if self.residency.key(id)==key{
                    if let Some(gpu)=&mut self.gpu && gpu.accept_upload(*result?){
                        self.owner=Some(id);
                    }
                }else if self.owner==Some(id){return Ok(())}
            }
        }
        self.display_current()?;
        self.try_deferred_play()
    }
    pub(super) fn try_deferred_play(&mut self)->Result<()>{
        if self.owner==Some(self.d().mcp_id) && self.shot.is_some()
            && let Some((id,span))=self.residency.play.take() && self.d().mcp_id==id{
            self.start_preview(span)?;
        }
        Ok(())
    }
    pub(super) fn preview_presented(&mut self) {
        #[cfg(m3we_ui_check)]
        super::editor_check::model_presented(self);
        if let Some(start)=self.residency.start.take(){
            self.residency.elapsed=Some(start.elapsed().as_secs_f64()*1000.);
            startup::mark("preview");
        }
    }
    pub(super) fn retry_preview(&mut self){
        self.residency.failure=None;
        self.residency.requested=None;
        if self.shot.is_none(){self.owner=None;}
    }
}
