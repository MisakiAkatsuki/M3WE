//! Only the native editor can install a signed release. UI requests carry a
//! verb and version, never URLs, installer bytes, arguments or paths.
use super::*;
use std::{future::{Future, poll_fn}, pin::pin, sync::Mutex};
use tauri_plugin_updater::{Update, UpdaterExt};

#[derive(Default)]
pub(super) struct Staging {
    current: Option<Update>,
    busy: bool,
    cancel: Option<oneshot::Sender<()>>,
    transfer: Option<u64>,
    cancelled: Option<u64>,
    verified: Option<Vec<u8>>,
}
pub(super) type Shared = Arc<Mutex<Staging>>;
pub(super) struct Service {
    diagnostic: bool,
    staging: Shared,
}
impl Service {
    pub(super) fn new(diagnostic: bool) -> Self {
        Self { diagnostic, staging: Shared::default() }
    }
}

type Response = std::result::Result<Value, String>;
const RELEASES: &str = "https://github.com/MisakiAkatsuki/M3WE/releases/download";
fn dated_build(version:&str)->Option<String>{
    let mut parts=version.split('.');
    let yy=parts.next()?.parse::<u16>().ok()?;
    let md=parts.next()?.parse::<u16>().ok()?;
    let build=parts.next()?.parse::<u16>().ok()?;
    if parts.next().is_some() || !(10..=99).contains(&yy) || build==0 ||
        format!("{yy}.{md}.{build}")!=version {return None}
    let max=match md/100 {
        2 if yy%4==0=>29,2=>28,4|6|9|11=>30,1|3|5|7|8|10|12=>31,_=>return None
    };
    if !(1..=max).contains(&(md%100)){return None}
    Some(format!("20{yy:02}{md:04}.{build}"))
}
fn allowed(version: &str, url: &str) -> bool {
    dated_build(version).is_some_and(|label|
        url == format!("{RELEASES}/v{label}/M3WE_{label}_x64-setup.exe"))
}

async fn check(window: &WebviewWindow) -> std::result::Result<Option<Update>, &'static str> {
    let updater=window.app_handle().updater_builder()
        .timeout(Duration::from_secs(12))
        .build().map_err(|_|"config")?;
    let mut release=updater.check().await.map_err(|error|match error{
        tauri_plugin_updater::Error::ReleaseNotFound=>"unpublished",
        tauri_plugin_updater::Error::TargetsNotFound(_)=>"unpublished",
        tauri_plugin_updater::Error::Reqwest(e) if e.status().is_some_and(|s|s.as_u16()==404)=>"unpublished",
        _=>"network"
    })?;
    if let Some(u)=&mut release {
        if !allowed(&u.version,u.download_url.as_str()) || u.signature.is_empty() {
            return Err("source")
        }
        u.timeout=Some(Duration::from_secs(300));
    }
    Ok(release)
}

async fn download(window: &WebviewWindow, update:&Update, id:u64, stop:oneshot::Receiver<()>)
    ->std::result::Result<Vec<u8>, &'static str>{
    let mut received=0usize;
    let mut next=0;
    let mut fetching=pin!(update.download(|chunk,total|{
        received+=chunk;
        if received>=next || total==Some(received as u64) {
            let _=window.emit("update-bytes",(id,received,total));
            next=received.saturating_add(256*1024);
        }
    },||{}));
    let mut stop=pin!(stop);
    poll_fn(|cx|{
        if stop.as_mut().poll(cx).is_ready(){return std::task::Poll::Ready(Err("cancelled"))}
        fetching.as_mut().poll(cx).map(|result|result.map_err(|e|match e {
            tauri_plugin_updater::Error::Minisign(_)
            |tauri_plugin_updater::Error::MissingSignedVersion
            |tauri_plugin_updater::Error::SignedVersionMismatch{..}
            |tauri_plugin_updater::Error::Base64(_)
            |tauri_plugin_updater::Error::SignatureUtf8(_)=>"signature",
            _=>"download",
        }))
    }).await
}

