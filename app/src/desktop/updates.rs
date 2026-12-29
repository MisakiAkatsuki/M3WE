//! Only the native editor can install a signed release. UI requests carry a
//! verb and version, never URLs, installer bytes, arguments or paths.
use super::*;
use std::{future::{Future, poll_fn}, pin::pin, sync::Mutex};
use tauri_plugin_updater::{Update, UpdaterExt};
mod history;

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
pub(super) const SUPPORTED: bool = cfg!(any(
    all(windows, target_arch = "x86_64"),
    all(target_os = "macos", target_arch = "aarch64")
));
#[cfg(target_os = "macos")]
#[path = "../macos/update.rs"]
mod mac;

type UpdateResult<T> = std::result::Result<T, &'static str>;
const RELEASES: &str = "https://github.com/MisakiAkatsuki/M3WE/releases";
// The immutable repository ID also identifies the owner of a GitHub asset URL.
const ASSET_PREFIX: &str = "https://release-assets.githubusercontent.com/github-production-release-asset/1510362730/";
const WINDOWS: &str = "windows-x86_64";
const MAC: &str = "darwin-aarch64";
const TARGET: &str = if cfg!(windows) { WINDOWS } else { MAC };
const MANIFEST_LIMIT: usize = 256 * 1024;
const PACKAGE_LIMIT: usize = 512 * 1024 * 1024;

fn build_parts(version:&str)->Option<(u16,u16,u16)>{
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
    Some((yy,md,build))
}

fn dated_build(version: &str) -> Option<String> {
    let (yy, md, build) = build_parts(version)?;
    Some(format!("20{yy:02}{md:04}.{build}"))
}

pub(super) fn version_label(version: &str) -> String {
    let Some((yy, md, build)) = build_parts(version) else { return version.to_owned() };
    format!("20{yy:02}.{:02}.{:02}.{build}", md / 100, md % 100)
}

fn allowed(version: &str, target: &str, url: &str) -> bool {
    let suffix = match target {
        WINDOWS => "x64-setup.exe",
        MAC => "aarch64.app.tar.gz",
        _ => return false,
    };
    dated_build(version).is_some_and(|label|
        url == format!("{RELEASES}/download/v{label}/M3WE_{label}_{suffix}"))
}

fn feed() -> String { format!("{RELEASES}/latest/download/latest.json") }

fn tagged_feed(url: &str) -> bool {
    let Some(label) = url.strip_prefix(&format!("{RELEASES}/download/v"))
        .and_then(|s|s.strip_suffix("/latest.json")) else {return false};
    let Some((date,build))=label.split_once('.') else {return false};
    if date.len()!=8 || !date.starts_with("20") || !date.bytes().all(|b|b.is_ascii_digit()) {
        return false
    }
    let Ok(md)=date[4..].parse::<u16>() else {return false};
    dated_build(&format!("{}.{md}.{build}", &date[2..4])).as_deref()==Some(label)
}

// Only follow GitHub's latest -> tagged manifest -> repository asset chain.
// A package starts at its exact versioned URL and may only reach the asset host.
fn next_location(current:&str, location:&str) -> bool {
    if current == feed() && tagged_feed(location) {return true}
    if !current.starts_with(&format!("{RELEASES}/")) {return false}
    let Some(path)=location.strip_prefix(ASSET_PREFIX) else {return false};
    let asset=path.split('?').next().unwrap_or_default();
    !asset.is_empty() && asset.bytes().all(|c|c.is_ascii_alphanumeric() || c==b'-')
        && !location.contains('#') && !location.contains('\\')
}

// Do not let the HTTP client follow redirects automatically. Validate the
// original Location before URL normalization and never log temporary CDN tokens.
async fn fetch(url: &str, limit: usize, timeout: u64, mut progress: impl FnMut(usize, Option<u64>))
    -> UpdateResult<Vec<u8>> {
    use reqwest::{Client, StatusCode, redirect::Policy};
    let client = Client::builder().https_only(true).redirect(Policy::none())
        .timeout(Duration::from_secs(timeout)).build().map_err(|_| "network")?;
    let started=std::time::Instant::now();
    let mut current=url.to_owned();
    let mut response = loop {
        let remaining=Duration::from_secs(timeout).checked_sub(started.elapsed()).ok_or("network")?;
        let res=client.get(&current).timeout(remaining).send().await.map_err(|_|"network")?;
        if !res.status().is_redirection() {break res}
        if !matches!(res.status().as_u16(),301|302|303|307|308) {return Err("source")}
        let location=res.headers().get(reqwest::header::LOCATION)
            .and_then(|v|v.to_str().ok()).ok_or("source")?;
        if !next_location(&current,location) {return Err("source")}
        current=location.to_owned();
    };
    match response.status() {
        StatusCode::OK => {}
        StatusCode::NOT_FOUND | StatusCode::NO_CONTENT => return Err("unpublished"),
        status if status.is_redirection() => return Err("source"),
        _ => return Err("network"),
    }
    let total = response.content_length();
    if total.is_some_and(|length| length > limit as u64) { return Err("size") }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| "network")? {
        if chunk.len() > limit - bytes.len() { return Err("size") }
        bytes.try_reserve(chunk.len()).map_err(|_| "size")?;
        bytes.extend_from_slice(&chunk);
        progress(bytes.len(), total);
    }
    Ok(bytes)
}

