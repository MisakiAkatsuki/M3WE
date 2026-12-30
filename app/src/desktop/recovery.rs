//! A single ordered writer keeps autosave and manual history off the playback
//! thread. Saving, closing or undoing back to a clean document retires only
//! its own crash marker. History remains available from the File menu.
use super::*;
use crate::project;
use std::{collections::BTreeMap, fs::File, thread::JoinHandle};

mod archive;
use archive::{Archive, Entry};

#[derive(Clone)]
struct Info {
    key: u64,
    source: Option<PathBuf>,
    name: String,
    frame: u32,
}
impl Info {
    fn capture(d: &Document) -> Self {
        Self {
            key: d.recovery_id,
            source: d.path.clone().or_else(|| d.imported_project.clone()),
            name: d.name.clone(),
            frame: d.frame,
        }
    }
}

enum Task {
    Store(Info, Box<project::SaveSnapshot>),
    Save(Info, Option<File>, std::io::Result<File>),
    List,
    Acknowledge(String),
    Clear(u64),
    Stop,
}

pub(super) struct Manual(mpsc::Sender<Task>, Info);
impl Manual {
    pub fn saved(self, previous: Option<File>) {
        let current = File::open(self.1.source.as_ref().unwrap());
        let _ = self.0.send(Task::Save(self.1, previous, current));
    }
}

fn root() -> Result<PathBuf> {
    Ok(crate::locations::profile()?.join("Recovery"))
}

pub(super) struct Event {
    key: Option<u64>,
    result: Result<Option<(bool, Vec<Entry>)>>,
}

fn writer(tx: clock::Inbox, rx: mpsc::Receiver<Task>) {
    let send = |key, result| {
        let _ = tx.send(Mail::Recovery(Event { key, result }));
    };
    let mut store = match root().and_then(Archive::new) {
        Ok(archive) => archive,
        Err(e) => {
            send(None, Err(e));
            return;
        }
    };
    match store.entries() {
        Ok(mut entries) => {
            entries.retain(|e| e.recover);
            if !entries.is_empty() {
                send(None, Ok(Some((true, entries))));
            }
        }
        Err(e) => send(None, Err(e)),
    }
    while let Ok(task) = rx.recv() {
        match task {
            Task::Store(info, data) => send(Some(info.key), store.auto(&info, *data).map(|_| None)),
            Task::Save(info, previous, current) => {
                let before = previous
                    .map(|file| store.manual(&info, file, true))
                    .transpose();
                let after = current
                    .map_err(anyhow::Error::from)
                    .and_then(|file| store.manual(&info, file, false));
                if let Err(e) = before.and(after) {
                    send(None, Err(e));
                }
            }
            Task::List => send(None, store.entries().map(|items| Some((false, items)))),
            Task::Clear(key) => store.clear(key),
            Task::Acknowledge(id) => store.acknowledge(&id),
            Task::Stop => {
                store.close();
                return;
            }
        }
    }
    // On an unexpected disconnect leave the last complete autosave marked.
}

#[derive(PartialEq)]
struct Revision {
    scenes: Vec<(u64, u64)>,
    names: Vec<String>,
    pending: Option<(u64, u32)>,
}
impl Revision {
    fn of(d: &Document) -> Self {
        let mut scenes = vec![(d.mcp_id, d.changed)];
        let mut names = Vec::new();
        if let Some(book) = &d.book {
            scenes.extend(book.parked.values().map(|v| (v.mcp_id, v.changed)));
            scenes.sort_unstable();
            names.push(book.meta.sequence.clone());
            names.extend(book.meta.names.values().cloned());
        }
        Self {
            scenes,
            names,
            pending: d.has_drafts().then_some((d.version, d.frame)),
        }
    }
}

struct Watch {
    due: Instant,
    captured: Option<Revision>,
}
#[derive(Default)]
pub(super) struct History {
    worker: Option<(mpsc::Sender<Task>, JoinHandle<()>)>,
    scan: Option<Instant>,
    writing: Option<u64>,
    watched: BTreeMap<u64, Watch>,
    panel: Option<(bool, Vec<Entry>)>,
    warned: bool,
}

impl History {
    pub fn start(&mut self, tx: clock::Inbox) -> Result<()> {
        let (sender, receiver) = mpsc::channel();
        let join = std::thread::Builder::new()
            .name("M3WE recovery".into())
            .spawn(move || writer(tx, receiver))?;
        self.worker = Some((sender, join));
        Ok(())
    }
    pub fn finish(&mut self) {
        if let Some((tx, join)) = self.worker.take() {
            let _ = tx.send(Task::Stop);
            let _ = join.join();
        }
    }
    fn queue(&self, task: Task) -> Result<()> {
        ensure!(
            self.worker
                .as_ref()
                .is_some_and(|(tx, _)| tx.send(task).is_ok()),
            "保存履歴を利用できません"
        );
        Ok(())
    }
    pub fn manual(&self, d: &Document, path: &Path) -> Option<Manual> {
        let mut info = Info::capture(d);
        info.name = path.file_name()?.to_string_lossy().into_owned();
        info.source = Some(path.to_owned());
        Some(Manual(self.worker.as_ref()?.0.clone(), info))
    }
    pub fn clear(&mut self, key: u64) {
        if self.watched.remove(&key).is_some() {
            let _ = self.queue(Task::Clear(key));
        }
    }
    pub fn restored(&self, id: String) {
        let _ = self.queue(Task::Acknowledge(id));
    }

