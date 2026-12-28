//! Compositing uses the editor's undo stack. An export additionally requires a
//! directory grant in the editor. Client strings are never used as paths.
use super::*;
use crate::desktop::output::{Active, Settings};
use crate::export::Format;
use mcp::{number, text_field};
mod layers;

pub(super) fn register(add: &mut mcp::Register<'_>) {
    layers::register(add);
    let flag = json!({"type":"boolean"});
    let frame = int(0, 1_000_000);
    add(
        "get_render_status",
        "書き出しの許可と、この接続から開始した直近の出力の状態、進捗、ファイル名を確認します。失敗時は error を確認してください。",
        true,
        json!({}),
        &[],
    );
    add(
        "start_render",
        "アプリで許可したフォルダーに新規出力します。静止画は start、連番と動画は start と end が必要です。マップ・マットはシーンで指定します。",
        false,
        json!({"mode":choices(&["still","sequence","movie"]),"format":choices(&["png","jpeg","bmp","tiff","tga","exr","avi","mp4","prores4444","prores422hq"]),
        "width":int(1,8192),"height":int(1,8192),"start":frame,"end":frame,"fps":int(24,60),"scale":int(1,4),
        "audio":flag,"background":flag,"transparent":flag,"simulate":flag,"composite":flag,"mipmaps":flag,
        "bitrate":int(0,200),
        "maps":object(json!({"passes":array(choices(&["normal","worldNormal","depth","depthExr","albedo","objectId","materialId","uv","position"]),9),
        "near":num(0.,1.0e6),"far":num(0.,1.0e6)}),&["passes"]),
        "mattes":array(object(json!({"actorId":string(32),"mode":choices(&["isolated","visible"])}),&["actorId","mode"]),256),
        "shadowMattes":object(json!({"ground":flag,"models":choices(&["none","together","separate"]),"clean":flag}),&[])}),
        &["mode", "format", "start"],
    );
    add(
        "cancel_render",
        "この接続から開始した処理を jobId で中止します。",
        false,
        json!({"jobId":string(32)}),
        &["jobId"],
    );
}

pub(super) fn default_directory() -> Option<PathBuf> {
    std::env::home_dir().filter(|home| home.is_absolute()).map(|home| home.join("M3WE Exports"))
}

// Opening the panel is read-only. Create only the designated leaf on approval.
// A missing custom destination must never be recreated or silently redirected.
pub(super) fn grant_directory(
    path: &Path,
    default: Option<&Path>,
    picked: Option<&Path>,
    active: Option<&Path>,
) -> Result<PathBuf> {
    if Some(path) == default {
        let home = crate::project::local_directory(path.parent().context("保存先を確認してください")?)?;
        let leaf = home.join("M3WE Exports");
        if let Err(e) = std::fs::create_dir(&leaf)
            && e.kind() != std::io::ErrorKind::AlreadyExists
        {
            bail!("保存先を作成できません。別のフォルダーを選んでください。")
        }
        return crate::project::local_directory(&leaf);
    }
    ensure!(Some(path) == picked || Some(path) == active, "保存先を選び直してください");
    crate::project::local_directory(path)
}

// Never pass an encoder's raw errors or a user's local file names over MCP.
fn failure_message(error: Option<&anyhow::Error>) -> &'static str {
    use std::io::ErrorKind;
    match error.and_then(|e| e.downcast_ref::<std::io::Error>()).map(std::io::Error::kind) {
        Some(ErrorKind::StorageFull) => "保存先の空き容量が不足しています",
        Some(ErrorKind::PermissionDenied) => "ファイルの読み書きが許可されていません",
        Some(ErrorKind::NotFound) => "素材または保存先が見つかりません",
        Some(ErrorKind::AlreadyExists) => "同じ名前のファイルが既にあります",
        _ => "書き出しに失敗しました。出力設定、素材、保存先を確認してください",
    }
}

#[derive(Default)]
pub(super) struct Output {
    pub(super) directory: Option<PathBuf>,
    last: Option<Job>,
}
struct Job {
    id: u64,
    owner: u64,
    summary: Value,
}

impl Access {
    pub(in crate::desktop) fn complete_export(
        &mut self,
        id: u64,
        success: bool,
        cancelled: bool,
        error: Option<&anyhow::Error>,
    ) {
        if let Some(job) = &mut self.output.last
            && job.id == id
        {
            job.summary["state"] = json!(if success {
                "complete"
            } else if cancelled {
                "cancelled"
            } else {
                "failed"
            });
            job.summary["canCancel"] = json!(false);
            if success {
                job.summary["percent"] = json!(100);
            } else if !cancelled {
                job.summary["error"] = json!(failure_message(error));
            }
        }
    }
}

