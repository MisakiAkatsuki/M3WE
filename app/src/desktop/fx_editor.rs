//! Render a copy of the current scene. External FX are only evaluated on a
//! direct request from the main editor, never while opening a project.
use super::*;
use crate::mme_portable::output::{self as fx_output, Access};
use crate::project;
use anyhow::bail;
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings {
    #[serde(flatten)]
    fx: crate::export::SceneFx,
    first: u32,
    last: u32,
    revision: String,
}
type Source = (crate::motion::Scene, project::Settings);

fn slot(d: &Document) -> u32 {
    d.book.as_ref().map_or(1, |book| book.meta.active)
}

fn draw(
    source: Source,
    s: Settings,
    args: Vec<String>,
    out: Option<PathBuf>,
    stop: &AtomicBool,
    window: &WebviewWindow,
) -> Result<Value> {
    let mut result = Value::Null;
    if s.fx.first.file.is_empty() {
        let (scene, mut cfg) = source;
        let (w, h) = (scene.width, scene.height);
        cfg.cache.validate(&scene)?;
        let mut gpu = Renderer::new()?;
        crate::mme_portable::validate_size(&gpu.fx_context().0, w, h)?;
        gpu.style = cfg.job.style.clone();
        gpu.style.transparent = false;
        gpu.shared_toon = cfg.job.toon_source();
        gpu.surfaces = cfg.job.surfaces.clone();
        gpu.draw_order.clone_from(&scene.draw_order);
        gpu.upload(&scene.actors.iter().map(|a| &a.model).collect::<Vec<_>>())?;
        let poses = cfg
            .cache
            .pose(&scene, s.first as f32, 0, &cfg.job.physics, true, true);
        let camera = crate::scene::view_with_pose(&scene, s.first as f32, &poses);
        let img = image::RgbaImage::from_raw(w, h, gpu.draw(&poses, &camera, w, h)?)
            .context("Invalid frame")?;
        return Ok(json!({"image":output::image_url(&img,w.max(h),false)?,"width":w,"height":h}));
    }
    let mut update = Instant::now();
    let mut consume = |n: u32, bytes: Vec<u8>, w: u32, h: u32| -> Result<()> {
        if stop.load(Ordering::Relaxed) {
            bail!("中止しました / Stopped")
        }
        if (out.is_some() || s.first != s.last)
            && (n == s.first || n == s.last || update.elapsed() >= Duration::from_millis(140))
        {
            let _ = window.emit("fx-frame", n);
            update = Instant::now();
        }
        if let Some(path) = &out {
            if n == s.first {
                std::fs::create_dir(path)?
            }
            crate::save_png(&path.join(format!("{n:04}.png")), bytes, w, h)?;
            result = json!({"folder":path,"written":n-s.first+1});
        } else if n == s.last {
            let img = image::RgbaImage::from_raw(w, h, bytes).context("Invalid frame size")?;
            result = json!({"image":output::image_url(&img,w.max(h),false)?,"width":w,"height":h});
        }
        Ok(())
    };
    let (targets, missing, warnings) = crate::mme_portable::render(
        source,
        &s.fx.first.file,
        s.first,
        s.last,
        &args,
        &s.fx.after,
        out.is_some(),
        &mut consume,
    )?;
    result["targets"] = json!(targets);
    result["missingControllers"] = json!(missing);
    result["warnings"] = json!(warnings);
    Ok(result)
}

type Identity = (u64, u64);
struct Compiled {
    key: Identity,
    value: Arc<crate::export::SceneFx>,
    live: crate::mme_portable::Live,
}

/// A per-editor cache makes Undo/Redo work without ever compiling a
/// path recovered from disk. Dropping the scene revokes its live programs.
#[derive(Default)]
pub(super) struct Effects(Vec<Compiled>);
impl Effects {
    fn manifest(&self, value: &Arc<crate::export::SceneFx>) -> Option<Arc<fx_output::Manifest>> {
        self.0.iter().rev()
            .find(|p| Arc::ptr_eq(value, &p.value))
            .map(|p| p.live.manifest())
    }

    // Snapshot the actual applied stack, including parked scenes, before
    // handing the file to the save thread. Never compile a path on save.
    pub(super) fn save_links(&self, doc: &Document) -> fx_output::SceneLinks {
        let mut links = fx_output::SceneLinks::default();
        let mut remember = |id, d: &Document| {
            if let Some(fx) = &d.committed_output().scene_fx {
                links.insert(id, (fx.clone(), self.manifest(fx)));
            }
        };
        remember(slot(doc), doc);
        if let Some(book) = &doc.book {
            for (&id, scene) in &book.parked {
                remember(id, scene);
            }
        }
        links
    }

    pub(super) fn authorize(&self, job: &mut crate::export::Job) {
        fx_output::assign(job, |value| {
            self.manifest(value).map_or(Access::Off, Access::Approved)
        });
    }

