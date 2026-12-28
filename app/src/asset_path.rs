//! Parse stored references without asking the host OS to resolve a foreign path.
//! Only a validated, rebased local candidate is passed to project::local.
use std::path::{Path, PathBuf};

pub(crate) fn drive(s: &str) -> bool {
    matches!(s.as_bytes(), [a, b':', b'\\' | b'/', ..] if a.is_ascii_alphabetic())
}

// A Mac archive can contain a literal space at the end of a directory name.
// Keep it in the path. Removing it could open a different model.
pub(crate) fn valid_ending(name: &str, local_directory: bool) -> bool {
    let stem = if cfg!(target_os = "macos") && local_directory {
        name.trim_end_matches(' ')
    } else {
        name
    };
    !stem.is_empty() && !stem.ends_with([' ', '.'])
}

struct Stored<'a> {
    disk: Option<u8>,
    parts: Vec<&'a str>,
}

impl<'a> Stored<'a> {
    fn parse(path: &'a Path, directory: bool) -> Option<Self> {
        let s = path.to_str()?;
        let (disk, rest) = if let Some(rest) = s.strip_prefix('/') {
            if rest.contains('\\') {
                return None;
            }
            (None, rest)
        } else {
            let s = s.strip_prefix(r"\\?\").unwrap_or(s);
            if !drive(s) {
                return None;
            }
            (Some(s.as_bytes()[0].to_ascii_uppercase()), &s[3..])
        };
        let parts = if rest.is_empty() {
            Vec::new()
        } else {
            rest.split(['/', '\\']).collect::<Vec<_>>()
        };
        if parts.iter().enumerate().any(|(i, p)| {
            !valid_ending(p, disk.is_none() && (directory || i + 1 < parts.len()))
                || p.contains([':', '\0', '*', '?', '"', '<', '>', '|'])
        }) {
            return None;
        }
        Some(Self { disk, parts })
    }
}

pub(crate) fn suffix_parts(path:&Path)->Option<Vec<&str>> {
    if path.as_os_str().len()>4096{return None}
    let parts=Stored::parse(path, false)?.parts;
    if parts.is_empty() || parts.len()>64 || parts.iter().any(|part|part.chars().any(char::is_control)) {
        return None
    }
    Some(parts)
}

pub(crate) fn file_name(path: &Path) -> Option<&str> {
    Stored::parse(path, false)?.parts.last().copied()
}

pub(crate) fn moved(previous: &Path, current: &Path, source: &Path) -> Option<PathBuf> {
    let from = Stored::parse(previous, true)?;
    let to = Stored::parse(current, true)?;
    let asset = Stored::parse(source, false)?;
    if from.disk != asset.disk || asset.parts.is_empty() {
        return None;
    }
    let common = from
        .parts
        .iter()
        .zip(&asset.parts)
        .take_while(|(a, b)| {
            if from.disk.is_some() {
                a.eq_ignore_ascii_case(b)
            } else {
                a == b
            }
        })
        .count();
    let keep = to.parts.len().checked_sub(from.parts.len() - common)?;
    let suffix = &asset.parts[common..];
    let result = if let Some(disk) = to.disk {
        if suffix.iter().any(|p| p.ends_with(' ')) {
            return None;
        }
        let rest = to.parts[..keep]
            .iter()
            .chain(suffix)
            .copied()
            .collect::<Vec<_>>()
            .join("\\");
        let prefix = if current.to_str()?.starts_with(r"\\?\") {
            r"\\?\"
        } else {
            ""
        };
        PathBuf::from(format!("{prefix}{}:\\{rest}", disk as char))
    } else {
        PathBuf::from(format!(
            "/{}",
            to.parts[..keep]
                .iter()
                .chain(suffix)
                .copied()
                .collect::<Vec<_>>()
                .join("/")
        ))
    };
    (result != source).then_some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literal_directory_space_keeps_the_exact_mac_path_only() {
        let from = Path::new("/a/work ");
        let to = Path::new("/b/work ");
        let source = Path::new("/a/work /model /a.pmx");
        let expected = cfg!(target_os = "macos").then(|| PathBuf::from("/b/work /model /a.pmx"));
        assert_eq!(moved(from, to, source), expected);
        assert_eq!(moved(from, Path::new(r"C:\shot"), source), None);
        for s in [r"C:\model \a.pmx", "/a/.. /a.pmx", "/a/ /a.pmx", "/a/a.pmx "] {
            assert_eq!(file_name(Path::new(s)), None);
        }
    }

    #[test]
    fn rebase_in_both_directions_without_touching_the_old_disk() {
        let mac = Path::new("/Volumes/制作/shot");
        let win = Path::new(r"D:\作品\scene");
        assert_eq!(
            moved(win, mac, Path::new(r"d:/作品/素材/人物.pmx")),
            Some("/Volumes/制作/素材/人物.pmx".into())
        );
        assert_eq!(
            moved(mac, win, Path::new("/Volumes/制作/素材/人物.pmx")),
            Some(r"D:\作品\素材\人物.pmx".into())
        );
        assert_eq!(
            moved(win, mac, Path::new(r"\\?\D:\作品\scene\声.wav")),
            Some("/Volumes/制作/shot/声.wav".into())
        );
        for s in [
            r"\\share\model.pmd",
            r"\\?\UNC\a\m.x",
            r"D:foo.x",
            r"D:\x\..\m.pmd",
            "//host/share/file",
            "/a/b/../c",
            "/a/b:stream",
            "/a//b.x",
            "/a/b\\c",
        ] {
            assert_eq!(file_name(Path::new(s)), None, "{s}");
        }
    }
}