async fn check(window: &WebviewWindow) -> UpdateResult<(Option<Update>, Value)> {
    #[cfg(target_os = "macos")]
    mac::installed()?;
    let updater = window.app_handle().updater_builder().target(TARGET)
        .build().map_err(|_| "config")?;
    let bytes = fetch(&feed(), MANIFEST_LIMIT, 12, |_, _| {}).await?;
    let raw: Value = serde_json::from_slice(&bytes).map_err(|_| "source")?;
    let recent = history::recent(&raw, &window.app_handle().package_info().version.to_string());
    // Tauri compares numeric versions, rejects old/equal builds and requires
    // a signed version when restoring metadata. No client-supplied manifest.
    let release = updater.restore_update(raw).map_err(|error| match error {
        tauri_plugin_updater::Error::TargetNotFound(_) |
        tauri_plugin_updater::Error::TargetsNotFound(_) => "unpublished",
        _ => "source",
    })?;
    let details = if let Some(u) = &release {
        // Check the original spelling too, before URL normalization could
        // obscure a different path, credentials, port or manifest format.
        let entry = &u.raw_json["platforms"][TARGET];
        if u.raw_json["version"] != u.version || entry["url"] != u.download_url.as_str()
            || entry["signature"] != u.signature || u.signature.trim().is_empty()
            || !allowed(&u.version, TARGET, u.download_url.as_str()) {
            return Err("source")
        }
        json!({"release":history::describe(u).await})
    } else {
        json!({"recent":recent})
    };
    Ok((release, details))
}

async fn download(window: &WebviewWindow, update: &Update, id: u64, stop: oneshot::Receiver<()>)
    -> UpdateResult<Vec<u8>> {
    let mut next = 0;
    let mut fetching = pin!(fetch(update.download_url.as_str(), PACKAGE_LIMIT, 300, |received, total| {
        if received >= next || total == Some(received as u64) {
            let _ = window.emit("update-bytes", (id, received, total));
            next = received.saturating_add(256 * 1024);
        }
    }));
    let mut stop = pin!(stop);
    let bytes = poll_fn(|cx| {
        if stop.as_mut().poll(cx).is_ready() { return std::task::Poll::Ready(Err("cancelled")) }
        fetching.as_mut().poll(cx)
    }).await?;
    update.verify(&bytes).map_err(|_| "signature")?;
    Ok(bytes)
}

