//! Copy a project without changing its save location, history or dirty flag.
use super::*;
use crate::project::collect::{Collection, summary};
use std::sync::atomic::AtomicUsize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Command { Show, Choose, Copy, Stop, Poll, Open, Space }

#[derive(Default)]
struct Progress {
    copied: AtomicUsize,
    total: AtomicUsize,
    stop: AtomicBool,
}
struct Task {
    progress: Arc<Progress>,
    worker: std::thread::JoinHandle<Result<(PathBuf, usize)>>,
}
#[derive(Default)]
pub(super) struct Session {
    estimate: Option<(u64, std::thread::JoinHandle<Result<crate::export::space::Space>>)>,
    parent: Option<(u64, PathBuf)>,
    task: Option<Task>,
    last: Option<(PathBuf, usize)>,
}

impl Session {
    pub(super) fn busy(&self) -> bool {
        self.task.as_ref().is_some_and(|t| !t.worker.is_finished())
    }
    fn poll(&mut self) -> Result<Value> {
        if self.task.as_ref().is_some_and(|t| t.worker.is_finished()) {
            let task = self.task.take().unwrap();
            let result = task.worker.join().map_err(|_| anyhow::anyhow!("Could not finish copying the project"))?;
            if result.is_err() && task.progress.stop.load(Ordering::Relaxed) {
                return Ok(json!({"cancelled":true}));
            }
            self.last = Some(result?);
        }
        if let Some(task) = &self.task {
            return Ok(json!({"running":true,"copied":task.progress.copied.load(Ordering::Relaxed),
                "total":task.progress.total.load(Ordering::Relaxed)}));
        }
        Ok(match &self.last {
            Some((path, count)) => json!({"path":path,"copied":count}),
            None => Value::Null,
        })
    }
}

impl Editor {
    pub(super) fn collect_assets(&mut self, command: Command, include: bool) -> Result<Value> {
        let en = self.prefs.english();
        if matches!(command, Command::Space) {
            let task = &self.collection.estimate;
            if let Some((owner,worker))=task && *owner==self.d().mcp_id {
                if !worker.is_finished(){return Ok(json!({"measuring":true}))}
                let (_,worker)=self.collection.estimate.take().unwrap();
                let space=worker.join().ok().and_then(Result::ok);
                return Ok(json!({"space":space}))
            }
            return Ok(json!({"space":null}))
        }
        if matches!(command, Command::Stop | Command::Poll) {
            if matches!(command, Command::Stop) && let Some(task) = &self.collection.task {
                task.progress.stop.store(true, Ordering::Relaxed);
            }
            return self.collection.poll();
        }
        if self.collection.task.is_some() { return self.collection.poll(); }
        if matches!(command, Command::Open) {
            let (path, _) = self.collection.last.as_ref().context("No collected project")?;
            self.queue_files(vec![path.clone()])?;
            return Ok(Value::Null);
        }
        let d = self.d();
        let id = d.mcp_id;
        let mut parent = self.collection.parent.as_ref().filter(|(owner, _)| *owner == id)
            .map(|(_, p)|p.clone()).or_else(|| d.path.as_deref().or(d.imported_project.as_deref())
                .and_then(Path::parent).map(Path::to_owned));
        let name = Path::new(&d.name).file_stem().and_then(|s|s.to_str()).filter(|s|!s.is_empty())
            .unwrap_or("M3WE").to_owned();
        if matches!(command, Command::Copy) {
            ensure!(self.after_write.is_none(),
                if en { "Finish saving first." } else { "作品の保存が終わるまでお待ちください。" });
            ensure!(self.loading.is_empty() && self.change.reading.is_none() && self.change.pending.is_none(),
                if en { "Wait for the assets to load." } else { "素材の読み込みが終わるまでお待ちください。" });
            let parent = parent.context("Choose a folder")?;
            let collection = Collection::capture(d, include)?;
            let progress = Arc::new(Progress::default());
            let meter = progress.clone();
            let worker = std::thread::Builder::new().name("M3WE collect".into()).spawn(move || {
                collection.write(&parent, &name, en, |copied, total| {
                    meter.total.store(total, Ordering::Relaxed);
                    meter.copied.store(copied, Ordering::Relaxed);
                    !meter.stop.load(Ordering::Relaxed)
                })
            })?;
            self.collection.last = None;
            self.collection.task = Some(Task {progress, worker});
            return self.collection.poll();
        }
        if matches!(command, Command::Choose) {
            let mut picker = self.picker(d, "collect").set_title(if en {
                "Choose where to create the project folder"
            } else { "作品フォルダーの作成先を選択" });
            if let Some(dir) = &parent { picker = picker.set_directory(dir); }
            if let Some(dir) = picker.pick_folder() {
                parent = Some(dir.clone());
                self.collection.parent = Some((id, dir));
            }
        }
        let dest=parent.clone();
        let stem=name.clone();
        self.collection.estimate=Collection::capture(self.d(),include).ok().and_then(|plan|{
            std::thread::Builder::new().name("M3WE asset size".into()).spawn(move||{
                plan.estimate(dest.as_deref(),&stem,en)
            }).ok().map(|worker|(id,worker))
        });
        Ok(json!({"summary":summary(self.d()), "name":name, "parent":parent}))
    }
}
