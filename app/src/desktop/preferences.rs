//! Only expose the controls that belong to Preferences. Window placement,
//! recent folders and other runtime state remain owned by the editor.
use super::*;
use crate::language::UiLanguage;
use crate::project::thumbnail::{Cover, Options};

pub(super) fn default_interval() -> u32 {
    30
}

fn valid_interval(seconds: u32) -> bool {
    matches!(seconds, 30 | 60 | 180 | 300 | 600 | 900)
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
enum CoverAction {
    #[default]
    Keep,
    Pin,
    Clear,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Changes {
    thumbnail: Options,
    #[serde(default)]
    cover_action: CoverAction,
    project_folders: bool,
    recovery_seconds: u32,
    language: UiLanguage,
    reopen_last: bool,
    startup_maximized: Option<bool>,
    theme: usize,
    large_text: bool,
    scroll_mode: stage::ScrollMode,
    trackpad: stage::Trackpad,
    mmd_keys: bool,
    default_preview_hz: u32,
    overscan: bool,
}

impl stage::Prefs {
    pub(super) fn normalize_defaults(&mut self) {
        if !valid_interval(self.recovery_seconds) {
            self.recovery_seconds = default_interval();
        }
        if !crate::edit::valid_preview_rate(self.default_preview_hz) {
            self.default_preview_hz = crate::edit::MONITOR_SYNC;
        }
        if !self.reopen_last {
            self.last_project = None;
        }
    }

    pub(super) fn recovery_interval(&self) -> Duration {
        Duration::from_secs(self.recovery_seconds.max(default_interval()).into())
    }

    pub(super) fn startup_paths(&self, paths: Vec<PathBuf>) -> Vec<PathBuf> {
        if paths.is_empty()
            && self.reopen_last
            && let Some(p) = self.last_project.as_deref()
            && p.is_absolute()
            && crate::project::extension(p) == "m3we"
            && let Ok(file) = crate::project::local(p, false)
        {
            return vec![file];
        }
        paths
    }

    fn changed(&self, settings: &Changes) -> Result<Self> {
        ensure!(
            valid_interval(settings.recovery_seconds)
                && crate::edit::valid_preview_rate(settings.default_preview_hz)
                && settings.theme <= 2,
            if self.english() {
                "Invalid preference."
            } else {
                "環境設定の値が不正です。"
            }
        );
        let mut next = self.clone();
        next.thumbnail = settings.thumbnail;
        next.project_folders = settings.project_folders;
        next.recovery_seconds = settings.recovery_seconds;
        next.language = settings.language;
        next.reopen_last = settings.reopen_last;
        if !next.reopen_last {
            next.last_project = None;
        }
        next.startup_maximized = settings.startup_maximized;
        next.theme = settings.theme;
        next.large_text = settings.large_text;
        next.scroll_mode = settings.scroll_mode;
        next.trackpad = settings.trackpad.bounded();
        next.mmd_keys = settings.mmd_keys;
        next.default_preview_hz = settings.default_preview_hz;
        next.overscan = settings.overscan;
        Ok(next)
    }
}

impl Document {
    pub(super) fn current_cover(&self) -> Cover {
        Cover {
            scene: self.book.as_ref().map_or(1, |b| b.meta.active),
            frame: self.frame,
        }
    }
    pub(super) fn set_cover_frame(&mut self, cover: Option<Cover>) {
        if self.cover != cover {
            self.cover = cover;
            self.mark_project_change();
        }
    }
}

impl Editor {
    pub(super) fn apply_preferences(&mut self, settings: Changes) -> Result<()> {
        let next = self.prefs.changed(&settings)?;
        next.save()?;
        self.recovery
            .reschedule(self.prefs.recovery_interval(), next.recovery_interval());
        self.prefs = next;
        let english = self.prefs.english();
        for tab in &mut self.tabs {
            tab.english_ui = english;
            tab.mmd_keys = self.prefs.mmd_keys;
        }
        match settings.cover_action {
            CoverAction::Keep => (),
            CoverAction::Pin => {
                let pin = self.d().current_cover();
                self.dm().set_cover_frame(Some(pin));
            }
            CoverAction::Clear => self.dm().set_cover_frame(None),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::thumbnail::Mode;
    use stage::Prefs;

    #[test]
    fn old_profiles_and_preference_roundtrip() -> Result<()> {
        let mut p: Prefs = serde_json::from_value(json!({"language":"japanese","theme":2,
            "grid":false,"bounds":[11,19,1050,720],"trackpad":{"panSpeed":175}}))?;
        p.normalize_defaults();
        assert_eq!(p.thumbnail, Options::default());
        assert_eq!(p.recovery_interval(), Duration::from_secs(30));
        assert_eq!(p.default_preview_hz, crate::edit::MONITOR_SYNC);
        assert!(p.startup_maximized.is_none() && !p.reopen_last);
        let mut v = serde_json::to_value(&p)?;
        v["thumbnail"] = json!({"enabled":false,"mode":"scenes"});
        v["recoverySeconds"] = json!(180);
        v["defaultPreviewHz"] = json!(60);
        v["largeText"] = json!(true);
        v["grid"] = json!(true);
        v["bounds"] = Value::Null;
        let saved = p.changed(&serde_json::from_value(v.clone())?)?;
        let loaded: Prefs = serde_json::from_slice(&serde_json::to_vec(&saved)?)?;
        assert_eq!(
            loaded.thumbnail,
            Options {
                enabled: false,
                mode: Mode::Scenes
            }
        );
        assert_eq!(loaded.recovery_interval(), Duration::from_secs(180));
        assert_eq!(loaded.default_preview_hz, 60);
        assert_eq!(loaded.grid, Some(false));
        assert_eq!(loaded.bounds, p.bounds);
        assert_eq!(loaded.trackpad, p.trackpad);
        assert!(loaded.large_text && !p.large_text);
        v["recoverySeconds"] = json!(1);
        assert!(p.changed(&serde_json::from_value(v)?).is_err());
        Ok(())
    }

    #[test]
    fn only_reopen_a_local_project_on_an_empty_launch() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("last.m3we");
        let other = dir.path().join("other.m3we");
        let mut prefs = Prefs {
            reopen_last: true,
            last_project: Some(file.clone()),
            ..Default::default()
        };
        assert!(prefs.startup_paths(vec![]).is_empty());
        Document::new_blank().save_snapshot()?.write(&file, false)?;
        assert_eq!(
            prefs.startup_paths(vec![]),
            vec![crate::project::local(&file, false)?]
        );
        assert_eq!(prefs.startup_paths(vec![other.clone()]), vec![other]);
        prefs.reopen_last = false;
        prefs.normalize_defaults();
        assert!(prefs.startup_paths(vec![]).is_empty() && prefs.last_project.is_none());
        Ok(())
    }

    #[test]
    fn trimming_or_removing_a_scene_never_points_outside_the_project() -> Result<()> {
        let mut doc = Document::new_blank();
        doc.scene.end = 9;
        doc.ensure_book();
        for scene in [0, 1] {
            doc.set_cover_frame(Some(Cover { scene, frame: 25 }));
            assert_eq!(doc.project_cover(), Some(Cover { scene, frame: 9 }));
            doc.scene.end = 30;
            assert_eq!(doc.project_cover(), Some(Cover { scene, frame: 25 }));
            doc.scene.end = 9;
        }
        doc.set_cover_frame(Some(Cover {
            scene: 123,
            frame: 0,
        }));
        assert_eq!(doc.project_cover(), None);
        Ok(())
    }

    #[test]
    fn pinned_frame_is_project_wide_but_not_shared_with_another_project() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("cover.m3we");
        let mut doc = Document::new_blank();
        doc.seek(12);
        let pin = doc.current_cover();
        doc.set_cover_frame(Some(pin));
        assert!(doc.dirty());
        let second = doc.include_scene(Box::new(Document::new_blank()), None)?;
        doc.switch_slot(second)?;
        doc.seek(35);
        assert_eq!(doc.cover, Some(pin));
        doc.save(file.clone())?;
        let mut restored = Document::open(&file)?;
        assert_eq!(
            restored.cover,
            Some(Cover {
                scene: 1,
                frame: 12
            })
        );
        assert_eq!(
            restored.current_cover(),
            Cover {
                scene: second,
                frame: 35
            }
        );
        restored.set_cover_frame(Some(pin));
        assert!(!restored.dirty());
        assert!(restored.duplicate_scene()?.cover.is_none());
        restored.set_cover_frame(None);
        assert!(restored.dirty());
        restored.save(file.clone())?;
        assert_eq!(Document::open(&file)?.cover, None);
        Ok(())
    }
}
