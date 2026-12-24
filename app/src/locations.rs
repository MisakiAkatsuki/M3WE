//! Reveal the saved image without blocking the application thread.
use anyhow::{Result, ensure};
use futures_channel::oneshot;
use std::path::PathBuf;
#[cfg(windows)]
use windows::{core::HSTRING, Win32::{System::Com::*, UI::Shell::{SHOpenFolderAndSelectItems, SHParseDisplayName}}};

/// Give Explorer one absolute item. The multi-item form expects IDs
/// relative to the parent and can open the folder with nothing selected.
pub(crate) fn reveal_png(path: PathBuf) -> oneshot::Receiver<Result<()>> {
    let (tx, rx) = oneshot::channel();
    std::thread::spawn(move || {
        let select = || -> Result<()> {
            ensure!(path.is_absolute(), "PNG の保存先を確認できません");
            // Use a dedicated apartment, just like the file picker. The shell
            // can wait for a network folder, so keep it off the UI thread.
            #[cfg(target_os = "macos")]
            ensure!(std::process::Command::new("/usr/bin/open").arg("-R").arg(&path).status()?.success(),
                    "Finder で画像を表示できません");
            #[cfg(windows)]
            unsafe {
                CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
                let _apartment = Apartment;
                let mut item = std::ptr::null_mut();
                SHParseDisplayName(&HSTRING::from(path.as_path()), None, &mut item, 0, None)?;
                let opened = SHOpenFolderAndSelectItems(item, None, 0);
                CoTaskMemFree(Some(item.cast()));
                opened?;
            }
            Ok(())
        };
        let _ = tx.send(select());
    });
    rx
}

#[cfg(windows)]
struct Apartment;
#[cfg(windows)]
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}

pub(crate) fn profile() -> Result<PathBuf> {
    use anyhow::Context;
    #[cfg(windows)]
    let base = PathBuf::from(std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA がありません")?);
    #[cfg(target_os = "macos")]
    let base = std::env::home_dir().context("ホームフォルダーがありません")?
        .join("Library/Application Support");
    ensure!(base.is_absolute(), "設定先が不正です");
    Ok(base.join("studio.m3we.editor"))
}

use crate::edit::Document;
pub(crate) fn pmm_name(d: &Document) -> String {
    let rebuild = crate::pmm_out::structure_changed(d);
    let stem = d.pmm_view.origin.as_ref().map(|r| &r.file_name).filter(|_| rebuild)
        .or(d.path.as_ref())
        .or(d.imported_project.as_ref())
        .and_then(|p| crate::asset_path::file_name(p).map(std::path::Path::new).unwrap_or(p).file_stem())
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("scene");
    let suffix = if rebuild {
        if d.english_ui { "_rebuilt" } else { "_構成変更" }
    } else if d.pmm_view.origin.is_some() { "_new" } else { "" };
    format!("{stem}{suffix}.pmm")
}
