//! Read-only installation inventory. Never start a host or load an effect into M3WE.
use serde::Serialize;
use std::path::{Path, PathBuf};

#[cfg(windows)]
#[path = "link_windows.rs"]
mod platform;
#[cfg(target_os = "macos")]
#[path = "link_macos.rs"]
mod platform;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
enum State {
    Present,
    Missing,
    Invalid,
    Unreadable,
}

#[derive(Clone, Debug, Serialize)]
struct Component {
    path: PathBuf,
    state: State,
    version: Option<String>,
}

impl Component {
    fn new(path: &Path) -> Self {
        let state = match path.metadata() {
            Ok(m) if m.is_file() && m.len() > 0 => State::Present,
            Ok(_) => State::Invalid,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => State::Missing,
            Err(_) => State::Unreadable,
        };
        Self {
            path: path.to_owned(),
            state,
            version: None,
        }
    }
    fn available(&self) -> bool {
        self.state == State::Present
    }
}

#[derive(Serialize)]
struct Installation {
    mmd: bool,
    importer: Component,
    effect: Component,
    // The two Mac bundles contain separate copies of MMDFileHost.
    engines: Vec<Component>,
}

#[derive(Serialize)]
struct Location {
    path: PathBuf,
    installations: Vec<Installation>,
    unreadable: bool,
}

#[derive(Serialize)]
struct Host {
    program: Component,
    plugins: Location,
}

#[derive(Serialize)]
pub(super) struct Inventory {
    running: Component,
    editors: Vec<Component>,
    hosts: Vec<Host>,
    shared: Vec<Location>,
}

fn same_file(a: &Path, b: &Path) -> bool {
    a == b || matches!((std::fs::canonicalize(a),std::fs::canonicalize(b)), (Ok(a),Ok(b)) if a==b)
}

// Direct copies, the installer directories and adjacent copies are distinct.
// Only inspect the two product names, never crawl unrelated plug-in trees.
fn inspect_root(path: PathBuf, editor: Option<&Component>) -> Location {
    let mut dirs = vec![path.clone()];
    let mut unreadable = false;
    match std::fs::read_dir(&path) {
        Ok(entries) => {
            for entry in entries {
                let Ok(entry) = entry else {
                    unreadable = true;
                    continue;
                };
                let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
                if !(name.starts_with("m3we") || name.starts_with("mmd")) || name.ends_with(".plugin") {
                    continue;
                }
                match entry.file_type() {
                    Ok(t) if t.is_dir() => dirs.push(entry.path()),
                    Err(_) => unreadable = true,
                    _ => {}
                }
            }
        }
        Err(e) => unreadable = e.kind() != std::io::ErrorKind::NotFound,
    }
    dirs.sort();
    let mut installations = Vec::new();
    for dir in dirs {
        for (mmd, product, module) in [
            (false, "M3WE", "M3WE Importer"),
            (true, "MMD", "MMD Importer & Exporter"),
        ] {
            if let Some(install) = platform::find_link(&dir, mmd, product, module, editor) {
                installations.push(install);
            }
        }
    }
    Location {
        path,
        installations,
        unreadable,
    }
}

fn inventory() -> Inventory {
    let mut running = Component::new(&std::env::current_exe().unwrap_or_default());
    running.version = Some(env!("CARGO_PKG_VERSION").to_owned());
    let editors = platform::editors();
    let selected = editors.iter().find(|entry| entry.available());
    let mut hosts: Vec<Host> = Vec::new();
    for (program, dir) in platform::hosts() {
        if !hosts.iter().any(|h| same_file(&h.program.path, &program.path)) {
            hosts.push(Host {
                program,
                plugins: inspect_root(dir, selected),
            });
        }
    }
    let mut shared: Vec<Location> = Vec::new();
    for dir in platform::shared_dirs() {
        if !shared.iter().any(|s| same_file(&dir, &s.path)) {
            shared.push(inspect_root(dir, selected));
        }
    }
    Inventory {
        running,
        editors,
        hosts,
        shared,
    }
}

#[tauri::command]
pub(super) async fn inspect_links() -> Result<Inventory, String> {
    tauri::async_runtime::spawn_blocking(inventory)
        .await
        .map_err(|_| "inspect_links".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn absent_or_unrelated_directories_are_not_installations() -> anyhow::Result<()> {
        let dir = std::env::temp_dir().join(crate::project::guid()?);
        let scan = inspect_root(dir.clone(), None);
        assert!(!scan.unreadable && scan.installations.is_empty());
        fs::create_dir(&dir)?;
        fs::write(dir.join("unrelated.aex"), b"data")?;
        assert!(inspect_root(dir.clone(), None).installations.is_empty());
        fs::remove_file(dir.join("unrelated.aex"))?;
        fs::remove_dir(dir)?;
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn checks_missing_pairs_duplicates_and_the_actual_worker_per_copy() -> anyhow::Result<()> {
        let dir = std::env::temp_dir().join(crate::project::guid()?);
        let m3 = dir.join("M3WE Importer");
        let mmd = dir.join("MMD Importer & Exporter");
        fs::create_dir(&dir)?;
        fs::create_dir(&m3)?;
        fs::create_dir(&mmd)?;
        let files = [
            dir.join("M3WE Importer.aex"),
            m3.join("M3WE Importer.aex"),
            m3.join("M3WE Importer - Render.aex"),
            m3.join("M3WE.exe"),
            mmd.join("MMD Importer & Exporter.aex"),
            mmd.join("MMD Importer - Render.aex"),
        ];
        for file in &files {
            fs::write(file, b"test")?
        }
        let scan = inspect_root(dir.clone(), None);
        assert_eq!(scan.installations.len(), 3);
        let m = scan.installations.iter().find(|s| s.mmd).unwrap();
        assert_eq!(m.engines[0].state, State::Missing);
        let direct = scan
            .installations
            .iter()
            .find(|s| s.importer.path == files[0])
            .unwrap();
        assert_eq!(direct.effect.state, State::Missing);
        assert_eq!(direct.engines[0].state, State::Missing);
        let complete = scan
            .installations
            .iter()
            .find(|s| s.importer.path == files[1])
            .unwrap();
        assert_eq!(complete.engines[0].path, files[3]);
        let helper = mmd.join("MMDFileHost.exe");
        fs::write(&helper, b"test")?;
        let registered = Component::new(&std::env::current_exe()?);
        let scan = inspect_root(dir.clone(), Some(&registered));
        for link in &scan.installations {
            assert!(link.engines[0].available());
            assert_eq!(
                &link.engines[0].path,
                if link.mmd { &helper } else { &registered.path }
            );
        }
        for file in files {
            fs::remove_file(file)?
        }
        fs::remove_file(helper)?;
        for folder in [mmd, m3, dir] {
            fs::remove_dir(folder)?
        }
        Ok(())
    }
}
