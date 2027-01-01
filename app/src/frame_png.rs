use anyhow::{Context as _, Result, bail};
use std::path::{Path, PathBuf};

fn project_stem(folder: &Path, title: &str) -> String {
    // Treat the tab title as a single filename, never a relative path.
    let cleaned = title.trim().replace(
        |c: char| c.is_control() || r#"<>:"/\|?*"#.contains(c),
        "_",
    );
    let stem = Path::new(&cleaned)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .trim_matches([' ', '.']);
    let stem = if stem.is_empty() { "M3WE" } else { stem };
    // A device name is reserved even when followed by another extension.
    let first = stem
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    let reserved = matches!(
        first.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || first
        .strip_prefix("COM")
        .or_else(|| first.strip_prefix("LPT"))
        .is_some_and(|n| matches!(n.as_bytes(), [b'1'..=b'9']) || matches!(n, "¹" | "²" | "³"));

    // Leave space for both u32 fields. Shorten for conventional Windows
    // paths where possible, and still allow long-path capable folders.
    const SUFFIX: usize = "_4294967295_4294967295.png".len();
    let folder_len = folder.as_os_str().to_string_lossy().encode_utf16().count();
    let limit = 259usize
        .saturating_sub(folder_len + 1 + SUFFIX)
        .clamp(8, 255 - SUFFIX);
    let mut name = String::new();
    if reserved {
        name.push('_');
    }
    let mut units = name.len();
    for c in stem.chars() {
        units += c.len_utf16();
        if units > limit || name.len() + c.len_utf8() > 255 - SUFFIX {
            break;
        }
        name.push(c);
    }
    name
}

pub(crate) enum Destination {
    Named(PathBuf),
    Quick(PathBuf),
}

impl Destination {
    #[cfg(test)]
    pub(crate) fn folder(&self) -> Option<&Path> {
        match self {
            Self::Named(path) => path.parent(),
            Self::Quick(dir) => Some(dir),
        }
    }

    pub(crate) fn write(&self, title: &str, frame: u32, png: &[u8]) -> Result<PathBuf> {
        let first = match self {
            Self::Named(path) => path.clone(),
            Self::Quick(dir) => frame_path(dir, title, frame),
        };
        save(&first, png)
    }
}

fn frame_path(folder: &Path, title: &str, frame: u32) -> PathBuf {
    folder.join(format!("{}_{frame:06}.png", project_stem(folder, title)))
}

fn candidates(first: &Path) -> impl Iterator<Item = PathBuf> + '_ {
    let stem = first.file_stem().unwrap_or_default();
    let ext = first.extension().unwrap_or_default();
    std::iter::once(first.to_owned()).chain((2..=u32::MAX).map(move |index| {
        let mut name = stem.to_owned();
        name.push(format!("_{index}."));
        name.push(ext);
        first.with_file_name(name)
    }))
}

pub(crate) fn suggested_name(folder: Option<&Path>, title: &str, frame: u32) -> String {
    let first = frame_path(folder.unwrap_or(Path::new("")), title, frame);
    candidates(&first)
        .find(|path| folder.is_none() || !path.exists())
        .and_then(|path| path.file_name().map(|s| s.to_string_lossy().into_owned()))
        .unwrap_or_else(|| format!("M3WE_{frame:06}.png"))
}

fn save(first: &Path, png: &[u8]) -> Result<PathBuf> {
    for path in candidates(first) {
        // Skip occupied names cheaply. The final move is also create-only, so
        // two concurrent saves cannot replace each other after this check.
        if path.symlink_metadata().is_ok() { continue; }
        match crate::project::write_new_bytes(&path, png) {
            Ok(()) => return Ok(path),
            Err(_) if path.symlink_metadata().is_ok() => continue,
            Err(e) => return Err(e).with_context(|| format!("PNG を保存できません　{}", path.display())),
        }
    }
    bail!("PNG の空き番号がありません")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn frame_png_keeps_project_stem_and_never_overwrites_a_capture() -> Result<()> {
        let folder = std::env::temp_dir().join(format!("M3WE-frame-png-{}", crate::clips::id()));
        assert!(Destination::Quick(folder.clone()).write("test", 36, b"missing").is_err());
        assert!(!folder.exists());
        fs::create_dir(&folder)?;
        let title = "CON.作品:テスト.v2.m3we";
        let custom = Destination::Named(folder.join("口元の確認.png"));
        let file = custom.write(title, 36, b"custom")?;
        let other = custom.write(title, 36, b"other")?;
        assert_eq!(other, folder.join("口元の確認_2.png"));
        assert_eq!(fs::read(&other)?, b"other");
        assert_eq!(fs::read(&file)?, b"custom");
        let quick = Destination::Quick(custom.folder().unwrap().to_owned());
        let first = quick.write(title, 36, b"first")?;
        let proposed = suggested_name(custom.folder(), title, 36);
        let next = quick.write(title, 36, b"next")?;
        assert_eq!(next, folder.join(proposed));
        assert_eq!(first, folder.join("_CON.作品_テスト.v2_000036.png"));
        assert_eq!(next, folder.join("_CON.作品_テスト.v2_000036_2.png"));
        assert_eq!(fs::read(&first)?, b"first");
        assert_eq!(fs::read(&next)?, b"next");
        fs::remove_file(first)?;
        fs::remove_file(next)?;
        fs::remove_file(other)?;
        fs::remove_file(file)?;
        fs::remove_dir(folder)?;
        Ok(())
    }
}

pub(crate) fn save_png(p: &Path, mut bgra: Vec<u8>, w: u32, h: u32) -> Result<()> {
    use std::{fs::File, io::{BufWriter, Write}};
    use image::ImageEncoder;
    anyhow::ensure!(
        p.extension().is_some_and(|e| e.eq_ignore_ascii_case("png")),
        "PNGの新しい保存先を指定してください"
    );
    for pixel in bgra.chunks_exact_mut(4) {
        pixel.swap(0, 2)
    }
    let mut file = BufWriter::new(File::create_new(p)?);
    image::codecs::png::PngEncoder::new(&mut file).write_image(
        &bgra,
        w,
        h,
        image::ExtendedColorType::Rgba8,
    )?;
    file.flush()?;
    Ok(())
}
