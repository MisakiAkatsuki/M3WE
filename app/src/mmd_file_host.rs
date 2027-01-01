//! Private stdin/stdout helper deployed next to the MMD importer. This binary
//! has no desktop, WebView, project editor, command interpreter or IPC server.
#![windows_subsystem = "windows"]
#![recursion_limit = "512"]
#![allow(dead_code, unused_imports)]

mod app;
mod assembly;
mod asset_path;
mod camera_follow;
mod camera_rig;
mod clips;
mod compositing;
mod corrections;
mod edit;
mod export;
mod express;
mod focus;
mod gaze;
#[cfg_attr(target_os = "macos", path = "macos/clipboard.rs")]
mod frame_clipboard;
mod frame_png;
#[cfg(feature="mme-runtime")]
mod mme_portable;
#[cfg(feature="mme-runtime")]
use frame_png::save_png;
mod graph;
mod language;
mod lip;
mod locations;
mod mcp;
mod model;
mod motion;
mod motion_path;
mod parenting;
mod physics;
mod playback_report;
mod pmm_out;
mod pose_clipboard;
mod pose_edit;
mod preset_catalog;
mod preset_revision;
mod presets;
mod project;
mod relink;
mod render;
mod rig;
mod scene;
mod sheet;
mod sound;
mod studio;
mod target_camera;
mod title;
mod track;
mod transfer;
mod ui;
mod vac;
mod viewport;
mod vsq;

// Renderer startup marks are optional, silent and independent of Tauri.
mod desktop {
    pub(crate) mod startup;
    pub(crate) fn register_mcp_tools(_: &mut crate::mcp::Register<'_>) {}
}

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args_os().skip(1);
    anyhow::ensure!(
        args.next().as_deref() == Some(std::ffi::OsStr::new("--ae-worker"))
            && args.next().is_none(),
        "After Effects の MMD Importer & Exporter から使用してください"
    );
    export::ae_link::serve_mmd()
}