impl Output {
    fn status(&self, owner: u64, active: Option<&Active>) -> Value {
        let allowed = self.directory.is_some();
        let Some(job) = self.last.as_ref().filter(|job| job.owner == owner) else {
            return json!({"allowed":allowed,"state":"idle"});
        };
        let mut info = job.summary.clone();
        if let Some(task) = active.filter(|task| task.id == job.id && task.owner == owner) {
            let progress = task.feed.snapshot();
            let stopping = task.status()["stopping"] == true;
            if stopping {
                info["state"] = json!("stopping");
            }
            info["canCancel"] = json!(!stopping && progress.stage.accepts_cancel());
            info["frame"] = json!(progress.frame);
            info["percent"] = json!(progress.percent);
        }
        info
    }
    fn owns(&self, id: &str, owner: u64) -> bool {
        self.directory.is_some()
            && self.last.as_ref().is_some_and(|job| {
                job.owner == owner && job.id.to_string() == id && job.summary["state"] == "running"
            })
    }
}

fn settings(d: &Document, args: &Value, dir: PathBuf) -> Result<Settings> {
    let mode = text_field(args, "mode")?;
    let format: Format = serde_json::from_value(args["format"].clone())?;
    let (w, h) = d.output.size(&d.scene);
    let start = number(args, "start", 0);
    ensure!(mode == "still" || args.get("end").is_some(), "連番と動画には end が必要です");
    let end = number(args, "end", start);
    ensure!(
        start <= end && end <= d.scene.end && (mode != "still" || end == start),
        "書き出す区間を確認してください"
    );
    ensure!((mode == "movie") == format.movie(), "書き出しの種類と形式が一致しません");
    ensure!(args.get("width").is_some() == args.get("height").is_some(), "幅と高さを両方指定してください");
    ensure!(args.get("bitrate").is_none() || format == Format::Mp4, "ビットレートは MP4 のみ指定できます");
    ensure!(args["audio"] != true || format.movie(), "音声は動画にのみ指定できます");
    let transparent = args["transparent"] == true;
    ensure!(
        !transparent || (format.alpha() && args["background"] != true),
        "透過に対応する形式を選び、背景をオフにしてください"
    );
    let mut actors = BTreeSet::new();
    let mut mattes = Vec::new();
    for item in args["mattes"].as_array().into_iter().flatten() {
        let i = mcp::resolve_actor(d, text_field(item, "actorId")?)?;
        ensure!(actors.insert(i), "同じモデルのマットが重複しています");
        mattes.push((i, serde_json::from_value::<MatteMode>(item["mode"].clone())?));
    }
    let mut raw = json!({"width":number(args,"width",w),"height":number(args,"height",h),"start":start,"end":end,
        "fps":number(args,"fps",30),"scale":number(args,"scale",1),"format":format,"mode":mode,
        "aeScene":false,"bitrate":number(args,"bitrate",0),"aviLimit":0,
        "mipmaps":args["mipmaps"].as_bool().unwrap_or(d.output.mipmaps),"mattes":mattes,
        "audio":args["audio"]==true,"transparent":transparent,"simulate":args["simulate"]!=false,
        "background":args["background"].as_bool().unwrap_or(!transparent),"composite":args["composite"]!=false});
    for key in ["maps", "shadowMattes"] {
        if let Some(value) = args.get(key) {
            ensure!(!d.is_sequence(), "マップとマットは元シーンから書き出してください");
            raw[key] = value.clone();
        }
    }
    let mut settings: Settings = serde_json::from_value(raw)?;
    settings.client_dir = Some(dir);
    Ok(settings)
}

pub(super) fn read(e: &Editor, name: &str, args: &Value) -> Result<Value> {
    if name == "get_composite" {
        return layers::view(e.d(), args);
    }
    Ok(e.access.output.status(e.d().mcp_id, e.exporting.as_ref()))
}

