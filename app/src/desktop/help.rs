//! Hand the editor's help links to the default browser, outside the project window.
use futures_channel::oneshot;

const SITE: &str = "https://sunrisemoon.net/program/m3we/";
const REPOSITORY: &str = "https://github.com/MisakiAkatsuki/M3WE";

// The webview passes a topic identifier. Never accept a URL, a file or a command.
fn destination(topic: &str, english: bool) -> Option<String> {
    let page = if english { "en.html" } else { "index.html" };
    match topic {
        "site" => Some(if english {
            format!("{SITE}en.html")
        } else {
            SITE.into()
        }),
        "github" => Some(REPOSITORY.into()),
        "guide" => Some(format!("{SITE}guide/{page}")),
        "model" | "motion" | "vocaloid" | "save" | "history" | "textures" | "range"
        | "move-keys" | "pending" | "multiple" | "all-morphs" | "shortcuts" | "bones" | "pose"
        | "curves" | "dialogue" | "physics-keys" | "physics" | "cuts" | "reference"
        | "sequence" | "text" | "cameras" | "color" | "render" | "png" | "updates" => {
            Some(format!("{SITE}guide/{page}#{topic}"))
        }
        _ => None,
    }
}

#[cfg(windows)]
fn launch(url: &str) -> bool {
    use windows::{
        core::{w, HSTRING},
        Win32::{
            System::Com::*,
            UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
        },
    };
    let url = HSTRING::from(url);
    // A browser may use a COM shell extension. Keep its apartment on this thread.
    unsafe {
        if CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).is_err() {
            return false;
        }
        let result = ShellExecuteW(None, w!("open"), &url, None, None, SW_SHOWNORMAL);
        CoUninitialize();
        result.0 as isize > 32
    }
}

#[cfg(target_os = "macos")]
fn launch(url: &str) -> bool {
    std::process::Command::new("/usr/bin/open")
        .arg(url)
        .status()
        .is_ok_and(|s| s.success())
}

#[tauri::command]
pub(super) async fn open_help(topic: String, english: bool) -> Result<(), ()> {
    let url = destination(&topic, english).ok_or(())?;
    let (tx, rx) = oneshot::channel();
    std::thread::Builder::new()
        .spawn(move || {
            let _ = tx.send(launch(&url));
        })
        .map_err(|_| ())?;
    rx.await.map_err(|_| ())?.then_some(()).ok_or(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn localized_help_destinations() {
        for (english, file) in [(false, "index.html"), (true, "en.html")] {
            assert_eq!(
                destination("site", english).unwrap(),
                if english {
                    format!("{SITE}en.html")
                } else {
                    SITE.to_owned()
                }
            );
            assert_eq!(destination("github", english).as_deref(), Some(REPOSITORY));
            assert_eq!(
                destination("guide", english).unwrap(),
                format!("{SITE}guide/{file}")
            );
            for topic in ["curves", "sequence", "dialogue"] {
                assert_eq!(
                    destination(topic, english).unwrap(),
                    format!("{SITE}guide/{file}#{topic}")
                );
            }
        }
    }

    #[test]
    fn only_known_help_topics_can_be_opened() {
        for input in [
            "",
            "../index.html",
            "https://example.com",
            "file:///example",
            "model?x",
            "guide#model",
            "unlisted",
        ] {
            assert!(destination(input, false).is_none());
        }
    }
}
