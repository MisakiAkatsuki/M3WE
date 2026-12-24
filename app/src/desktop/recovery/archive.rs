//! Per-user recovery data. Only a complete project with a published index
//! can be opened. The lock vanishes on a crash, the marker survives.
use super::*;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, Write},
    time::{SystemTime, UNIX_EPOCH},
};

const PER_KIND: usize = 5;
const BUDGET: u64 = 1024 * 1024 * 1024;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub(super) struct Entry {
    pub id: String,
    pub name: String,
    pub source: Option<PathBuf>,
    pub time: u64,
    pub frame: Option<u32>,
    pub auto: bool,
    group: String,
    modified_ns: Option<u64>,
    #[serde(skip)]
    pub recover: bool,
    #[serde(skip)]
    protected: bool,
    #[serde(skip)]
    size: u64,
}

fn valid(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, c)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                c == b'-'
            } else {
                c.is_ascii_hexdigit()
            }
        })
}

fn regular(path: &Path) -> Result<fs::Metadata> {
    let info = fs::symlink_metadata(path)?;
    ensure!(info.is_file(), "履歴ファイルが見つかりません");
    Ok(info)
}

fn stamp(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
        .min(u64::MAX as u128) as u64
}

pub(super) struct Archive {
    root: PathBuf,
    session: String,
    open: BTreeMap<u64, (PathBuf, File)>,
}

impl Archive {
    pub fn new(root: PathBuf) -> Result<Self> {
        fs::create_dir_all(&root)?;
        ensure!(
            fs::symlink_metadata(&root)?.is_dir(),
            "保存履歴のフォルダーを確認してください"
        );
        Ok(Self {
            root,
            session: project::guid()?,
            open: BTreeMap::new(),
        })
    }
    fn entry(&self, id: &str) -> Result<Entry> {
        ensure!(valid(id), "保存履歴の番号を確認してください");
        let index = self.root.join(format!("{id}.json"));
        ensure!(
            regular(&index)?.len() <= 64 * 1024,
            "履歴の情報が大きすぎます"
        );
        let mut entry: Entry = serde_json::from_slice(&fs::read(index)?)?;
        ensure!(entry.id == id, "保存履歴の番号が一致しません");
        entry.size = regular(&self.root.join(format!("{id}.m3we")))?.len();
        let marker = self.root.join(format!("{id}.pending"));
        if regular(&marker).is_ok() {
            entry.protected = true;
            entry.recover = File::open(marker).is_ok_and(|f| f.try_lock().is_ok());
        }
        Ok(entry)
    }
    pub fn entries(&self) -> Result<Vec<Entry>> {
        let mut entries = Vec::new();
        for row in fs::read_dir(&self.root)?.flatten() {
            let name = row.file_name();
            if let Some(id) = name.to_str().and_then(|s| s.strip_suffix(".json"))
                && let Ok(entry) = self.entry(id)
            {
                entries.push(entry);
            }
        }
        entries.sort_by_key(|e| std::cmp::Reverse(e.time));
        Ok(entries)
    }
    fn prune(&self, keep: &str) -> Result<()> {
        let mut groups = BTreeMap::new();
        let mut total = 0u64;
        for e in self.entries()? {
            let n = groups.entry((e.group, e.auto)).or_insert(0);
            *n += 1;
            if e.protected
                || e.id == keep
                || (*n <= PER_KIND && total.saturating_add(e.size) <= BUDGET)
            {
                total = total.saturating_add(e.size);
            } else if fs::remove_file(self.root.join(format!("{}.json", e.id))).is_ok() {
                let _ = fs::remove_file(self.root.join(format!("{}.m3we", e.id)));
            }
        }
        Ok(())
    }
    pub fn clear(&mut self, key: u64) {
        if let Some((marker, lock)) = self.open.remove(&key) {
            drop(lock);
            let _ = fs::remove_file(marker);
        }
    }
    pub fn acknowledge(&self, id: &str) {
        if self.entry(id).is_ok_and(|e| e.recover) {
            let _ = fs::remove_file(self.root.join(format!("{id}.pending")));
        }
    }
    fn make(&self, doc: &Info, auto: bool) -> Result<Entry> {
        let group = match &doc.source {
            Some(p) => p.to_string_lossy().into_owned(),
            None => format!("{}-{}", self.session, doc.key),
        };
        Ok(Entry {
            id: project::guid()?,
            name: doc.name.clone(),
            source: doc.source.clone(),
            frame: Some(doc.frame),
            time: stamp(SystemTime::now()) / 1_000_000,
            auto,
            group,
            modified_ns: None,
            recover: false,
            protected: false,
            size: 0,
        })
    }
    fn publish(&self, e: &Entry) -> Result<()> {
        let index = self.root.join(format!("{}.json", e.id));
        project::write_new_bytes(&index, &serde_json::to_vec(e)?)
    }
    pub fn auto(&mut self, info: &Info, data: project::SaveSnapshot) -> Result<()> {
        let e = self.make(info, true)?;
        let path = self.root.join(format!("{}.m3we", e.id));
        data.write_to(&path, project::SaveTarget::New)?;
        let marker = self.root.join(format!("{}.pending", e.id));
        let published = (|| -> Result<File> {
            let file = File::create_new(&marker)?;
            file.try_lock()?;
            self.publish(&e)?;
            Ok(file)
        })();
        let lock = match published {
            Ok(f) => f,
            Err(err) => {
                let _ = fs::remove_file(marker);
                let _ = fs::remove_file(path);
                return Err(err);
            }
        };
        self.clear(info.key);
        self.open.insert(info.key, (marker, lock));
        self.prune(&e.id)
    }
    pub fn manual(&self, info: &Info, mut file: File, previous: bool) -> Result<()> {
        let mut e = self.make(info, false)?;
        let meta = file.metadata()?;
        e.modified_ns = meta.modified().ok().map(stamp);
        if previous {
            e.frame = None;
            if let Some(ns) = e.modified_ns {
                if self.entries()?.iter().any(|a| {
                    !a.auto
                        && a.group == e.group
                        && a.modified_ns == Some(ns)
                        && a.size == meta.len()
                }) {
                    return Ok(());
                }
                e.time = (ns / 1_000_000).min(e.time.saturating_sub(1));
            }
        }
        let path = self.root.join(format!("{}.m3we", e.id));
        let mut out = File::create_new(&path)?;
        let result = (|| {
            ensure!(
                io::copy(&mut file, &mut out)? == meta.len(),
                "履歴へのコピーが中断されました"
            );
            out.flush()?;
            out.sync_all()?;
            self.publish(&e)
        })();
        drop(out);
        if result.is_err() {
            let _ = fs::remove_file(path);
        }
        result?;
        self.prune(&e.id)
    }
    pub fn close(mut self) {
        while let Some(&key) = self.open.keys().next() {
            self.clear(key)
        }
    }
}