    pub(super) fn forget(&mut self, id: u64) {
        self.0.retain(|entry| entry.key.0 != id);
    }
    pub(super) fn current(
        &self,
        d: &Document,
        key: Identity,
        gpu: &Renderer,
    ) -> Option<&crate::mme_portable::Live> {
        let saved = d.output.scene_fx.as_ref()?;
        self.0
            .iter()
            .rev()
            .find(|p| {
                p.key == key
                    && Arc::ptr_eq(saved, &p.value)
                    && *p.live.device() == gpu.fx_context().0
            })
            .map(|p| &p.live)
    }
}

pub(super) struct Ready {
    path: Option<PathBuf>,
    key: Identity,
    revision: String,
    value: Arc<crate::export::SceneFx>,
    result: Result<crate::mme_portable::Live>,
    stop: Arc<AtomicBool>,
    reply: Reply,
}

impl Editor {
    pub(super) fn has_scene_fx(&self) -> bool {
        self.active_fx().is_some()
    }

    fn active_fx(&self) -> Option<&crate::mme_portable::Live> {
        self.scene_effects.current(
            self.d(),
            self.residency.key(self.d().mcp_id),
            self.gpu.as_ref()?,
        )
    }

    pub(super) fn fx_inputs(&self) -> u8 {
        self.active_fx().map_or(0, |fx| fx.inputs())
    }

    pub(super) fn accept_fx(&mut self, ready: Ready) {
        let Ready {
            path,
            key,
            revision,
            value,
            result,
            stop,
            reply,
        } = ready;
        let apply = (|| -> Result<Value> {
            ensure!(!stop.load(Ordering::Relaxed), "中止しました / Stopped");
            let live = result?;
            let d = self.d();
            ensure!(
                self.residency.key(d.mcp_id) == key
                    && d.changed.to_string() == revision
                    && !d.is_sequence()
                    && self
                        .gpu
                        .as_ref()
                        .is_some_and(|gpu| gpu.fx_context().0 == *live.device()),
                "シーンを再確認してください / Scene changed"
            );
            if let Some(path) = path.as_deref() {
                ensure!(d.path.as_deref() == Some(path), "Save location changed");
                fx_output::link(path, slot(d), Some((value.as_ref(), live.manifest())))?;
            }
            self.dm().set_scene_fx(Some(value));
            // Reapplying the same settings reloads a modified FX without an undo entry.
            let value = self.d().output.scene_fx.clone().context("FX settings")?;
            let cache = &mut self.scene_effects.0;
            // Keep a trusted program for as long as an open scene or its
            // undo history references the exact same settings object.
            cache.retain(|p| !Arc::ptr_eq(&p.value, &value) && Arc::strong_count(&p.value) > 1);
            let warnings = live.warnings();
            cache.push(Compiled { key, value, live });
            self.recompose = true;
            self.send_state();
            Ok(json!({ "warnings": warnings }))
        })();
        let _ = reply.send(apply.map_err(|e| format!("{e:#}")));
    }
    fn fx_path(&self, kind: &str) -> Result<Option<PathBuf>> {
        #[cfg(m3we_ui_check)]
        if std::env::var_os("M3WE_CHECK_FX").is_some() {
            let dir = PathBuf::from(std::env::var("M3WE_CHECK_DIR")?);
            return Ok(Some(if kind == "file" {
                dir.join("mme-sweep.fx")
            } else {
                dir
            }));
        }
        let en = self.prefs.english();
        let dialog = rfd::FileDialog::new().set_parent(&self.window);
        Ok(match kind {
            "file" => dialog.add_filter("MME", &["fx", "x"]).pick_file(),
            "root" => dialog
                .set_title(if en {
                    "Effect folder"
                } else {
                    "配布フォルダー"
                })
                .pick_folder(),
            "material" => dialog.add_filter("FX", &["fx", "fxsub"]).pick_file(),
            "export" => dialog
                .set_title(if en {
                    "Select a parent folder for the new PNG sequence"
                } else {
                    "PNG連番のフォルダーを作成する場所"
                })
                .pick_folder(),
            _ => bail!("Unknown picker"),
        })
    }

