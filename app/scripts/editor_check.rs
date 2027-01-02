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
    #[cfg(feature="mme-runtime")]
    if let Ok(mode)=env::var("M3WE_CHECK_FX") {
        if mode=="list" || mode=="list-shots" {
            if mode=="list-shots" {
                // Capture only our own editor, never the desktop or another window.
                let gallery=PathBuf::from(env::var("M3WE_CHECK_DIR").unwrap());
                let fixture=gallery.join("assignments.json");
                let controller=gallery.join("controllers.json");
                if controller.is_file() {
                    let names: [String;2]=serde_json::from_slice(&fs::read(controller).unwrap()).unwrap();
                    let encoded=serde_json::to_string(&names).unwrap();
                    view.eval(format!("window.__fxController={encoded}")).expect("Could not set controller fixture");
                }
                if fixture.is_file() {
                    let data: Vec<crate::export::FxAssignment>=serde_json::from_slice(&fs::read(fixture).unwrap()).unwrap();
                    let encoded=serde_json::to_string(&data).unwrap();
                    view.eval(format!("window.__fxAssignments={encoded}")).expect("Could not set assignment fixture");
                }
                let owner=view.app_handle().clone();
                view.listen_any("editor-list-shot",move |e|{
                    let Ok(n)=e.payload().parse::<u32>() else{return};
                    let Some(main)=owner.get_webview_window("main") else{return};
                    let path=gallery.join(format!("list-{n}.png"));
                    std::thread::spawn(move || {
                        let result=crate::expression_capture::save_editor(&main,&path);
                        if let Err(err)=&result {eprintln!("capture {n}: {err:#}")}
                        let _=main.eval(format!("window.__fxShot={{id:{n},ok:{}}}",result.is_ok()));
                    });
                });
                view.eval("window.__fxCapture=true").expect("Could not enable editor snapshots");
            }
            view.eval(include_str!("fx_list_check.js")).expect("Could not start effect list checks");
            return;
        }
    }
    #[cfg(feature="mme-runtime")]
    if env::var_os("M3WE_CHECK_FX").is_some() {
        view.eval(include_str!("fx_check.js")).expect("Could not start FX checks");
        return;
    }
    if let Some(model)=env::var_os("M3WE_CHECK_MODEL"){
        let tx=view.app_handle().state::<super::Bridge>().tx.clone();
        view.once_any("model-check-drop",move |_|{
            let _=tx.send(super::Mail::Files{paths:vec![PathBuf::from(model)],drop_window:Some("main")});
        });
        let mode=env::var("M3WE_CHECK_STEP").unwrap_or_default();
        if mode=="axes" {
            let dest=PathBuf::from(env::var("M3WE_CHECK_DIR").unwrap());
            let owner=view.app_handle().clone();
            view.listen_any("work-axis-shot",move |event|{
                let Ok(id)=event.payload().parse::<u32>() else{return};
                let Some(main)=owner.get_webview_window("main") else{return};
                let path=dest.join(format!("axes-{id}.png"));
                std::thread::spawn(move || {
                    let result=crate::expression_capture::save_editor(&main,&path);
                    if let Err(error)=&result {eprintln!("capture {id}: {error:#}")}
                    let _=main.eval(format!("window.__axisShot={{id:{id},ok:{}}}",result.is_ok()));
                });
            });
        }
        let source=include_str!("model_load_check.js");
        let arg=serde_json::to_string(&mode).unwrap();
        view.eval(format!("({source})({arg})")).expect("Could not start model checks");
        return;
    }
    view.eval(include_str!("editor_check.js")).expect("Could not start editor checks");
}

// Signal presentation before the extra readback for the image comparison.
pub(super) fn model_presented(editor:&mut super::Editor) {
    use std::sync::atomic::{AtomicBool,Ordering};
    static DONE:AtomicBool=AtomicBool::new(false);
    let d=editor.d();
    if d.scene.actors.len()!=1 || d.fit_work_pending || DONE.load(Ordering::Relaxed)
        || env::var_os("M3WE_CHECK_MODEL").is_none(){return}
    let Ok(read)=editor.read_preview(None) else{return};
    DONE.store(true,Ordering::Relaxed);
    let _=editor.window.eval("window.__modelPresented=performance.now()");
    let result=read().map(|img|{
        let hash=crate::model::pmd_digest(img.as_raw());
        serde_json::json!({"width":img.width(),"height":img.height(),
            "sha256":hash.map(|h|h.iter().map(|b|format!("{b:02x}")).collect::<String>())})
    }).unwrap_or_else(|e|serde_json::json!({"error":e.to_string()}));
    let _=editor.window.eval(format!("window.__modelPixels={result}"));
}
