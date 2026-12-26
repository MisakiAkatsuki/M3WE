use super::{Component, Installation, State, same_file};
use std::{
    ffi::OsString,
    mem::size_of,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
};
use windows::{
    Win32::Storage::FileSystem::{
        GetFileVersionInfoSizeW, GetFileVersionInfoW, VS_FFI_SIGNATURE, VS_FIXEDFILEINFO, VerQueryValueW,
    },
    core::{PCWSTR, w},
};
use winreg::{
    RegKey,
    enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, REG_SZ},
    types::FromRegValue,
};

fn version(path: &Path) -> Option<[u32; 4]> {
    let wide: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    // The version resource is data, not executable code. Verify both the
    // returned size and the location of the fixed record before reading it.
    unsafe {
        let name = PCWSTR(wide.as_ptr());
        let size = GetFileVersionInfoSizeW(name, None);
        if size == 0 || size > 4 * 1024 * 1024 {
            return None;
        }
        let mut data = vec![0u32; (size as usize).div_ceil(4)];
        let base = data.as_mut_ptr().cast();
        GetFileVersionInfoW(name, None, size, base).ok()?;
        let mut info = std::ptr::null_mut();
        let mut len = 0;
        let block = size_of::<VS_FIXEDFILEINFO>();
        if !VerQueryValueW(base, w!("\\"), &mut info, &mut len).as_bool()
            || (len as usize) < block
            || (info as usize).checked_sub(base as usize)?.checked_add(block)? > size as usize
        {
            return None;
        }
        let file = info.cast::<VS_FIXEDFILEINFO>().read_unaligned();
        if file.dwSignature != VS_FFI_SIGNATURE as u32 {
            return None;
        }
        let (ms, ls) = (file.dwFileVersionMS, file.dwFileVersionLS);
        Some([ms >> 16, ms & 0xffff, ls >> 16, ls & 0xffff])
    }
}

fn product_version([a, b, c, d]: [u32; 4]) -> String {
    // The plugin resource records year, month, day and build. Tauri stores
    // the app version as YY.MMDD.build.0.
    if (2000..=2099).contains(&a) && (1..=12).contains(&b) && (1..=31).contains(&c) {
        format!("{}.{}.{}", a - 2000, b * 100 + c, d)
    } else if d == 0 {
        format!("{a}.{b}.{c}")
    } else {
        format!("{a}.{b}.{c}.{d}")
    }
}

fn file(path: &Path) -> Component {
    let mut c = Component::new(path);
    if c.available() {
        c.version = version(path).map(product_version);
    }
    c
}

fn local_path(path: &Path) -> bool {
    let s = path.as_os_str().as_encoded_bytes();
    s.len() >= 3 && s[0].is_ascii_alphabetic() && s[1] == b':' && s[2] == b'\\'
}
fn editor_path(path: &Path) -> bool {
    let s = path.to_string_lossy();
    local_path(path)
        && !s.contains('"')
        && !s.contains("..\\")
        && s.to_ascii_lowercase().ends_with("\\m3we.exe")
}

pub(super) fn editors() -> Vec<Component> {
    let mut found: Vec<Component> = Vec::new();
    for hive in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        let Ok(key) =
            RegKey::predef(hive).open_subkey(r"Software\Microsoft\Windows\CurrentVersion\App Paths\M3WE.exe")
        else {
            continue;
        };
        let Ok(value) = key.get_raw_value("") else {
            continue;
        };
        if value.vtype != REG_SZ {
            continue;
        }
        let Ok(path) = OsString::from_reg_value(&value) else {
            continue;
        };
        let path = PathBuf::from(path);
        if editor_path(&path) && !found.iter().any(|e| same_file(&e.path, &path)) {
            found.push(file(&path))
        }
    }
    found
}

pub(super) fn hosts() -> Vec<(Component, PathBuf)> {
    let mut hosts = Vec::new();
    let Ok(ae) = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(r"Software\Adobe\After Effects") else {
        return hosts;
    };
    let mut versions: Vec<_> = ae
        .enum_keys()
        .flatten()
        .filter_map(|name| {
            let (major, minor) = name.split_once('.')?;
            let major = major.parse::<u32>().ok()?;
            let minor = minor.parse::<u32>().ok()?;
            (major >= 25).then_some((major, minor, name))
        })
        .collect();
    versions.sort_by(|a, b| b.cmp(a));
    for (_, _, name) in versions {
        let Ok(config) = ae.open_subkey(&name) else {
            continue;
        };
        let Ok(path) = config.get_value::<OsString, _>("PluginInstallPath") else {
            continue;
        };
        let dir = PathBuf::from(path);
        if !local_path(&dir) {
            continue;
        }
        let Some(base) = dir.parent() else { continue };
        let mut host = Component::new(&base.join("AfterFX.exe"));
        host.version = Some(version(&host.path).map_or(name, |[a, b, c, _]| format!("{a}.{b}.{c}")));
        hosts.push((host, dir));
    }
    hosts
}

pub(super) fn shared_dirs() -> Vec<PathBuf> {
    std::env::var_os("ProgramFiles")
        .map(PathBuf::from)
        .filter(|p| local_path(p))
        .map(|p| p.join(r"Adobe\Common\Plug-ins\7.0\MediaCore"))
        .into_iter()
        .collect()
}

pub(super) fn find_link(
    dir: &Path,
    mmd: bool,
    product: &str,
    module: &str,
    editor: Option<&Component>,
) -> Option<Installation> {
    let importer = file(&dir.join(format!("{module}.aex")));
    let effect = file(&dir.join(format!("{product} Importer - Render.aex")));
    if importer.state == State::Missing
        && effect.state == State::Missing
        && !(mmd && dir.join("MMDFileHost.exe").is_file())
    {
        return None;
    }
    let engine = if mmd {
        file(&dir.join("MMDFileHost.exe"))
    } else {
        editor.cloned().unwrap_or_else(|| file(&dir.join("M3WE.exe")))
    };
    Some(Installation {
        mmd,
        importer,
        effect,
        engines: vec![engine],
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn paths_and_resource_versions_match_the_installer() {
        for p in [r"C:\Tools\M3WE.exe", r"D:\日本語\m3we.EXE"] {
            assert!(editor_path(Path::new(p)))
        }
        for p in [
            r"M3WE.exe",
            r"\\share\M3WE.exe",
            r"C:\one\..\M3WE.exe",
            r"C:\M3WE.exe.bak",
            r#""C:\M3WE.exe""#,
        ] {
            assert!(!editor_path(Path::new(p)));
        }
        assert_eq!(product_version([2026, 12, 26, 1]), "26.1226.1");
        assert_eq!(product_version([26, 1226, 1, 0]), "26.1226.1");
        assert_eq!(product_version([2026, 1, 2, 3]), "26.102.3");
    }
}
