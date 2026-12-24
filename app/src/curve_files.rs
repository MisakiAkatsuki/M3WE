//! Worker-side storage for the shared interpolation curve library.
use anyhow::{Context, Result, ensure};
use serde::{
    Deserialize, Deserializer, Serialize, Serializer,
    de::{MapAccess, SeqAccess, Visitor},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
};

pub(super) type Library = BTreeMap<String, [u8; 4]>;
const MAX_BYTES: usize = 131_072;
const MAX_ENTRIES: usize = 128;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub(crate) struct Entry {
    pub name: String,
    pub xy: [u8; 4],
}

#[derive(Default)]
enum Format {
    #[default]
    Array,
    Dictionary,
}

#[derive(Default)]
struct Saved {
    format: Format,
    entries: Vec<Entry>,
}

// The graph uses a name-sorted map. Decode its older JSON objects in file
// order first, so duplicate keys cannot silently replace another curve.
impl<'de> Deserialize<'de> for Saved {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Curves;
        impl<'de> Visitor<'de> for Curves {
            type Value = Saved;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a curve list or a map of named curves")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Saved, A::Error> {
                let mut saved = Saved::default();
                while let Some(entry) = seq.next_element()? {
                    saved.entries.push(entry);
                }
                Ok(saved)
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Saved, A::Error> {
                let mut entries = Vec::new();
                while let Some((name, xy)) = map.next_entry()? {
                    entries.push(Entry { name, xy });
                }
                Ok(Saved {
                    format: Format::Dictionary,
                    entries,
                })
            }
        }
        deserializer.deserialize_any(Curves)
    }
}

impl Serialize for Saved {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.format {
            Format::Array => self.entries.serialize(serializer),
            Format::Dictionary => {
                serializer.collect_map(self.entries.iter().map(|e| (&e.name, e.xy)))
            }
        }
    }
}

fn location() -> Result<PathBuf> {
    let root = std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA がありません")?;
    Ok(PathBuf::from(root).join("studio.m3we.editor").join("curves.json"))
}

fn validate(entries: &[Entry]) -> Result<()> {
    ensure!(
        entries.len() <= MAX_ENTRIES
            && entries.iter().all(|e| e.name.chars().count() <= 40
                && !e.name.trim().is_empty()
                && !e.name.chars().any(char::is_control)
                && e.xy.iter().all(|v| *v <= 127)),
        "カーブライブラリの形式が不正です"
    );
    let mut names = BTreeSet::new();
    for entry in entries {
        ensure!(
            names.insert(entry.name.to_ascii_lowercase()),
            "カーブ名が重複しています　{}",
            entry.name
        );
    }
    Ok(())
}

pub(crate) fn read_entries() -> Result<Vec<Entry>> {
    Ok(read_saved(&location()?)?.entries)
}

pub(super) fn read() -> Result<Library> {
    read_at(&location()?)
}

fn read_at(path: &Path) -> Result<Library> {
    Ok(read_saved(path)?
        .entries
        .into_iter()
        .map(|e| (e.name, e.xy))
        .collect())
}

fn read_saved(path: &Path) -> Result<Saved> {
    let input = match File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Saved::default()),
        Err(e) => return Err(e.into()),
    };
    let mut bytes = Vec::new();
    input.take((MAX_BYTES + 1) as u64).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= MAX_BYTES,
        "カーブライブラリの上限を超えています"
    );
    let saved: Saved = serde_json::from_slice(&bytes)?;
    validate(&saved.entries)?;
    Ok(saved)
}

// Lock a separate stable file: renaming the JSON must not release the lock.
// The handle owns exclusivity, so a crash never leaves a stale lock to remove.
fn writer(root: &Path) -> Result<File> {
    let mut options = File::options();
    options.write(true).create(true).truncate(false);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(0);
    }
    options.open(root.join(".curves.lock"))
        .context("カーブライブラリの書き込み権を取得できません。ほかの保存処理が終わってから再試行してください")
}

pub(super) fn store(current: &Library, next: &Library) -> Result<()> {
    store_at(&location()?, current, next)
}

fn store_at(file: &Path, current: &Library, next: &Library) -> Result<()> {
    update_at(file, |entries| {
        ensure!(
            current.len() == entries.len()
                && entries.iter().all(|e| current.get(&e.name) == Some(&e.xy)),
            "カーブライブラリが更新されています。開き直してください"
        );
        // New registrations go first, as in the interpolation panel. Keep
        // existing entries in disk order even when the graph shows them sorted.
        let mut ordered: Vec<_> = next
            .iter()
            .filter(|(name, _)| !current.contains_key(*name))
            .map(|(name, &xy)| Entry {
                name: name.clone(),
                xy,
            })
            .collect();
        ordered.extend(entries.into_iter().filter_map(|mut e| {
            e.xy = *next.get(&e.name)?;
            Some(e)
        }));
        Ok(ordered)
    })
}

pub(crate) fn store_entries(current: &[Entry], next: &[Entry]) -> Result<()> {
    store_entries_at(&location()?, current, next)
}

fn store_entries_at(file: &Path, current: &[Entry], next: &[Entry]) -> Result<()> {
    update_at(file, |entries| {
        ensure!(
            entries == current,
            "カーブライブラリが更新されています。補間パネルを開き直してください"
        );
        Ok(next.to_vec())
    })
}

