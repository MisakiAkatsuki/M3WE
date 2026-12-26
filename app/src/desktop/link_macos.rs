use super::{Component, Installation, State, same_file};
use std::{
    ffi::CString,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

fn executable(path: &Path) -> Component {
    let mut c = Component::new(path);
    if c.available() {
        // Match the X_OK check made by the Link bundles, without launching it.
        let can_run = CString::new(path.as_os_str().as_bytes())
            .is_ok_and(|name| unsafe { libc::access(name.as_ptr(), libc::X_OK) == 0 });
        if !can_run {
            c.state = State::Invalid;
        }
    }
    c
}

fn bundle(root: &Path, expected: Option<(&str, &str)>) -> Component {
    let mut c = Component::new(root);
    if !root.is_dir() {
        return c;
    }
    let info = root.join("Contents/Info.plist");
    let Ok(meta) = info.metadata() else { return c };
    if !meta.is_file() || meta.len() > 4 * 1024 * 1024 {
        return c;
    }
    let Ok(plist::Value::Dictionary(data)) = plist::Value::from_file(&info) else {
        return c;
    };
    let value = |name: &str| data.get(name).and_then(plist::Value::as_string);
    let Some(binary) = value("CFBundleExecutable") else {
        return c;
    };
    if Path::new(binary).file_name() != Some(binary.as_ref()) {
        return c;
    }
    if let Some((id, name)) = expected {
        if value("CFBundleIdentifier") != Some(id) || binary != name {
            return c;
        }
    }
    let path = root.join("Contents/MacOS").join(binary);
    c.state = executable(&path).state;
    if c.state == State::Missing {
        c.state = State::Invalid
    }
    if binary == "M3WE" {
        c.path = path
    }
    c.version = value("CFBundleShortVersionString")
        .or_else(|| value("CFBundleVersion"))
        .map(str::to_owned);
    c
}

fn roots() -> impl Iterator<Item = PathBuf> {
    std::env::home_dir().into_iter().chain([PathBuf::from("/")])
}

pub(super) fn editors() -> Vec<Component> {
    let mut found: Vec<Component> = Vec::new();
    for base in roots() {
        let path = base.join("Applications/M3WE.app");
        let path = std::fs::canonicalize(&path).unwrap_or(path);
        let item = bundle(&path, Some(("studio.m3we.editor", "M3WE")));
        if item.state != State::Missing && !found.iter().any(|other| same_file(&other.path, &item.path)) {
            found.push(item)
        }
    }
    found
}

pub(super) fn hosts() -> Vec<(Component, PathBuf)> {
    (2025..=2030)
        .rev()
        .filter_map(|year| {
            let name = format!("Adobe After Effects {year}");
            let base = Path::new("/Applications").join(&name);
            let mut program = bundle(&base.join(format!("{name}.app")), None);
            if program.state == State::Missing {
                return None;
            }
            program.version.get_or_insert_with(|| year.to_string());
            Some((program, base.join("Plug-ins")))
        })
        .collect()
}

pub(super) fn shared_dirs() -> Vec<PathBuf> {
    roots()
        .map(|base| base.join("Library/Application Support/Adobe/Common/Plug-ins/7.0/MediaCore"))
        .collect()
}

pub(super) fn find_link(
    dir: &Path,
    mmd: bool,
    product: &str,
    module: &str,
    editor: Option<&Component>,
) -> Option<Installation> {
    let id = format!("studio.m3we.ae.{}", product.to_ascii_lowercase());
    let effect_name = format!("{product} Link");
    let importer = bundle(
        &dir.join(format!("{module}.plugin")),
        Some((&format!("{id}.import"), module)),
    );
    let effect = bundle(
        &dir.join(format!("{effect_name}.plugin")),
        Some((&format!("{id}.effect"), &effect_name)),
    );
    if importer.state == State::Missing && effect.state == State::Missing {
        return None;
    }
    let engines = if mmd {
        [&importer, &effect]
            .into_iter()
            .filter(|part| part.state != State::Missing)
            .map(|part| executable(&part.path.join("Contents/Helpers/MMDFileHost")))
            .collect()
    } else {
        editor.cloned().into_iter().collect()
    };
    Some(Installation {
        mmd,
        importer,
        effect,
        engines,
    })
}
