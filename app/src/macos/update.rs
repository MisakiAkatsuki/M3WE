//! Apple Silicon updates stay on the installed volume. Stage as the current
//! user and require an atomic exchange. Never prompt for elevated privileges.
use super::UpdateResult;
use anyhow::{Result, ensure};
use std::{
    ffi::CString,
    fs::{self, File, Permissions},
    io::{self, Read},
    os::unix::{ffi::OsStrExt, fs::PermissionsExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const EXECUTABLE: &str = "Contents/MacOS/M3WE";
const CURRENT: &str = env!("CARGO_PKG_VERSION");
const APP_ID: &str = "studio.m3we.editor";

pub(super) fn other_instance() -> bool {
    // SAFETY: libproc takes byte capacities and returns a count of PIDs or
    // the number of bytes in the process name. Reject incomplete snapshots.
    unsafe {
        let count = libc::proc_listallpids(std::ptr::null_mut(), 0);
        if count <= 0 {
            return true;
        }
        let mut pids = vec![0i32; count as usize + 64];
        let n = libc::proc_listallpids(pids.as_mut_ptr().cast(), size_of_val(&pids[..]) as i32);
        if n <= 0 || n as usize >= pids.len() {
            return true;
        }
        let mut name = [0u8; 1024];
        pids[..n as usize].iter().any(|&pid| {
            pid > 0
                && pid as u32 != std::process::id()
                && libc::proc_name(pid, name.as_mut_ptr().cast(), name.len() as u32) == 4
                && &name[..4] == b"M3WE"
        })
    }
}

fn bundle_matches(app: &Path, version: &str) -> bool {
    let path = app.join("Contents/Info.plist");
    if !path.symlink_metadata().is_ok_and(|m| m.is_file() && m.len() <= 1024 * 1024) {
        return false;
    }
    let Ok(plist::Value::Dictionary(info)) = plist::Value::from_file(path) else { return false };
    [
        ("CFBundleIdentifier", APP_ID),
        ("CFBundleExecutable", "M3WE"),
        ("CFBundlePackageType", "APPL"),
        ("CFBundleVersion", version),
        ("CFBundleShortVersionString", version),
    ]
    .iter()
    .all(|&(key, value)| info.get(key).and_then(plist::Value::as_string) == Some(value))
}

fn installed_at(exe: &Path) -> Option<PathBuf> {
    let app = exe.ancestors().nth(3)?;
    if !exe.is_absolute()
        || app.extension()? != "app"
        || app.join(EXECUTABLE) != exe
        || exe.canonicalize().ok()? != exe
        || !bundle_matches(app, CURRENT)
    {
        return None;
    }
    let parent = CString::new(app.parent()?.as_os_str().as_bytes()).ok()?;
    // SAFETY: the NUL-terminated path lives through access().
    if unsafe { libc::access(parent.as_ptr(), libc::W_OK | libc::X_OK) } != 0 {
        return None;
    }
    Some(app.to_owned())
}

pub(super) fn installed() -> UpdateResult<PathBuf> {
    std::env::current_exe().ok().and_then(|path| installed_at(&path)).ok_or("location")
}

// The update packer writes only regular USTAR members. Ignore ownership and
// special bits and never interpret links, device files or extended headers.
fn unpack(bytes: &[u8], root: &Path, version: &str) -> Result<PathBuf> {
    let mut archive = tar::Archive::new(flate2::bufread::GzDecoder::new(bytes));
    let mut remaining = 1024 * 1024 * 1024u64;
    for (index, entry) in archive.entries()?.raw(true).enumerate() {
        let mut entry = entry?;
        ensure!(index < 4096 && entry.header().entry_type().is_file() && entry.size() <= remaining);
        remaining -= entry.size();
        let raw = entry.path_bytes();
        let name = std::str::from_utf8(&raw)?;
        ensure!(
            name.starts_with("M3WE.app/Contents/")
                && !name.contains(['\\', '\0'])
                && name.split('/').all(|part| !part.is_empty() && !part.starts_with('.'))
        );
        let dest = root.join(name);
        fs::create_dir_all(dest.parent().unwrap())?;
        let mode = if entry.header().mode()? & 0o111 == 0 { 0o644 } else { 0o755 };
        let mut file = File::create_new(dest)?;
        ensure!(io::copy(&mut entry, &mut file)? == entry.size());
        file.set_permissions(Permissions::from_mode(mode))?;
        file.sync_all()?;
    }
    // Consume the gzip trailer (including its checksum) and allow tar padding only.
    let mut gz = archive.into_inner();
    let mut padding = Vec::new();
    gz.by_ref().take(16385).read_to_end(&mut padding)?;
    ensure!(padding.len() <= 16384 && padding.iter().all(|&byte| byte == 0) && gz.into_inner().is_empty());
    let app = root.join("M3WE.app");
    ensure!(bundle_matches(&app, version));
    let mut binary = File::open(app.join(EXECUTABLE))?;
    let mut header = [0; 16];
    binary.read_exact(&mut header)?;
    ensure!(
        binary.metadata()?.permissions().mode() & 0o111 != 0
            && header[..8] == [0xcf, 0xfa, 0xed, 0xfe, 12, 0, 0, 1]
            && header[12..] == 2u32.to_le_bytes()
    );
    Ok(app)
}

fn exchange(left: &Path, right: &Path) -> io::Result<()> {
    let left = CString::new(left.as_os_str().as_bytes())?;
    let right = CString::new(right.as_os_str().as_bytes())?;
    // SAFETY: both NUL-terminated paths are live. On a filesystem without
    // RENAME_SWAP there is deliberately no delete-and-copy fallback.
    if unsafe { libc::renamex_np(left.as_ptr(), right.as_ptr(), libc::RENAME_SWAP) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn activate(
    app: &Path,
    stage: tempfile::TempDir,
    next: &Path,
    launch: impl FnOnce(&Path) -> io::Result<()>,
) -> UpdateResult<()> {
    exchange(app, next).map_err(|_| "install")?;
    if launch(&app.join(EXECUTABLE)).is_err() {
        if exchange(app, next).is_err() {
            // Never delete the previous copy on an unsuccessful rollback.
            let _ = stage.keep();
            return Err("rollback");
        }
        return Err("install");
    }
    Ok(())
}

pub(super) fn install(bytes: &[u8], version: &str) -> UpdateResult<()> {
    let app = installed()?;
    let parent = app.parent().ok_or("location")?;
    let stage = tempfile::Builder::new()
        .prefix(".m3we-update-")
        .permissions(Permissions::from_mode(0o700))
        .tempdir_in(parent)
        .map_err(|_| "location")?;
    let next = unpack(bytes, stage.path(), version).map_err(|e| {
        if e.downcast_ref::<io::Error>().is_some_and(|err| err.raw_os_error().is_some()) {
            "install"
        } else {
            "package"
        }
    })?;
    if other_instance() {
        return Err("running");
    }
    if installed()? != app {
        return Err("location");
    }
    activate(&app, stage, &next, |exe| {
        // Start exactly this copy, with no old document or rendering arguments.
        let mut child = Command::new(exe)
            .current_dir(parent)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        // macOS can reject a damaged executable just after spawn succeeded.
        for _ in 0..10 {
            std::thread::sleep(std::time::Duration::from_millis(50));
            if child.try_wait()?.is_some() {
                return Err(io::Error::other("startup failed"));
            }
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metadata(version: &str) -> Vec<u8> {
        let mut info = plist::Dictionary::new();
        for (key, value) in [
            ("CFBundleIdentifier", APP_ID),
            ("CFBundleExecutable", "M3WE"),
            ("CFBundlePackageType", "APPL"),
            ("CFBundleVersion", version),
            ("CFBundleShortVersionString", version),
        ] {
            info.insert(key.into(), value.into());
        }
        let mut out = Vec::new();
        plist::Value::Dictionary(info).to_writer_xml(&mut out).unwrap();
        out
    }

    #[test]
    fn only_the_current_application_is_eligible() {
        let root = tempfile::tempdir().unwrap();
        let app = root.path().canonicalize().unwrap().join("テスト.app");
        let exe = app.join(EXECUTABLE);
        fs::create_dir_all(exe.parent().unwrap()).unwrap();
        File::create(&exe).unwrap();
        assert!(installed_at(&exe).is_none());
        let info = app.join("Contents/Info.plist");
        fs::write(&info, metadata("1.0.0")).unwrap();
        assert!(installed_at(&exe).is_none());
        fs::write(info, metadata(CURRENT)).unwrap();
        assert_eq!(installed_at(&exe).unwrap(), app);
        assert!(installed_at(&app.join("M3WE")).is_none());
        assert!(installed_at(Path::new("/tmp/target/debug/M3WE")).is_none());
    }

    fn package(extra: Option<(&str, tar::EntryType)>) -> Vec<u8> {
        let stream = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut archive = tar::Builder::new(stream);
        let mut add = |path: &str, kind: tar::EntryType, data: &[u8]| {
            let mut header = tar::Header::new_ustar();
            header.set_entry_type(kind);
            header.set_size(data.len() as u64);
            header.set_mode(0o755);
            archive.append_data(&mut header, path, data).unwrap();
        };
        add("M3WE.app/Contents/Info.plist", tar::EntryType::Regular, &metadata("27.101.1"));
        add(
            "M3WE.app/Contents/MacOS/M3WE",
            tar::EntryType::Regular,
            &[0xcf, 0xfa, 0xed, 0xfe, 12, 0, 0, 1, 0, 0, 0, 0, 2, 0, 0, 0],
        );
        if let Some((path, kind)) = extra {
            add(path, kind, &[])
        }
        archive.into_inner().unwrap().finish().unwrap()
    }

    #[test]
    fn stage_rejects_wrong_version_duplicate_link_extra_root_and_truncation() {
        let stage = |data: &[u8], version: &str| {
            let dir = tempfile::tempdir().unwrap();
            unpack(data, dir.path(), version).is_ok()
        };
        let data = package(None);
        assert!(stage(&data, "27.101.1"));
        assert!(!stage(&data, "27.101.2"));
        assert!(!stage(&data[..data.len() - 1], "27.101.1"));
        for entry in [
            ("M3WE.app/Contents/Info.plist", tar::EntryType::Regular),
            ("M3WE.app/Contents/Link", tar::EntryType::Symlink),
            ("M3WE.app/Contents/Hard", tar::EntryType::Link),
            ("Other.app/Contents/f", tar::EntryType::Regular),
        ] {
            assert!(!stage(&package(Some(entry)), "27.101.1"))
        }
    }

    #[test]
    fn swap_restores_old_copy_if_launch_fails() {
        let root = tempfile::tempdir().unwrap();
        let app = root.path().join("M3WE.app");
        fs::create_dir(&app).unwrap();
        File::create(app.join("old")).unwrap();
        for fail in [true, false] {
            let stage = tempfile::tempdir_in(root.path()).unwrap();
            let next = unpack(&package(None), stage.path(), "27.101.1").unwrap();
            let result = activate(&app, stage, &next, |exe| {
                assert_eq!(exe, app.join(EXECUTABLE));
                assert!(exe.is_file());
                if fail { Err(io::Error::other("simulated launch error")) } else { Ok(()) }
            });
            assert_eq!(result.is_err(), fail);
            assert_eq!(app.join("old").is_file(), fail);
            assert_eq!(app.join(EXECUTABLE).is_file(), !fail);
            assert!(!next.exists());
        }
    }
}
