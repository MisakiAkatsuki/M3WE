//! Only compiled by scripts/test-editor.mjs. No command or script injection
//! entry point is exposed by the editor shipped to users.
use anyhow::{Result,ensure};
use std::{env,fs,path::PathBuf};
use tauri::{Listener,Manager,Webview,webview::{PageLoadEvent,PageLoadPayload}};

#[cfg(not(debug_assertions))]
compile_error!("The editor checks require a development build");

pub(super) fn check_profile(paths:&[PathBuf])->Result<()> {
    let dir=env::temp_dir().canonicalize()?;
    let root=PathBuf::from(env::var("M3WE_CHECK_DIR")?).canonicalize()?;
    ensure!(root.parent()==Some(&dir) && root.file_name().unwrap().to_string_lossy().starts_with("m3we-check-"));
    ensure!(paths.len()==1 && paths[0].canonicalize()?==root.join("check.m3we"));
    ensure!(crate::locations::profile()?.canonicalize()?.starts_with(&root));
    Ok(())
}

pub(super) fn loaded(view:&Webview, page:&PageLoadPayload<'_>) {
    if view.label()!="main" || page.event()!=PageLoadEvent::Finished {return}
    let app=view.app_handle().clone();
    let root=PathBuf::from(env::var("M3WE_CHECK_DIR").unwrap());
    let report=root.join("result.json");
    let tx=app.state::<super::Bridge>().tx.clone();
    view.once_any("editor-check-motion",move |_|{
        // Accept no paths from the webview. Exercise the real file queue,
        // including two identical entries with the same name and duration.
        let paths=["preview.pmx","move.vmd","move.vmd","camera.vmd"].map(|f|root.join(f)).to_vec();
        let _=tx.send(super::Mail::Files{paths,drop_window:None});
    });
    view.once_any("editor-check-finished",move |e|{
        let saved=fs::write(report,e.payload()).is_ok();
        app.exit(if saved {0} else {1});
    });
    view.eval(include_str!("editor_check.js")).expect("Could not start editor checks");
}