#[tauri::command]
pub(super) async fn update_control(
    service: tauri::State<'_,Service>, bridge: tauri::State<'_,Bridge>,
    window: WebviewWindow, op:String, version:Option<String>, id:Option<u64>,
)->Response{
    if window.label()!="main" || service.diagnostic || cfg!(m3we_ui_check) || !SUPPORTED{return Err("unavailable".into())}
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
            result.map(|(release,details)|{
                s.current=release;
                details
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
#[cfg(target_os = "macos")]
use mac::other_instance;

impl Editor {
    pub(super) fn install_update(&mut self,slot:Shared)->Response {
        let mut s=slot.lock().map_err(|_|"busy")?;
        let release=s.current.as_ref().ok_or("changed")?;
        let bytes=s.verified.as_deref().ok_or("changed")?;
        if self.decision.is_some() || self.after_write.is_some() || self.pending_writes() || self.collection.busy()
            || !self.loading.is_empty() || !self.calculating.is_empty() || self.models.open()
            || self.change.reading.is_some() || self.change.pending.is_some() || self.dialog.is_some()
            || self.play.is_some() || self.residency.play.is_some() || self.start_preparation.is_some()
            || self.bench.is_some() || self.access.grant()!="off" {return Err("working".into())}
        if self.pmd.dirty() || self.tabs.iter().any(|d|d.dirty()||d.draft_count()!=0){
            return Err("unsaved".into())
        }
        if other_instance(){return Err("running".into())}
        self.prefs.layout.remember(&self.window);
        if self.prefs.remember(&self.window).is_err(){
            return Err("settings".into())
        }
        // Each platform verifies the package again immediately before use.
        #[cfg(windows)]
        release.install(bytes).map_err(|_|"install")?;
        #[cfg(target_os = "macos")]
        {
            release.verify(bytes).map_err(|_|"signature")?;
            mac::install(bytes,&release.version)?;
            self.recovery.finish();
            self.shutdown=true;
            self.window.app_handle().exit(0);
        }
        s.verified=None;
        Ok(Value::Null)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_label_separates_month_and_day_without_changing_release_tags() {
        assert_eq!(version_label("27.105.1"), "2027.01.05.1");
        assert_eq!(dated_build("27.105.1").as_deref(), Some("20270105.1"));
        assert_eq!(version_label("26.1229.2"), "2026.12.29.2");
        assert_eq!(version_label("28.229.12"), "2028.02.29.12");
        assert_eq!(version_label("27.229.1"), "27.229.1");
        assert_eq!(version_label("1.2.3"), "1.2.3");
    }

    #[test]
    fn updates_require_the_exact_tag_product_and_tls() {
        for (target,suffix) in [(WINDOWS,"x64-setup.exe"), (MAC,"aarch64.app.tar.gz")] {
            let valid = format!("{RELEASES}/download/v20261225.2/M3WE_20261225.2_{suffix}");
            assert!(allowed("26.1225.2",target,&valid));
            assert!(!allowed("26.1225.3",target,&valid));
            assert!(!allowed("26.1225.2",if target==MAC { WINDOWS } else { MAC },&valid));
            for altered in [
                valid.replace("https:","http:"), valid.replace(".com/",".com.example.org/"),
                valid.replace(".com/",".com:443/"), valid.replace("//","//name@"),
                valid.replace("/M3WE/","/other/"), valid.replace("/download/","/a/../download/"),
                valid.replace("/v20261225.2/","/v20261225.3/"), valid.replace("M3WE_","Other_"),
                format!("{valid}?a=1"), format!("{valid}#fragment")
            ] {
                assert!(!allowed("26.1225.2",target,&altered))
            }
        }
        assert_eq!(dated_build("27.101.1").as_deref(),Some("20270101.1"));
        assert_eq!(dated_build("28.229.1").as_deref(),Some("20280229.1"));
        for bad in ["27.229.1","27.1232.1","27.100.2","27.101.0","27.0101.1",
                    "27.101.1.2","27.101.65536","v27.101.1","27.101.1-beta"] {
            assert!(dated_build(bad).is_none())
        }
    }

    #[test]
    fn only_github_tag_and_this_repository_asset_are_allowed() {
        let tagged=format!("{RELEASES}/download/v20270101.1/latest.json");
        let cdn=format!("{ASSET_PREFIX}ab-cd-12?token=123&name=latest.json");
        let package=format!("{RELEASES}/download/v20270101.1/M3WE_20270101.1_x64-setup.exe");
        assert!(next_location(&feed(),&tagged));
        assert!(next_location(&tagged,&cdn));
        assert!(next_location(&package,&cdn));
        assert!(!next_location(&package,&tagged));
        assert!(!next_location(&cdn,&cdn));
        assert!(!next_location(&tagged,&tagged));
        for bad in [
            tagged.replace("/M3WE/","/Other/"), tagged.replace("0101.","0230."),
            tagged.replace(".1/",".01/"), format!("{tagged}?x"), format!("{tagged}#fragment"),
            cdn.replace("1510362730","1510362731"),cdn.replace("https:","http:"),
            cdn.replace(".com/",".com.evil.invalid/"),cdn.replace(".com/",".com@evil.invalid/"),
            cdn.replace("ab-cd-12","../other"),cdn.replace("ab-cd-12","%2e%2e"),
            format!("{ASSET_PREFIX}?x"),format!("{cdn}#fragment"),
        ] { assert!(!next_location(&feed(),&bad)); }
    }

    #[test]
    fn both_platforms_require_the_same_feed_key_and_signed_version() {
        let win: Value = serde_json::from_str(include_str!("../../tauri.windows.conf.json")).unwrap();
        let mac: Value = serde_json::from_str(include_str!("../../tauri.macos.conf.json")).unwrap();
        for config in [&win,&mac] {
            let updater = &config["plugins"]["updater"];
            assert_eq!(updater["endpoints"],json!([feed()]));
            assert_eq!(updater["requireSignedVersion"],true);
            assert!(updater["pubkey"].as_str().is_some_and(|key| !key.is_empty()));
        }
        assert_eq!(win["plugins"]["updater"]["pubkey"],mac["plugins"]["updater"]["pubkey"]);
        assert_eq!(win["bundle"]["windows"]["allowDowngrades"],false);
    }
}