    pub(super) fn edit_fx(&mut self, tab: &str, request: Value, reply: Reply) {
        let op = request["op"].as_str().unwrap_or("");
        if op == "input" {
            if tab == self.d().mcp_id.to_string()
                && !self.d().is_sequence()
                && !self.composite.open(self.d())
                && self.exporting.is_none()
                && !self.starter
                && let Some(fx) = self.active_fx()
            {
                let pointer = match (request.get("point"), request["buttons"].as_u64()) {
                    (Some(p), Some(b @ 0..=7)) => serde_json::from_value::<[f32; 2]>(p.clone())
                        .is_ok_and(|at| fx.viewer_pointer(at, b as u8)),
                    _ => false,
                };
                let redraw = pointer || (fx.inputs() & 2 != 0 && self.play.is_none());
                if redraw {
                    self.recompose = true;
                }
            }
            let _ = reply.send(Ok(Value::Null));
            return;
        }
        if op == "stop" {
            if let Some(t) = self.fx_task.upgrade() {
                t.store(true, Ordering::Relaxed)
            }
            let _ = reply.send(Ok(Value::Null));
            return;
        }
        let prepared = (|| -> Result<_> {
            let d = self.d();
            ensure!(
                tab == d.mcp_id.to_string() && !d.is_sequence() && !self.composite.open(d),
                "Select the active scene"
            );
            ensure!(
                self.exporting.is_none() && self.fx_task.upgrade().is_none(),
                "書き出し中です / Render in progress"
            );
            #[cfg(m3we_ui_check)]
            if op == "link-status" {
                let state = match (d.path.as_deref(), d.output.scene_fx.as_deref()) {
                    (Some(path), Some(fx))
                        if project::extension(path) == "m3we" && path.is_file() =>
                    {
                        fx_output::is_linked(path, slot(d), fx)?
                    }
                    _ => false,
                };
                return Ok(Err(Value::Bool(state)));
            }
            if op == "remove" {
                ensure!(
                    request["revision"] == d.changed.to_string(),
                    "Scene changed"
                );
                if let Some(path) = d
                    .path
                    .as_deref()
                    .filter(|p| crate::project::extension(p) == "m3we" && p.is_file())
                {
                    fx_output::link(path, slot(d), None)?;
                }
                self.dm().set_scene_fx(None);
                self.recompose = true;
                self.send_state();
                return Ok(Err(Value::Bool(true)));
            }
            if !matches!(op, "original" | "preview" | "export" | "apply") {
                return Ok(Err(json!(self.fx_path(op)?)));
            }
            let mut s: Settings = serde_json::from_value(request["settings"].clone())?;
            ensure!(
                s.revision == d.changed.to_string(),
                "シーンを再確認してください / Scene changed"
            );
            ensure!(
                !d.has_drafts(),
                "未登録の編集をキーに登録するか取り消してください / Register or discard pending edits first"
            );
            ensure!(
                s.first <= s.last && s.last <= d.scene.end
                    && (matches!(op,"export"|"preview") || s.first == s.last),
                "Invalid frame range"
            );
            let args = if op == "original" {
                s.fx.first.file.clear();
                Vec::new()
            } else {
                s.fx.first.arguments()?
            };
            let path = if op == "export" {
                let Some(dir) = self.fx_path("export")? else {
                    return Ok(Err(Value::Null));
                };
                let dir = project::local_directory(&dir)?;
                let stamp = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)?
                    .as_millis();
                Some(dir.join(format!("MME-{}-{}-{stamp}", s.first, s.last)))
            } else {
                None
            };
            let mut cfg = project::Settings::default();
            cfg.job = d.job(&crate::app::Cmd::RenderJob);
            cfg.cache = d.cache.clone();
            Ok(Ok(((d.scene.clone(), cfg), s, args, path)))
        })();
        let (source, s, args, path) = match prepared {
            Err(e) => {
                let _ = reply.send(Err(format!("{e:#}")));
                return;
            }
            Ok(Err(v)) => {
                let _ = reply.send(Ok(v));
                return;
            }
            Ok(Ok(data)) => data,
        };
        let stop = Arc::new(AtomicBool::new(false));
        self.fx_task = Arc::downgrade(&stop);
        let mut source = source;
        source.1.job.fx_cancel = crate::mme_portable::Cancellation::new(&stop);
        if op == "apply" {
            let Some(gpu) = &self.gpu else {
                let _ = reply.send(Err("描画の準備中です / Viewer not ready".into()));
                return;
            };
            let (device, queue) = gpu.fx_context();
            let key = self.residency.key(self.d().mcp_id);
            let tx = self.tx.clone();
            let value = Arc::new(s.fx);
            let path = self
                .d()
                .path
                .clone()
                .filter(|p| crate::project::extension(p) == "m3we" && p.is_file());
            // Slang compilation runs off the editor thread. Recheck the owner,
            // revision and GPU before publishing any of its resources.
            tauri::async_runtime::spawn_blocking(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    crate::mme_portable::Live::new(
                        &source.0,
                        &value,
                        device,
                        queue,
                        &source.1.job.toon_source(),
                        &source.1.job.fx_cancel,
                    )
                }))
                .unwrap_or_else(|_| Err(anyhow::anyhow!("FX compilation failed")));
                let _ = tx.send(Mail::FxReady(Box::new(Ready {
                    path,
                    key,
                    revision: s.revision,
                    value,
                    result,
                    stop,
                    reply,
                })));
            });
            return;
        }
        let window = self.window.clone();
        tauri::async_runtime::spawn_blocking(move || {
            let result = draw(source, s, args, path, &stop, &window);
            drop(stop);
            let _ = reply.send(result.map_err(|e| format!("{e:#}")));
        });
    }
}
