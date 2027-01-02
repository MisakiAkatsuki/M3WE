//! Tauri owns the native windows. Documents, history, the animation clock
//! and the renderer have one owner; the webview only sends editing intents.
use crate::{edit::Document, render::{Renderer, LiveQuality, PreviewDevice, present::{Display,Rect}}, track::Target};
use anyhow::{Result, Context, ensure};
use futures_channel::oneshot;
use serde::Deserialize;
use serde_json::{json,Value};
use std::{path::{Path,PathBuf}, sync::{Arc,mpsc, atomic::{AtomicBool,Ordering}}, time::{Instant,Duration}};
use tauri::{Manager, Emitter, WebviewWindow};
mod commands;
mod dialog;
mod feedback;
mod sequence;
#[cfg(windows)]
pub(crate) mod explorer;
mod composite;
mod native_menu;
mod help;
mod link_diagnostics;
mod encoder_settings;
mod access;
pub(crate) use access::register as register_mcp_tools;
mod handles;
mod objects;
mod attachment;
mod bakes;
#[cfg(windows)]
mod environment;
mod forces;
mod time;
#[cfg_attr(target_os = "macos", path = "../macos/clock.rs")]
mod clock;
mod library;
mod assets;
mod motion_audition;
mod collect;
mod relocation;
mod pmd;
mod keyframes;
mod audio;
mod backdrop;
mod capture;
#[cfg(all(feature="mme-runtime",any(windows,target_os="macos")))]
mod fx_editor;
mod color_check;
mod output;
mod model_add;
mod morph_gallery;
#[path = "../playback_prepare.rs"]
mod preparation;
mod bench;
pub(crate) use bench::{benchmark,capture_expressions,measure_ui};
mod tasks;
mod closing;
mod recovery;
mod updates;
mod snapshot;
mod stage;
mod uploads;
pub(crate) mod startup;
mod preferences;
mod quality;
mod memory;
mod layout;
mod screen;
use commands::Action;
#[cfg(m3we_ui_check)]
#[path = "../../scripts/editor_check.rs"]
mod editor_check;

pub(crate) fn product_version() -> String {
    format!("M3WE {}", updates::version_label(env!("CARGO_PKG_VERSION")))
}

pub(crate) fn prefers_english() -> bool {
    stage::Prefs::load(0, false).english()
}

static MAIN_WINDOW_NAME: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
    let name = product_version();
    if !cfg!(debug_assertions) { return name; }
    match env!("M3WE_DEV_REVISION") {
        "" => format!("{name} [Dev]"),
        id => format!("{name} [Dev {id}]"),
    }
});

fn main_window_title(project: &str, dirty: bool) -> String {
    format!("{project}{}  —  {}", if dirty { " *" } else { "" }, *MAIN_WINDOW_NAME)
}

#[test]
fn main_window_title_preserves_project_and_unsaved_marker() {
    let name = MAIN_WINDOW_NAME.as_str();
    let suffix = name.strip_prefix(&product_version()).unwrap();
    assert_eq!(suffix.starts_with(" [Dev"), cfg!(debug_assertions));
    if !cfg!(debug_assertions) { assert!(suffix.is_empty()); }
    assert_eq!(main_window_title("ライブ.m3we", false), format!("ライブ.m3we  —  {name}"));
    assert_eq!(main_window_title("New project", true), format!("New project *  —  {name}"));
}