fn update_at(file: &Path, change: impl FnOnce(Vec<Entry>) -> Result<Vec<Entry>>) -> Result<()> {
    let root = file.parent().context("登録先がありません")?;
    fs::create_dir_all(root)?;
    let _writer = writer(root)?;
    let mut saved = read_saved(file)?;
    saved.entries = change(saved.entries)?;
    validate(&saved.entries)?;
    let bytes = serde_json::to_vec_pretty(&saved)?;
    ensure!(
        bytes.len() <= MAX_BYTES,
        "カーブライブラリの上限を超えています"
    );
    let temp = root.join(format!(".curves-{}.tmp", std::process::id()));
    let mut output = File::create_new(&temp)?;
    let written = output.write_all(&bytes).and_then(|_| output.sync_all());
    drop(output);
    let publish = written.and_then(|_| fs::rename(&temp, file));
    if publish.is_err() {
        let _ = fs::remove_file(temp);
    }
    Ok(publish?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str) -> Entry {
        Entry {
            name: name.into(),
            xy: [8, 12, 96, 127],
        }
    }

    #[test]
    fn panel_and_graph_keep_order_and_existing_json_format() -> Result<()> {
        let root = std::env::temp_dir().join(format!("M3WE-curves-{}", crate::clips::id()));
        fs::create_dir(&root)?;
        let file = root.join("curves.json");
        for dictionary in [false, true] {
            if dictionary {
                fs::write(&file, br#"{"Z":[8,12,96,127],"A":[8,12,96,127]}"#)?;
            } else {
                store_entries_at(&file, &[], &[entry("Z"), entry("A")])?;
            }
            let original = read_saved(&file)?.entries;
            assert_eq!(original, [entry("Z"), entry("A")]);
            let panel = [entry("新規"), entry("Z"), entry("A")];
            store_entries_at(&file, &original, &panel)?;
            assert_eq!(read_saved(&file)?.entries, panel);
            // The panel's next edit uses its in-memory order, without reloading.
            store_entries_at(&file, &panel, &original)?;
            let current = read_at(&file)?;
            let mut next = current.clone();
            next.insert("B".into(), [1, 2, 3, 4]);
            store_at(&file, &current, &next)?;
            assert_eq!(read_at(&file)?, next);
            let saved = read_saved(&file)?;
            assert_eq!(matches!(saved.format, Format::Dictionary), dictionary);
            assert_eq!(
                saved
                    .entries
                    .iter()
                    .map(|e| e.name.as_str())
                    .collect::<Vec<_>>(),
                ["B", "Z", "A"]
            );
            assert!(store_entries_at(&file, &original, &[]).is_err());
            assert_eq!(read_saved(&file)?.entries, saved.entries);
            fs::remove_file(&file)?;
        }
        fs::remove_file(root.join(".curves.lock"))?;
        fs::remove_dir(root)?;
        Ok(())
    }

    #[test]
    fn duplicate_names_in_either_format_cannot_be_silently_overwritten() -> Result<()> {
        let root = std::env::temp_dir().join(format!("M3WE-curves-{}", crate::clips::id()));
        fs::create_dir(&root)?;
        let file = root.join("curves.json");
        for input in [
            r#"{"X":[8,12,96,127],"X":[0,0,0,0]}"#,
            r#"[{"name":"X","xy":[8,12,96,127]},{"name":"X","xy":[0,0,0,0]}]"#,
        ] {
            fs::write(&file, input)?;
            assert!(read_at(&file).is_err());
            assert!(
                store_at(
                    &file,
                    &Library::from([("X".into(), [0; 4])]),
                    &Library::new()
                )
                .is_err()
            );
            assert_eq!(fs::read_to_string(&file)?, input);
        }
        fs::remove_file(file)?;
        fs::remove_file(root.join(".curves.lock"))?;
        fs::remove_dir(root)?;
        Ok(())
    }

    #[test]
    fn stale_or_blocked_save_preserves_saved_curves() -> Result<()> {
        let root = std::env::temp_dir().join(format!("M3WE-curves-{}", crate::clips::id()));
        fs::create_dir(&root)?;
        let file = root.join("curves.json");
        let initial = read_at(&file)?;
        let saved = Library::from([("緩急".into(), [20, 7, 95, 127])]);
        store_at(&file, &initial, &saved)?;
        assert_eq!(read_at(&file)?, saved);
        let original = fs::read(&file)?;
        assert!(store_at(&file, &initial, &initial).is_err());
        #[cfg(windows)]
        {
            let _blocked = writer(&root)?;
            assert!(store_at(&file, &saved, &initial).is_err());
        }
        let temp = root.join(format!(".curves-{}.tmp", std::process::id()));
        File::create_new(&temp)?.write_all(b"occupied")?;
        assert!(store_at(&file, &saved, &initial).is_err());
        assert_eq!(fs::read(&temp)?, b"occupied");
        assert_eq!(fs::read(&file)?, original);
        fs::remove_file(temp)?;
        store_at(&file, &saved, &initial)?;
        assert_eq!(read_at(&file)?, initial);
        fs::remove_file(file)?;
        fs::remove_file(root.join(".curves.lock"))?;
        fs::remove_dir(root)?;
        Ok(())
    }
}
