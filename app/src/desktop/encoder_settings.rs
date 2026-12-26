#[tauri::command]
pub(super) async fn video_encoder(
    window: tauri::WebviewWindow,
    action: String,
    english: bool,
) -> Result<serde_json::Value, String> {
    #[cfg(windows)]
    {
        use crate::export::media_prores;
        tauri::async_runtime::spawn_blocking(move || {
            let choose_error = if english {
                "Choose a local FFmpeg executable (ffmpeg.exe)."
            } else {
                "ローカルの ffmpeg.exe を選択してください。"
            };
            let save_error = if english {
                "Unable to save FFmpeg settings."
            } else {
                "FFmpegの設定を保存できませんでした。"
            };
            match action.as_str() {
                "choose" => {
                    let path = rfd::FileDialog::new()
                        .set_parent(&window)
                        .set_title(if english {
                            "Select FFmpeg"
                        } else {
                            "FFmpegを選択"
                        })
                        .add_filter("FFmpeg", &["exe"])
                        .pick_file();
                    if let Some(path) = path {
                        media_prores::choose(Some(&path)).map_err(|e| {
                            if e.downcast_ref::<std::io::Error>().is_some() {
                                save_error
                            } else {
                                choose_error
                            }
                            .to_owned()
                        })?;
                    }
                }
                "auto" => media_prores::choose(None).map_err(|_| save_error.to_owned())?,
                "check" | "refresh" => {}
                _ => return Err(choose_error.to_owned()),
            }
            Ok(serde_json::json!(media_prores::inspect(action != "check")))
        })
        .await
        .map_err(|e| e.to_string())?
    }
    #[cfg(not(windows))]
    {
        let _ = (window, action, english);
        Err("ProRes uses the system encoder.".into())
    }
}