type Reply=oneshot::Sender<std::result::Result<Value,String>>;
enum Mail {
    Recovery(recovery::Event),
    Screen(screen::Event),
    Client, Activity(String,bool),
    Edit { tab:Option<String>, action:Action, basis:Option<u64>, reply:Reply },
    CutImages { tab:String, revision:String, reply:oneshot::Sender<(Arc<crate::assembly::Reel>,(u32,u32))> },
    Dock(layout::Panel),
    Files{paths:Vec<PathBuf>,drop_window:Option<&'static str>},
    File {batch:assets::Batch,result:Result<assets::Item>},
    ModelCard(model_add::Ready),
    MorphImage(morph_gallery::Request),
    MotionPreview(motion_audition::Request),
    Review {tab:u64,ticket:crate::transfer::ReviewTicket,result:Result<crate::transfer::Plan>},
    Saved {id:u64,rev:u64,result:Result<()>,link_error:Option<String>},
    Audio {id:u64,ticket:u64,path:PathBuf,assign:bool,result:Result<crate::sound::Prepared>},
    Background{tab:u64,session:Option<String>,ready:Result<crate::ui::output_tools::ReadyBackdrop>},
    WorkReference{ticket:u64,ready:Result<(PathBuf,crate::export::Plate)>},
    Captured(Result<capture::Ready>),
    #[cfg(all(feature="mme-runtime",any(windows,target_os="macos")))]
    Fx { tab:String, request:Value, reply:Reply },
    #[cfg(all(feature="mme-runtime",any(windows,target_os="macos")))]
    FxReady(Box<fx_editor::Ready>),
    Catalog(Result<library::ResultSet>),
    Exported(Result<output::Finished>),
    Baked(bakes::Done),
    ChangedModel(relocation::Ready),
    Pmd(pmd::Response),
    FootChecked,
    Preview(uploads::Ready),
    Quality(Option<String>,Result<Box<quality::Prepared>>),
    InstallUpdate(updates::Shared, Reply),
    Shutdown,
    Quit,
}

#[derive(Clone)]
struct Bridge {
    tx:clock::Inbox,
}

#[tauri::command]
async fn perform(bridge:tauri::State<'_,Bridge>, tab:Option<String>, action:Action, basis:Option<u64>) -> std::result::Result<Value,String> {
    #[cfg(windows)]
    let diagnose=matches!(action,Action::Environment);
    let seek=matches!(action,Action::Seek{..});
    let expression=matches!(action,Action::Expression{..});
    if expression{startup::mark("expression-request");}
    if seek{startup::mark("seek-request");}
    let (reply,answer)=oneshot::channel();
    bridge.tx.send(Mail::Edit{tab,action,basis,reply}).map_err(|_|"編集処理は終了しました")?;
    let result=answer.await.map_err(|_|"編集結果を受け取れませんでした")?;
    #[cfg(windows)]
    if diagnose{
        let data=result?;
        return tauri::async_runtime::spawn_blocking(move||environment::report(data)).await.map_err(|e|e.to_string())
    }
    if seek{startup::mark("seek-reply");}
    if expression{startup::mark("expression-reply");}
    result
}

#[tauri::command]
async fn edit_fx(window:WebviewWindow,bridge:tauri::State<'_,Bridge>,tab:String,request:Value)->std::result::Result<Value,String>{
    #[cfg(all(feature="mme-runtime",any(windows,target_os="macos")))]
    {
        if window.label()!="main" && !(window.label()=="panel-view" && request["op"]=="input"){
            return Err("Main window only".into())
        }
        let (reply,rx)=oneshot::channel();
        bridge.tx.send(Mail::Fx{tab,request,reply}).map_err(|_|"Editor closed")?;
        rx.await.map_err(|_|"Effect interrupted".to_owned())?
    }
    #[cfg(not(all(feature="mme-runtime",any(windows,target_os="macos"))))]
    {
        let _=(window,bridge,tab,request);
        Err("FX is unavailable in this build".into())
    }
}

#[tauri::command]
async fn cut_images(bridge:tauri::State<'_,Bridge>,tab:String,revision:String,ids:Vec<u32>)->std::result::Result<Vec<Option<String>>,()>{
    if ids.is_empty()||ids.len()>6{return Err(())}
    let (reply,rx)=oneshot::channel();
    bridge.tx.send(Mail::CutImages{tab,revision,reply}).map_err(|_|())?;
    let (reel,size)=rx.await.map_err(|_|())?;
    tauri::async_runtime::spawn_blocking(move||
        crate::export::sequence_render::Player::cut_thumbnails(&reel,size,&ids)
    ).await.map_err(|_|())
}

#[tauri::command]
async fn remember(window:tauri::WebviewWindow,bridge:tauri::State<'_,Bridge>,tab:String,
                  inspect:Option<color_check::Source>)->std::result::Result<tauri::ipc::Response,String>{
    // Shift+F5 requests only a display image. The inspector can also request
    // a measured still or open an explicit local selection for comparison.
    if let Some(color_check::Source::Png{profile,english})=inspect{
        return color_check::compare_png(window,profile,english).await
    }
    let (tx,rx)=oneshot::channel();
    let action=Action::Capture{method:capture::Method::Reference(tx,inspect.is_some())};
    perform(bridge,Some(tab),action,None).await?;
    let bytes=rx.await.map_err(|_|"比較画像を作成できませんでした")?;
    Ok(tauri::ipc::Response::new(bytes))
}


pub(crate) fn run(paths:Vec<PathBuf>, theme:usize, windowed:bool, toon:Option<PathBuf>) -> Result<()> {
    run_engine(paths,theme,windowed,toon,None)
}
fn run_engine(paths:Vec<PathBuf>, theme:usize, windowed:bool, toon:Option<PathBuf>,bench:Option<bench::Session>) -> Result<()> {
    #[cfg(m3we_ui_check)]
    editor_check::check_profile(&paths)?;
    startup::begin();
    let (tx,rx)=clock::channel();
    let prefs=if bench.is_some(){stage::Prefs{theme,..Default::default()}}else{stage::Prefs::load(theme, windowed)};
    // Neither the adapter nor a local project needs a WebView or HWND.
    // Start both before Tauri waits for the browser and its render process.
    let device=quality::Device::specified().unwrap_or(prefs.preview_device);
    let (host,receiver)=mpsc::channel();
    let initial_device=uploads::start_device(device,prefs.quality,tx.clone(),Some(receiver));
    let paths=prefs.startup_paths(paths);
    let project=assets::preload(&paths);
    startup::mark("runtime");
    let bridge=Bridge {tx};
    let diagnostic=bench.is_some();
    let application=tauri::Builder::default()
        .manage(bridge.clone())
        .manage(native_menu::Bar::default())
        .manage(updates::Service::new(diagnostic))
        .invoke_handler(tauri::generate_handler![
            motion_audition::motion_preview,perform,remember,cut_images,edit_fx,
            native_menu::sync_menu,help::open_help,access::editing,access::mcp_command,
            updates::update_control,link_diagnostics::inspect_links,encoder_settings::video_encoder,
            morph_gallery::morph_image])
        .setup(move |app|{
            if updates::SUPPORTED {
                app.handle().plugin(tauri_plugin_updater::Builder::new().build())?;
            }
            let window=app.get_webview_window("main").context("ウィンドウを初期化できません")?;
            let _ = window.set_title(&MAIN_WINDOW_NAME);
            if !windowed {prefs.restore(&window)?;}
            let size=window.inner_size()?;
            if !prefs.layout.detached.contains(&layout::Panel::View) && size.width>=2 && size.height>=2 {
                let _=host.send((window.clone(),size));
            }
            drop(host);
            native_menu::listen(&window);
            #[cfg(all(windows,not(m3we_ui_check)))]
            if !diagnostic { explorer::attach(&window,bridge.tx.clone()); }
            let copy=window.clone();
            let app_handle=app.handle().clone();
            startup::mark("window");
            let tx=bridge.tx.clone();
            let worker=std::thread::Builder::new().name("M3WE editor".into()).spawn(move || {
                let mut editor=Editor::new(copy,prefs,tx);
                editor.tabs[0].preview_hz=editor.prefs.default_preview_hz;
                editor.tabs[0].mmd_keys=editor.prefs.mmd_keys;
                editor.tabs[0].english_names=editor.prefs.english_names;
                editor.tabs[0].english_ui=editor.prefs.english();
                editor.toon=toon;
                editor.live.device=device;
                match initial_device {
                    Ok(())=>editor.residency.starting=true,
                    Err(e)=>editor.messages.push(format!("{e:#}")),
                }
                editor.restore_panels();
                editor.target_image=bench.as_ref().and_then(bench::Session::resolution);
                let mut bench=bench;
                if let Some(job)=bench.as_mut(){job.attach(&mut editor);}
                editor.bench=bench;
                if !paths.is_empty() && let Err(e)=editor.open_batch(paths,project){editor.messages.push(format!("{e:#}"))}
                editor.run(rx);
            })?;
            app.manage(std::sync::Mutex::new(Some(worker)));
            window.on_window_event(move |e|{
                match e {
                    tauri::WindowEvent::DragDrop(tauri::DragDropEvent::Drop{paths,..})=>{
                        let _=bridge.tx.send(Mail::Files{paths:paths.clone(),drop_window:Some("main")});
                    }
                    tauri::WindowEvent::CloseRequested{api,..}=>{
                        if bridge.tx.send(Mail::Quit).is_ok(){api.prevent_close();}
                    }
                    tauri::WindowEvent::Destroyed=>{let _=bridge.tx.send(Mail::Shutdown);app_handle.exit(0);},
                    _=>{}
                }
            });
            window.show()?;
            startup::mark("shown");
            Ok(())
        });
    #[cfg(m3we_ui_check)]
    let application=application.on_page_load(editor_check::loaded);
    let application=application.build(tauri::generate_context!())?;
    if diagnostic {
        // Diagnostics still have to finish and publish their reports after close.
        let status=application.run_return(|_,_|{});
        ensure!(status==0,"検証画面が終了しました（{status}）");
    } else {
        #[cfg(windows)]
        application.run(|_,_|{});
        #[cfg(target_os = "macos")]
        application.run(|app,event| match event {
            tauri::RunEvent::Opened { urls } => {
                let files: Vec<_> = urls.into_iter().filter(|url| url.scheme()=="file" && url.host().is_none())
                    .filter_map(|url| url.to_file_path().ok()).collect();
                if !files.is_empty() {
                    let _=app.state::<Bridge>().tx.send(Mail::Files{paths:files,drop_window:None});
                    if let Some(window)=app.get_webview_window("main"){
                        let _=window.unminimize();
                        let _=window.set_focus();
                    }
                }
            }
            tauri::RunEvent::ExitRequested{code:None,api,..}=>{
                if app.get_webview_window("main").is_some() && app.state::<Bridge>().tx.send(Mail::Quit).is_ok(){
                    api.prevent_exit();
                }
            }
            _=>{}
        });
    }
    Ok(())
}

struct Play {
    origin:u32,
    resume_zero:bool,
    until:Option<u32>,
    epoch:Instant,
    from:f32,
    next:Instant,
    next_ui:Instant,
    visibility_check:Instant,
    minimized:bool,
}

struct Editor {
    sequence_player:crate::export::sequence_render::Player,
    access:access::Access,
    decision:Option<closing::Plan>,
    after_write:Option<closing::AfterWrite>,
    handles:handles::Handles,
    calculating:bakes::Jobs,
    change:relocation::Change,
    pmd:pmd::Pmd,
    expression:bool,
    expression_return:Option<u64>,
    motion_preview:Option<motion_audition::Player>,
    review_source:Option<(u64,u32)>,
    composite:composite::Session,
    library:library::Library,
    collection:collect::Session,
    face_lens:u8,
    last_png:Option<PathBuf>,
    #[cfg(all(feature="mme-runtime",any(windows,target_os="macos")))]
    fx_task:std::sync::Weak<AtomicBool>,
    #[cfg(all(feature="mme-runtime",any(windows,target_os="macos")))]
    scene_effects:fx_editor::Effects,
    exporting:Option<output::Active>,
    render_dirs:std::collections::BTreeMap<u64,PathBuf>,
    last_render:Option<Value>,
    rendered:Option<(u64,crate::export::PreviewFrame)>,
    shot:Option<capture::Shot>,
    capturing:u32,
    plate:crate::export::Plate,
    dialog:Option<dialog::Preview>,
    work_preview:backdrop::WorkPreview,
    recompose:bool,
    bench:Option<bench::Session>,
    target_image:Option<(u32,u32)>,
    memory:memory::PreviewMemory,
    audio:audio::Audio,
    tx:clock::Inbox,
    saving:std::collections::BTreeMap<u64,PathBuf>,
    recovery:recovery::History,
    loading:std::collections::BTreeSet<u64>,
    models:model_add::Session,
    gallery:Option<morph_gallery::Gallery>,
    ticket:u64,
    shutdown:bool,
    window: WebviewWindow,
    panel_names:std::collections::BTreeMap<layout::Panel,String>,
    tabs:Vec<Document>,
    index:usize,
    starter:bool,
    play:Option<Play>,
    rect:Rect,
    display:Option<Display>,
    display_detached:bool,
    gpu:Option<Renderer>,
    owner:Option<u64>,
    residency:uploads::Residency,
    start_preparation:Option<preparation::Pending>,
    prefetched:Option<u32>,
    live:quality::Live,
    messages:Vec<String>,
    prefs:stage::Prefs,
    toon:Option<PathBuf>,
    clipboard:Option<crate::sheet::Clipboard>,
    serial:u64,
    selection_source:Option<(u64,u64,u64,u32)>,
    connected:bool,
    last_frame:f32,
    rate:screen::Rate,
    monitor:Option<screen::Monitor>,
    last_title:String,
}

impl Editor {
    fn new(window:WebviewWindow,prefs:stage::Prefs,tx:clock::Inbox)->Self{
        let live=quality::Live::from_prefs(&prefs);
        Self{gallery:None,
            window,prefs,tx,dialog:None,plate:Default::default(),work_preview:Default::default(),sequence_player:Default::default(),recompose:false,bench:None,target_image:None,audio:Default::default(),saving:Default::default(),loading:Default::default(),models:Default::default(),ticket:0,shutdown:false,
             rate:Default::default(),monitor:None,
             handles:handles::Handles::initial(),
             recovery:Default::default(),
             access:Default::default(),
             decision:None,after_write:None,
             panel_names:Default::default(),
             residency:Default::default(),
             last_png:None,
             #[cfg(all(feature="mme-runtime",any(windows,target_os="macos")))]
             fx_task:Default::default(),
             #[cfg(all(feature="mme-runtime",any(windows,target_os="macos")))]
             scene_effects:Default::default(),
             start_preparation:None,prefetched:None,
             live,
             calculating:Default::default(),
             change:Default::default(),
             pmd:Default::default(),
            composite:Default::default(),
             motion_preview:None,
             expression:false,expression_return:None,review_source:None,face_lens:0,shot:None,capturing:0,
             library:Default::default(),
             collection:Default::default(),
             exporting:None,rendered:None,render_dirs:Default::default(),last_render:None,
             tabs:vec![Document::new_blank()],index:0,starter:true,play:None,rect:Rect::default(),
             memory:Default::default(),display:None,display_detached:false,gpu:None,owner:None,messages:vec![],toon:None,clipboard:None,serial:0,selection_source:None,connected:false,last_frame:0.,last_title:String::new()}
    }
    #[cfg(not(all(feature="mme-runtime",any(windows,target_os="macos"))))]
    fn fx_inputs(&self)->u8 { 0 }
    #[cfg(not(all(feature="mme-runtime",any(windows,target_os="macos"))))]
    fn has_scene_fx(&self)->bool { false }
    fn d(&self)->&Document{&self.tabs[self.index]}
    fn dm(&mut self)->&mut Document{&mut self.tabs[self.index]}
    fn add(&mut self,mut tab:Document) {
        self.cancel_grab();
        self.end_library_preview();
        self.play=None;
        self.residency.play=None;
        if let Some(path)=self.toon.as_ref(){tab.output.shared_toon=Some(path.clone());}
        tab.english_ui=self.prefs.english();
        tab.english_names=self.prefs.english_names;
        tab.mmd_keys=self.prefs.mmd_keys;
        tab.timeline.mode=crate::sheet::Mode::Graph;
        self.messages.extend(tab.import_notices());
        if self.starter && !self.d().dirty(){
            self.invalidate_preview(self.d().mcp_id,true);
            self.tabs[self.index]=tab;
        }
        else{self.index=self.tabs.len();self.tabs.push(tab);}
        self.starter=false;
        self.refresh_audio();
    }
    fn update_title(&mut self){
        let title=main_window_title(self.d().ui_title(),self.d().dirty());
        if self.last_title!=title && self.window.set_title(&title).is_ok() {self.last_title=title;}
        self.panel_titles();
        self.monitor_title();
    }
    fn send_state(&mut self){
        // Keep import notices until an actual subscriber requests its initial
        // state. Early device/file completions are part of that first reply.
        if !self.connected {return}
        self.update_title();
        let state=self.snapshot();
        let _=self.window.emit("workspace",&state);
    }
    fn problem(&mut self,e:anyhow::Error){
        self.play=None;
        self.residency.play=None;
        self.sync_audio();
        let _=self.window.emit("problem",feedback::display(format!("{e:#}"),self.prefs.english()));
    }
    fn handle(&mut self,msg:Mail) {
        if matches!(msg,Mail::Files{..}|Mail::File{..}|Mail::Audio{..}|Mail::Quit){self.cancel_grab();}
        match msg {
            #[cfg(all(feature="mme-runtime",any(windows,target_os="macos")))]
            Mail::Fx{tab,request,reply}=>self.edit_fx(&tab,request,reply),
            #[cfg(all(feature="mme-runtime",any(windows,target_os="macos")))]
            Mail::FxReady(ready)=>self.accept_fx(*ready),
            Mail::MorphImage(request)=>self.morph_image(request),
            Mail::CutImages{tab,revision,reply}=>{
                let d=self.d();
                if tab==d.mcp_id.to_string() && revision==d.changed.to_string() && d.is_sequence()
                    && let Some(reel)=&d.output.reel {
                    let _=reply.send((reel.clone(),d.output.size(&d.scene)));
                }
            }
            Mail::Edit{tab,action,basis,reply}=>{
                let detached=!self.prefs.layout.detached.is_empty()||self.monitor.is_some();
                let active=self.d().mcp_id.to_string();
                let result=if tab.as_ref().is_some_and(|t|t!=&active){
                    Err(anyhow::anyhow!("操作した作品のタブを選択し直してください"))
                }else{self.act_from(action,basis.filter(|v|!detached && *v==self.serial && self.connected))};
                self.update_title();
                if (detached || self.monitor.is_some() || !self.prefs.layout.detached.is_empty()) && let Ok(value)=&result{
                    if value.get("v").is_some() && value.get("tabs").is_some(){
                        let _=self.window.emit("workspace",value);
                    }else if let Some(tick)=value.get("tick"){
                        let _=self.window.emit("tick",tick);
                    }
                }
                let _=reply.send(result.map_err(|e|feedback::display(format!("{e:#}"),self.prefs.english())));
            }
            Mail::Screen(e)=>self.screen_event(e),
            Mail::Dock(panel)=>{
                // A secondary window may contain the native preview or the
                // editor that lent it the surface. Keep both until dismissal.
                if let Some(p)=&self.dialog {
                    if let Some(w)=self.window.get_webview_window(&p.window){let _=w.set_focus();}
                    return;
                }
                if !self.prefs.layout.detached.contains(&panel){return}
                if let Err(e)=self.edit_layout(layout::Change::Return{panel}){self.problem(e);}
                self.send_state();
            }
            Mail::Files{paths,drop_window}=>{
                #[cfg(windows)]
                if drop_window.is_none() {
                    if self.window.is_minimized().unwrap_or(false) {let _=self.window.unminimize();}
                    let _=self.window.set_focus();
                }
                if self.decision.is_some(){let _=self.window.set_focus();return}
                if self.pmd.open(){self.problem(anyhow::anyhow!("PMDの編集画面を閉じてから素材を追加してください"));return;}
                self.play=None;self.residency.play=None;self.sync_audio();
                let result=if let Some(window)=drop_window {
                    self.dropped_files(window,paths)
                }else if let Some(p)=&self.dialog{
                    if let Some(w)=self.window.get_webview_window(&p.window){let _=w.set_focus();}
                    Err(anyhow::anyhow!(if self.prefs.english(){"Close the settings dialog before opening a file."}else{"設定画面を閉じてからファイルを開いてください。"}))
                }else{self.queue_files(paths)};
                if let Err(e)=result{self.problem(e);}
                self.send_state();
            }
            Mail::File{batch,result}=>{
                self.loaded(batch,result);
                self.send_state();
            }
            Mail::ModelCard(ready)=>self.receive_model_card(ready),
            Mail::MotionPreview(request)=>self.preview_motion(request),
            Mail::Review{tab,ticket,result}=>{
                if let Some(d)=self.tabs.iter_mut().find(|d|d.mcp_id==tab){
                    if let Err(e)=ticket.finish(d,result){self.messages.push(format!("{e:#}"));}
                    self.send_state();
                }
            }
            Mail::Recovery(event)=>self.recovery_event(event),
            Mail::Saved{id,rev,result,link_error}=>{
                let ok=result.is_ok();
                if let Some(detail)=link_error{
                    self.messages.push(format!("作品は保存しましたが、AE連携のエフェクトを更新できませんでした。 / Project saved, but After Effects settings could not be updated. {detail}"));
                }
                if let Some(path)=self.saving.remove(&id){
                    match result{
                        Ok(())=>if let Some(d)=self.tabs.iter_mut().find(|d|d.mcp_id==id){
                            d.did_save(path,rev);
                            if !d.dirty(){self.recovery.clear(d.recovery_id);}
                        },
                        Err(e)=>self.messages.push(format!("{e:#}"))
                    }
                }
                if let Err(e)=self.try_close(Some((id,ok))){self.problem(e);}
                if !self.shutdown{self.send_state();}
            }
            Mail::Shutdown=>self.shutdown=true,
            Mail::Captured(result)=>self.finish_capture(result),
            Mail::Catalog(result)=>self.catalog_result(result),
            Mail::Exported(result)=>self.export_done(result),
            Mail::Baked(done)=>self.receive_bake(done),
            Mail::ChangedModel(done)=>self.change_received(done),
            Mail::Pmd(done)=>self.receive_pmd(done),
            Mail::FootChecked=>self.send_state(),
            Mail::Client=>self.process_client(),
            Mail::Activity(label,busy)=>self.access.update_activity(label,busy),
            Mail::Preview(event)=>self.received_preview(event),
            Mail::Quality(session,result)=>{
                if session.is_some()&&session.as_ref()!=self.dialog.as_ref().map(|p|&p.id){
                    self.live.pending=false;
                    self.live.preparing_springs=false;
                    self.send_state();
                }else{self.quality_ready(result);}
            }
            Mail::WorkReference{ticket,ready}=>self.finish_reference(ticket,ready),
            Mail::Background{tab,session,ready}=>{
                if let Some(ticket)=session {
                    let Some(p)=self.dialog.as_mut().filter(|p|p.id==ticket) else{return};
                    p.pending=false;
                }
                if let Some(i)=self.tabs.iter().position(|d|d.mcp_id==tab){
                    let active=i==self.index;
                    let outcome=ready.and_then(|r|self.tabs[i].accept_background(r,active.then_some(&mut self.plate)))
                        .and_then(|_|if active{self.display_current()}else{Ok(())});
                    if let Err(e)=outcome{self.messages.push(format!("{e:#}"))}
                    else{if active{self.starter=false;}self.refresh_media_review(tab);}
                    self.send_state();
                }
            }
            Mail::Audio{id,ticket,path,assign,result}=>self.audio_ready(id,ticket,path,assign,result),
            Mail::InstallUpdate(service, reply)=>{
                let _=reply.send(self.install_update(service));
            }
            Mail::Quit=>{
                if let Some(p)=&self.dialog{
                    if let Some(w)=self.window.get_webview_window(&p.window){let _=w.set_focus();}
                    return;
                }
                self.play=None;
                self.residency.play=None;
                self.sync_audio();
                if self.decision.is_some(){let _=self.window.set_focus();return}
                if let Err(e)=self.prepare_save(closing::Goal::Quit){self.problem(e);}
                if !self.shutdown{self.send_state();}
            }
        }
    }
    fn run(&mut self,rx:mpsc::Receiver<Mail>){
        let timer=clock::Clock::new();
        if self.bench.is_none() && let Err(e)=self.recovery.start(self.tx.clone()) {
            self.messages.push(if self.prefs.english(){format!("Automatic recovery is unavailable. Save your project manually.\n{e}")}
                else{format!("復旧用の自動保存を開始できませんでした。作品を手動で保存してください。\n{e}")});
        }
        while !self.shutdown {
            if self.bench.is_some()&&self.play.is_none(){
                self.check_bench();
                if self.shutdown{break}
            }
            let mut idle = if self.play.is_none() && self.dialog.is_none() { self.prepare_playback_if_idle() } else { None };
            if let Some(wait) = self.maintain_preview_memory() {
                idle = Some(idle.map_or(wait, |other| other.min(wait)));
            }
            if let Some(p)=&self.play {
                let now=Instant::now();
                if now>=p.next {
                    if let Err(e)=self.advance(){self.problem(e); self.send_state();}
                    // Give the transport and editing commands a chance even when late.
                    match rx.try_recv(){
                        Ok(msg)=>self.handle(msg),
                        Err(mpsc::TryRecvError::Disconnected)=>break,
                        _=>{}
                    }
                    continue;
                }
                match timer.receive(&self.tx,&rx,p.next){
                    Ok(msg)=>self.handle(msg),
                    Err(mpsc::RecvTimeoutError::Timeout)=>continue,
                    Err(mpsc::RecvTimeoutError::Disconnected)=>break
                }
            } else if let Some(wait)=self.preset_wait(){
                match rx.recv_timeout(wait){
                    Ok(msg)=>self.handle(msg),
                    Err(mpsc::RecvTimeoutError::Disconnected)=>break,
                    _=>if let Err(e)=self.tick_preset(){self.end_library_preview();self.problem(e);self.send_state();}
                }
            } else if self.recompose{
                match rx.recv_timeout(Duration::from_millis(8)){
                    Ok(msg)=>self.handle(msg),
                    Err(mpsc::RecvTimeoutError::Disconnected)=>break,
                    _=>{
                        let was_waiting=self.shot.is_none();
                        if let Err(e)=self.display_current().and_then(|_|self.try_deferred_play()){self.problem(e);}
                        if was_waiting&&self.shot.is_some(){self.send_state();}
                    }
                }
            } else if let Some(wait)=if self.bench.is_some() {
                Some(idle.unwrap_or(Duration::MAX).min(Duration::from_millis(30)))
            }else{self.recovery_wait(idle)}{
                match rx.recv_timeout(wait){
                    Ok(msg)=>self.handle(msg),
                    Err(mpsc::RecvTimeoutError::Disconnected)=>break,
                    _=>{}
                }
            } else if let Ok(msg)=rx.recv(){self.handle(msg)}
            else{break;}
        }
    }
}