pub(super) fn edit(e: &mut Editor, name: &str, args: &Value) -> Result<Value> {
    if matches!(name, "edit_layer" | "edit_effect") {
        return layers::edit(e, name, args);
    }
    let owner = e.d().mcp_id;
    if name == "start_render" {
        let dir = e
            .access
            .output
            .directory
            .clone()
            .context("M3WE の AI連携で書き出しを許可し、保存先を選んでください")?;
        let settings = settings(e.d(), args, dir)?;
        e.export_scene(settings, false, None, None)?;
        let task = e.exporting.as_ref().context("書き出しを開始できません")?;
        let status = task.status();
        // Only send the generated leaf name, never a project or directory path.
        let details = &status["settings"];
        let summary = json!({"allowed":true,"jobId":task.id.to_string(),"state":"running","total":status["total"],
            "file":details["file"],"folder":details["folder"],"passes":details["passes"]});
        e.access.output.last = Some(Job { id: task.id, owner, summary });
    } else {
        let id = text_field(args, "jobId")?;
        let task = e.exporting.as_ref().context("書き出し中のジョブはありません")?;
        ensure!(
            e.access.output.owns(id, owner) && task.id.to_string() == id && task.owner == owner,
            "この接続で開始した出力だけ中止できます"
        );
        ensure!(task.feed.snapshot().stage.accepts_cancel(), "書き出しの終了処理中です");
        task.stop();
    }
    read(e, "get_render_status", args)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn client_can_only_write_new_outputs_in_the_granted_directory() -> Result<()> {
        let d = Document::new_blank();
        let mut args = json!({"mode":"still","format":"png","start":0,"maps":{"passes":["normal","depth","objectId"]},
            "projectId":mcp::project_id(&d),"revision":revision(&d)});
        assert!(mcp::access("start_render", &args, Mode::Read).is_err());
        assert!(!mcp::access("start_render", &args, Mode::Edit)?);
        let dir = PathBuf::from("chosen-by-editor");
        let settings_for = |a: &Value| settings(&d, a, dir.clone());
        let result = settings_for(&args)?;
        assert_eq!(result.client_dir.as_ref(), Some(&dir));
        assert_eq!(result.build(&d)?.maps.passes.len(), 3);
        let mut invalid = args.clone();
        invalid["destination"] = json!({"name":"other"});
        assert!(mcp::access("start_render", &invalid, Mode::Edit).is_err());
        args["mode"] = json!("movie");
        args["format"] = json!("mp4");
        assert!(settings_for(&args).is_err());
        args["end"] = json!(10);
        args.as_object_mut().unwrap().remove("maps");
        assert!(settings_for(&args)?.build(&d)?.format.movie());
        args["transparent"] = json!(true);
        assert!(settings_for(&args).is_err());
        Ok(())
    }
    #[test]
    fn only_the_default_directory_can_be_created_on_grant() -> Result<()> {
        let home = tempfile::tempdir()?;
        let default = home.path().join("M3WE Exports");
        let other = home.path().join("custom");
        let approve = |path: &Path, picked: Option<&Path>| grant_directory(path, Some(&default), picked, None);
        assert!(approve(&other, None).is_err());
        assert!(approve(&other, Some(&other)).is_err());
        assert!(!other.exists() && !default.exists());
        let grant = approve(&default, None)?;
        assert!(grant.is_dir());
        assert_eq!(approve(&default, None)?, grant);
        std::fs::create_dir(&other)?;
        assert!(approve(&other, None).is_err());
        assert_eq!(approve(&other, Some(&other))?, crate::project::local_directory(&other)?);
        Ok(())
    }
    #[test]
    fn export_errors_are_scoped_to_the_job_and_do_not_return_paths() {
        let mut access = Access::default();
        access.output.last = Some(Job { id: 7, owner: 11, summary: json!({"state":"running"}) });
        let failure =
            anyhow::Error::new(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "private-file"))
                .context("private-dir");
        access.complete_export(6, false, false, Some(&failure));
        assert_eq!(access.output.status(11, None)["state"], "running");
        access.complete_export(7, false, false, Some(&failure));
        let status = access.output.status(11, None);
        assert_eq!(status["state"], "failed");
        assert_eq!(status["error"], "ファイルの読み書きが許可されていません");
        assert!(!status.to_string().contains("private"));
        assert_eq!(access.output.status(12, None)["state"], "idle");
    }
    #[test]
    fn cancel_does_not_target_a_manual_job_or_a_different_tab() {
        let mut access = Access::default();
        assert!(!access.output.owns("1", 3));
        access.output.directory = Some(PathBuf::from("granted"));
        access.output.last = Some(Job { id: 1, owner: 3, summary: json!({"state":"running"}) });
        assert!(access.output.owns("1", 3));
        assert!(!access.output.owns("1", 5));
        assert!(!access.output.owns("2", 3));
        assert_eq!(access.output.status(5, None)["state"], "idle");
        access.complete_export(1, false, true, None);
        assert!(!access.output.owns("1", 3));
        assert_eq!(access.output.status(3, None)["state"], "cancelled");
    }
}