#[tauri::command]
pub(super) async fn update_control(
    service: tauri::State<'_,Service>, bridge: tauri::State<'_,Bridge>,
    window: WebviewWindow, op:String, version:Option<String>, id:Option<u64>,
)->Response{
    if window.label()!="main" || service.diagnostic || !cfg!(windows){return Err("unavailable".into())}
    let slot=&service.staging;
    if op=="cancel" {
        let mut s=slot.lock().map_err(|_|"busy")?;
        let id=id.ok_or("changed")?;
        // The asynchronous cancel RPC may reach this mutex first.
        s.cancelled=Some(id);
        if s.transfer==Some(id) {
            if let Some(stop)=s.cancel.take(){let _=stop.send(());}
            s.verified=None;
        }
        return Ok(Value::Null);
    }
    let mut ticket=None;
    let candidate={
        let mut s=slot.lock().map_err(|_|"busy")?;
        if s.busy{return Err("busy".into())}
        if op!="check" && (s.current.is_none() || s.current.as_ref().map(|r|r.version.as_str())!=version.as_deref()){
            return Err("changed".into())
        }
        if op=="download" {
            let id=id.ok_or("changed")?;
            if s.cancelled==Some(id){return Err("cancelled".into())}
            s.transfer=Some(id);
            s.verified=None;
            let (tx,rx)=oneshot::channel();
            s.cancel=Some(tx);
            ticket=Some((id,rx));
        }
        s.busy=true;
        s.current.clone()
    };
    let result=match (op.as_str(),candidate,ticket) {
        ("check",_,_)=>{
            let result=check(&window).await;
            let mut s=slot.lock().map_err(|_|"busy")?;
            s.verified=None;
            s.current=None;
            result.map(|release|{
                s.current=release;
                s.current.as_ref().map(|r|json!({"version":r.version,"notes":r.body.as_deref()
                    .unwrap_or_default().chars().take(5000).collect::<String>()})).unwrap_or(Value::Null)
            }).map_err(String::from)
        }
        ("download",Some(release),Some((id,stop)))=>{
            let result=download(&window,&release,id,stop).await;
            let mut s=slot.lock().map_err(|_|"busy")?;
            // A cancellation wins even if it arrived after the last chunk.
            if s.cancel.take().is_none(){Err("cancelled".into())}
            else{result.map(|bytes|{s.verified=Some(bytes);Value::Null}).map_err(String::from)}
        }
        ("install",Some(_),_)=>{
            let (reply,rx)=oneshot::channel();
            if bridge.tx.send(Mail::InstallUpdate(slot.clone(),reply)).is_err(){
                Err("busy".into())
            } else {rx.await.unwrap_or_else(|_|Err("busy".into()))}
        }
        _=>Err("changed".into())
    };
    slot.lock().map_err(|_|"busy")?.busy=false;
    result
}

// Check this process and AE rendering helpers on the editor thread directly
// before launching the installer. A second instance must never be terminated.
#[cfg(windows)]
fn other_instance() -> bool {
    use windows::Win32::{Foundation::CloseHandle,System::Diagnostics::ToolHelp::*};
    let Ok(exe)=std::env::current_exe() else{return true};
    let Some(name)=exe.file_name() else{return true};
    // SAFETY: valid initialized entry, one local snapshot, closed before return.
    unsafe {
        let Ok(handle)=CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS,0) else{return true};
        let mut e=PROCESSENTRY32W{dwSize:std::mem::size_of::<PROCESSENTRY32W>() as u32,..Default::default()};
        let mut more=Process32FirstW(handle,&mut e).is_ok();
        let mut found=!more;
        while more {
            let len=e.szExeFile.iter().position(|c|*c==0).unwrap_or(e.szExeFile.len());
            if e.th32ProcessID!=std::process::id() && String::from_utf16_lossy(&e.szExeFile[..len])
                .eq_ignore_ascii_case(&name.to_string_lossy()) {found=true;break}
            more=Process32NextW(handle,&mut e).is_ok();
        }
        let _=CloseHandle(handle);
        found
    }
}
#[cfg(not(windows))]
fn other_instance()->bool{true}

impl Editor {
    pub(super) fn install_update(&mut self,slot:Shared)->Response {
        let mut s=slot.lock().map_err(|_|"busy")?;
        if self.decision.is_some() || self.after_write.is_some() || self.pending_writes()
            || !self.loading.is_empty() || !self.calculating.is_empty() || self.models.open()
            || self.play.is_some() || self.start_preparation.is_some() || self.bench.is_some()
            || self.access.grant()!="off" {return Err("working".into())}
        if self.pmd.dirty() || self.tabs.iter().any(|d|d.dirty()||d.draft_count()!=0){
            return Err("unsaved".into())
        }
        if other_instance(){return Err("running".into())}
        let release=s.current.as_ref().ok_or("changed")?.clone();
        let bytes=s.verified.take().ok_or("changed")?;
        self.prefs.layout.remember(&self.window);
        if self.prefs.remember(&self.window).is_err(){
            s.verified=Some(bytes);
            return Err("settings".into())
        }
        // The official installer verifies the signature again before writing.
        if release.install(&bytes).is_err(){
            s.verified=Some(bytes);
            return Err("install".into())
        }
        Ok(Value::Null)
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn updates_require_the_exact_tag_product_and_tls(){
        let exe="M3WE_20261225.2_x64-setup.exe";
        let valid=format!("{RELEASES}/v20261225.2/{exe}");
        assert!(allowed("26.1225.2",&valid));
        assert_eq!(dated_build("27.101.1").as_deref(),Some("20270101.1"));
        assert_eq!(dated_build("28.229.1").as_deref(),Some("20280229.1"));
        for bad in ["27.229.1","27.1232.1","27.100.2","27.101.0","27.0101.1","27.101.1.2"]{
            assert!(dated_build(bad).is_none())
        }
        for altered in [valid.replace("https:","http:"),valid.replace("github.com","github.com.example.org"),
            valid.replace("/v20261225.2/","/v20261225.3/"),valid.replace("M3WE_","Other_"),format!("{valid}?a=1")]{
            assert!(!allowed("26.1225.2",&altered))
        }
        assert!(!allowed("26.1225.3",&valid))
    }
}