pub(super) fn copy_path(root: &Path, id: &str) -> Result<PathBuf> {
    ensure!(valid(id), "保存履歴を選び直してください");
    let path = root.join(format!("{id}.m3we"));
    regular(&path)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fresh() -> Result<PathBuf> {
        let root = std::env::temp_dir().join(format!("m3we-recovery-{}", project::guid()?));
        fs::create_dir(&root)?;
        Ok(root)
    }

    #[test]
    fn crash_marker_requires_a_lost_writer_and_keeps_scenes() -> Result<()> {
        let root = fresh()?;
        let mut a = Archive::new(root.clone())?;
        let mut d = Document::new_blank();
        let key = d.recovery_id;
        d.ensure_book();
        d.book.as_mut().unwrap().meta.sequence = "Sequence B".into();
        d.switch_slot(0)?;
        assert_eq!(d.recovery_id, key);
        let info = Info::capture(&d);
        a.auto(&info, d.recovery_snapshot()?)?;
        let b = Archive::new(root.clone())?;
        assert!(!b.entries()?[0].recover);
        drop(a);
        let e = b.entries()?.pop().unwrap();
        assert!(e.recover);
        let restored = Document::open(&copy_path(&root, &e.id)?)?;
        assert_eq!(restored.book.unwrap().meta.sequence, "Sequence B");
        b.acknowledge(&e.id);
        assert!(!b.entries()?[0].recover);
        assert!(copy_path(&root, "../project").is_err());
        b.close();
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn manual_versions_survive_clean_close_and_autosave_rotation() -> Result<()> {
        let root = fresh()?;
        let source = root.join("source.m3we");
        let mut a = Archive::new(root.join("history"))?;
        let mut d = Document::new_blank();
        d.path = Some(source.clone());
        d.save_snapshot()?.write(&source, false)?;
        let previous = File::open(&source)?;
        d.frame = 12;
        d.save_snapshot()?.write(&source, true)?;
        let data = fs::read(&source)?;
        let info = Info::capture(&d);
        a.manual(&info, previous, true)?;
        a.manual(&info, File::open(&source)?, false)?;
        a.manual(&info, File::open(&source)?, true)?;
        for frame in 13..20 {
            d.frame = frame;
            a.auto(&Info::capture(&d), d.recovery_snapshot()?)?;
        }
        a.close();
        let b = Archive::new(root.join("history"))?;
        let rows = b.entries()?;
        assert!(!rows.iter().any(|r| r.recover));
        assert_eq!(rows.iter().filter(|r| r.auto).count(), PER_KIND);
        let mut frames = Vec::new();
        for r in rows.iter().filter(|r| !r.auto) {
            frames.push(Document::open(&copy_path(&b.root, &r.id)?)?.frame);
        }
        frames.sort();
        assert_eq!(frames, [0, 12]);
        assert_eq!(data, fs::read(source)?);
        b.close();
        fs::remove_dir_all(root)?;
        Ok(())
    }
}