    fn tick(
        &mut self,
        now: Instant,
        tabs: &[Document],
        saving: &BTreeMap<u64, PathBuf>,
        interval: Duration,
    ) -> Result<()> {
        for d in tabs {
            let key = d.recovery_id;
            if saving.contains_key(&d.mcp_id) {
                continue;
            }
            if !d.dirty() {
                self.clear(key);
                continue;
            }
            let watch = self.watched.entry(key).or_insert_with(|| Watch {
                due: now + Duration::from_secs(5),
                captured: None,
            });
            if self.writing.is_some() || now < watch.due {
                continue;
            }
            let rev = Revision::of(d);
            if watch.captured.as_ref() == Some(&rev) {
                continue;
            }
            watch.due = now + interval;
            let data = d.recovery_snapshot()?;
            self.queue(Task::Store(Info::capture(d), Box::new(data)))?;
            self.watched.get_mut(&key).unwrap().captured = Some(rev);
            self.writing = Some(key);
        }
        Ok(())
    }

    pub(super) fn reschedule(&mut self, old: Duration, new: Duration) {
        for watch in self.watched.values_mut() {
            if watch.captured.is_some() {
                watch.due = watch.due - old + new;
            }
        }
    }

    pub fn state(&self, english: bool) -> Value {
        let Some((startup, items)) = &self.panel else {
            return Value::Null;
        };
        let rows:Vec<_>=items.iter().map(|e|json!({
            "id":e.id,"name":Document::project_label(&e.name, e.source.is_some(), english),"source":e.source,"time":e.time,"frame":e.frame,"auto":e.auto,"recover":e.recover
        })).collect();
        json!({"startup":startup,"rows":rows})
    }
}

impl Editor {
    pub(super) fn recovery_event(&mut self, event: Event) {
        if let Some(key) = event.key {
            self.recovery.writing = None;
            if event.result.is_err()
                && let Some(w) = self.recovery.watched.get_mut(&key)
            {
                w.captured = None;
            }
        }
        match event.result {
            Ok(Some((startup, entries))) => {
                if !startup || self.recovery.panel.is_none() {
                    self.recovery.panel = Some((startup, entries));
                }
            }
            Ok(None) => {
                self.recovery.warned = false;
                return;
            }
            Err(e) => {
                if self.recovery.warned {
                    return;
                }
                self.recovery.warned = true;
                self.messages.push(if self.prefs.english() {
                    format!("Save history is unavailable. Save your project manually.\n{e}")
                } else {
                    format!("保存履歴を利用できません。作品を手動で保存してください。\n{e}")
                });
            }
        }
        self.send_state();
    }
    pub(super) fn recovery_wait(&mut self, idle: Option<Duration>) -> Option<Duration> {
        if self.recovery.worker.is_none() || self.play.is_some() {
            return idle;
        }
        let now = Instant::now();
        if self.recovery.scan.is_none_or(|at| at <= now) {
            self.recovery.scan = Some(now + Duration::from_secs(1));
            if self.loading.is_empty()
                && self.decision.is_none()
                && !self.handles.is_dragging()
                && self.preset_wait().is_none()
                && let Err(e) = self.recovery.tick(now, &self.tabs, &self.saving, self.prefs.recovery_interval())
            {
                self.recovery_event(Event {
                    key: None,
                    result: Err(e),
                });
            }
        }
        if self.recovery.watched.is_empty() && !self.tabs.iter().any(Document::dirty) {
            return idle;
        }
        Some(
            idle.unwrap_or(Duration::MAX)
                .min(self.recovery.scan.unwrap().saturating_duration_since(now)),
        )
    }
    pub(super) fn recovery_action(&mut self, command: &str, id: Option<String>) -> Result<()> {
        match command {
            "history" => self.recovery.queue(Task::List)?,
            "close" => self.recovery.panel = None,
            "dismiss" => {
                if let Some((true, items)) = self.recovery.panel.take() {
                    for item in items {
                        self.recovery.restored(item.id);
                    }
                }
            }
            "open" => {
                let (_, items) = self
                    .recovery
                    .panel
                    .as_ref()
                    .context("保存履歴を開いてください")?;
                let item = items
                    .iter()
                    .find(|e| Some(&e.id) == id.as_ref())
                    .context("開く履歴を選択してください")?;
                let path = archive::copy_path(&root()?, &item.id)?;
                let name = Path::new(Document::project_label(&item.name, item.source.is_some(), self.prefs.english()))
                    .file_stem()
                    .unwrap_or_default()
                    .to_string_lossy();
                let label = match (self.prefs.english(), item.auto) {
                    (true, true) => " (recovered)",
                    (true, false) => " (history)",
                    (false, true) => "（復旧）",
                    (false, false) => "（保存履歴）",
                };
                let mut title = format!("{name}{label}.m3we");
                let mut serial = 2;
                while self.tabs.iter().any(|tab| tab.name == title) {
                    title = format!("{name}{label} {serial}.m3we");
                    serial += 1;
                }
                self.restore_copy(path, item.id.clone(), title)?;
                self.recovery.panel = None;
            }
            _ => anyhow::bail!("保存履歴の操作を確認してください"),
        }
        Ok(())
    }
}
