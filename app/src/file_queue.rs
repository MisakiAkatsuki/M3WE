//! Keep mesh and playback storage out of motion and PMM exports.
use super::Cmd;
use crate::{edit::Document, motion::Actor, project, transfer};
use anyhow::Result;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

pub(crate) enum FileOutput {
    Vac(crate::vac::Snapshot),
    Credit(String),
    Vmd(crate::motion::Motion),
    LayeredVmd(Box<Actor>, u32),
    GazeVmd(Box<crate::gaze::vmd::Snapshot>),
    Vpd(crate::motion::PoseSnapshot),
    Pmm(Box<Document>),
    PmmCopy(Box<Document>, PathBuf),
}

impl Actor {
    /// Copy motion and channel metadata without geometry or morph deltas.
    pub(crate) fn channel_snapshot(&self) -> Self {
        Self {
            model: self.channel_model(),
            motion: self.motion.clone(),
            accessory: self.accessory.clone(),
        }
    }

    pub(crate) fn channel_model(&self) -> crate::model::Model {
        let model = &self.model;
        crate::model::Model {
            name: model.name.clone(),
            actor_guid: model.actor_guid.clone(),
            english_name: model.english_name.clone(),
            path: model.path.clone(),
            pmx: model.pmx,
            utf8_pmx: model.utf8_pmx,
            bones: model.bones.clone(),
            morphs: model
                .morphs
                .iter()
                .map(|m| crate::model::Morph {
                    name: m.name.clone(),
                    english_name: m.english_name.clone(),
                    panel: m.panel,
                    kind: m.kind,
                    ..Default::default()
                })
                .collect(),
            iks: model.iks.clone(),
            has_base: model.has_base,
            pmm_displays: model.pmm_displays,
            pmm_base: model.pmm_base.clone(),
            pmm_bone_names: model.pmm_bone_names.clone(),
            pmm_face_names: model.pmm_face_names.clone(),
            ..Default::default()
        }
    }
}

fn bake_pmm_layers(doc: &mut Document) -> Result<()> {
    for actor in &mut doc.scene.actors {
        if !actor.motion.overlays.is_empty() {
            let mut motion = actor.motion.clone();
            crate::corrections::bake(actor, &mut motion, doc.scene.end)?;
            actor.motion = motion;
        } else if !actor.motion.phrases.is_empty() {
            actor.motion.bake_phrases(doc.scene.end);
        }
    }
    Ok(())
}

/// Capture only what the PMM writers consume. Never clone
/// mesh buffers, morph deltas, the undo stack, or a running physics solver.
/// Validation against the source assets happens on the worker.
fn pmm_snapshot(doc: &Document) -> Result<Box<Document>> {
    crate::pmm_out::check_scene(doc)?;
    let mut out = Box::new(Document::new(crate::scene::blank(), None));
    out.english_ui = doc.english_ui;
    let scene = &doc.scene;
    out.scene.width = scene.width;
    out.scene.height = scene.height;
    out.scene.end = scene.end;
    out.scene.draw_order.clone_from(&scene.draw_order);
    out.scene
        .calculation_order
        .clone_from(&scene.calculation_order);
    out.scene.camera.clone_from(&scene.camera);
    out.scene.lights.clone_from(&scene.lights);
    out.scene.wind.clone_from(&scene.wind);
    out.scene.shadows.clone_from(&scene.shadows);
    out.scene.actors = scene.actors.iter().map(Actor::channel_snapshot).collect();
    out.actor = doc.actor;
    out.target = doc.target.clone();
    out.frame = doc.frame;
    out.start = doc.start;
    out.last = doc.last;
    out.orbit = doc.orbit;
    out.follow = doc.follow.clone();
    out.preview_hz = doc.preview_hz;
    out.looped = doc.looped;
    out.pmm_view = doc.pmm_view.clone();
    out.physics = doc.physics.clone();
    out.output = doc.output.clone();
    Ok(out)
}

impl FileOutput {
    pub(crate) fn model_vmd(doc: &Document, reviewed: Option<crate::motion::Motion>) -> Result<Self> {
        if crate::gaze::vmd::active(&doc.scene, doc.actor) {
            let job = crate::gaze::vmd::Snapshot::new(doc, reviewed)?;
            return Ok(Self::GazeVmd(Box::new(job)));
        }
        if let Some(actor) = doc.scene.actors.get(doc.actor)
            .filter(|a| a.accessory.is_empty() && (reviewed.is_some() || !a.motion.overlays.is_empty()
                || !a.motion.corrections.is_empty() || !a.motion.phrases.is_empty())) {
            let mut actor = actor.channel_snapshot();
            if let Some(motion) = reviewed {
                actor.motion = motion;
            }
            Ok(Self::LayeredVmd(Box::new(actor), doc.scene.end))
        } else {
            Ok(Self::Vmd(project::motion_snapshot(&doc.scene, Some(doc.actor))?))
        }
    }

    pub(crate) fn copy_of(doc:&Document,path:PathBuf)->Result<Self>{
        crate::pmm_out::check_copy(doc)?;
        Ok(Self::PmmCopy(pmm_snapshot(doc)?,path))
    }
    pub(crate) fn snapshot(doc: &Document, action: &Cmd) -> Result<Self> {
        Ok(match action {
            Cmd::Vac => Self::Vac(crate::vac::checked_snapshot(doc, doc.actor, doc.frame)?),
            Cmd::CreditText => Self::Credit(doc.public_credit_text()?),
            Cmd::Vpd => Self::Vpd(project::pose_snapshot(
                &doc.scene,
                doc.actor,
                doc.frame,
                doc.has_drafts().then_some(&doc.draft),
            )?),
            Cmd::Vmd => return Self::model_vmd(doc, None),
            Cmd::SaveSelection => Self::Vmd(transfer::selection_motion(doc)?),
            Cmd::CameraVmd => Self::Vmd(doc.camera_export_motion()?),
            Cmd::Pmm => Self::Pmm(pmm_snapshot(doc)?),
            _ => anyhow::bail!("書き出し形式を選択してください"),
        })
    }

    pub(crate) fn write(self, path: &Path) -> Result<()> {
        self.write_with_progress(path, &AtomicBool::new(false), |_, _| {})
    }

    pub(crate) fn frames(&self) -> u32 {
        match self {
            Self::GazeVmd(job) => job.frames(),
            _ => 1,
        }
    }

    pub(crate) fn write_with_progress(
        self, path: &Path, stop: &AtomicBool, publish: impl FnMut(u32, u32),
    ) -> Result<()> {
        let dest = project::local(path, true)?;
        match self {
            Self::Vac(data) => data.write(&dest),
            Self::Credit(text) => Document::write_credit_text(&dest, &text),
            Self::Vpd(data) => data.write(&dest),
            Self::Vmd(data) => crate::motion::save_vmd(&dest, &data),
            Self::GazeVmd(job) => job.write(&dest, stop, publish),
            Self::LayeredVmd(actor, end) => {
                let data = project::model_motion_snapshot(&actor, end)?;
                crate::motion::save_vmd(&dest, &data)
            }
            Self::Pmm(mut doc) => {
                bake_pmm_layers(&mut doc)?;
                crate::pmm_out::write(&doc, &dest)
            }
            Self::PmmCopy(mut doc, source) => {
                bake_pmm_layers(&mut doc)?;
                crate::pmm_out::write_copy(&doc, &source, &dest)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Cmd;
    use crate::{edit::Document, scene};

    #[test]
    fn credit_worker_only_exports_public_text_from_request_time() -> anyhow::Result<()> {
        let mut d = Document::new(scene::blank(), None);
        assert!(super::FileOutput::snapshot(&d, &Cmd::CreditText).is_err());
        d.credit_sheet[0] = "作者名と作品名".into();
        d.credit_sheet[1] = "非公開メモ".into();
        let job = super::FileOutput::snapshot(&d, &Cmd::CreditText)?;
        d.credit_sheet[0].clear();
        drop(d);
        let dir = std::env::temp_dir().join(format!(
            "M3WE-export-credit-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos()
        ));
        std::fs::create_dir(&dir)?;
        let file = dir.join("credit.txt");
        let target = file.clone();
        std::thread::spawn(move || job.write(&target))
            .join()
            .unwrap()?;
        assert!(
            super::FileOutput::Credit("別の作品".into())
                .write(&file)
                .is_err()
        );
        assert_eq!(std::fs::read_to_string(&file)?, "作者名と作品名");
        std::fs::remove_file(file)?;
        std::fs::remove_dir(dir)?;
        Ok(())
    }

    #[test]
    fn pmm_checks_original_rig_before_snapshot_for_both_writers() -> anyhow::Result<()> {
        use super::FileOutput;
        let mut d = Document::new(crate::test_scene::scene(), None);
        let check = |doc: &Document, expected: &str| {
            for result in [
                FileOutput::snapshot(doc, &Cmd::Pmm),
                FileOutput::copy_of(doc, "source.pmm".into()),
            ] {
                let error = result.err().expect("unsupported PMM setting").to_string();
                assert!(error.contains(expected) && error.contains(".m3we"), "{error}");
            }
        };
        d.english_ui = false;
        d.scene.rig.cameras.push(Vec::new());
        check(&d, "複数のカメラ");
        d.scene.rig.cameras.pop();
        d.scene.rig.lights.push(Default::default());
        check(&d, "追加のライト");
        d.scene.rig.lights.pop();
        d.scene.rig.targets.insert(0,
            crate::target_camera::TargetCamera::from_view(scene::Camera::default()));
        check(&d, "ターゲットカメラ");
        d.scene.rig.targets.clear();
        d.english_ui = true;
        d.scene.rig.motion.insert(0, serde_json::from_value(serde_json::json!({
            "enabled":true, "amount":0, "orbit":12, "shake":0, "speed":1,
            "seed":5, "origin":0, "reference":[0, 0, 0]
        }))?);
        check(&d, "camera rigs");
        d.scene.rig.motion.clear();
        d.scene.rig.gaze.insert(0, serde_json::from_value(serde_json::json!({
            "enabled":true, "eyes":100, "head":30, "neck":15
        }))?);
        check(&d, "gaze tracking");
        d.scene.rig.gaze.clear();
        assert!(FileOutput::snapshot(&d, &Cmd::Pmm).is_ok());
        Ok(())
    }

    #[test]
    fn pmm_snapshot_uses_current_view_instead_of_original_startup_mode() {
        let mut doc = Document::new(crate::test_scene::scene(), None);
        doc.pmm_view.camera = Some(false);
        doc.target = crate::track::Target::Camera;
        doc.orbit = None;
        let camera = super::pmm_snapshot(&doc).unwrap();
        doc.pmm_view.camera = Some(true);
        doc.orbit = Some(crate::scene::Camera::default());
        let work = super::pmm_snapshot(&doc).unwrap();
        assert!(camera.starts_in_camera_view());
        assert!(!work.starts_in_camera_view());
        assert_eq!(doc.pmm_view.camera, Some(true));
    }

    #[test]
    fn background_export_retains_distinct_actor_guids() -> anyhow::Result<()> {
        let mut scene = crate::test_scene::scene();
        scene.actors.push(scene.actors[0].clone());
        let doc = Document::new(scene, None);
        let ids = crate::project::scene_guids(&doc.scene)?;
        assert_ne!(ids[0], ids[1]);
        let copy = super::pmm_snapshot(&doc)?;
        assert_eq!(crate::project::scene_guids(&copy.scene)?, ids);
        Ok(())
    }

    #[test]
    fn track_export_keeps_the_chosen_pose_after_the_tab_is_closed() -> anyhow::Result<()> {
        let mut doc = Document::new(crate::test_scene::scene(), None);
        doc.actor = 0;
        doc.frame = 5;
        let face = doc.scene.actors[0].model.morphs[0].name.clone();
        doc.draft.frame = 5;
        doc.draft.faces.insert((0, face.clone()), 0.375);
        let pose = super::FileOutput::snapshot(&doc, &Cmd::Vpd)?;
        let keys = super::FileOutput::snapshot(&doc, &Cmd::Vmd)?;
        let before = doc.scene.actors[0]
            .motion
            .bones
            .values()
            .map(Vec::len)
            .sum::<usize>();
        assert!(before > 0);
        doc.draft.faces.clear();
        doc.scene.actors[0].motion.bones.clear();
        drop(doc);
        let folder = std::env::temp_dir().join(format!(
            "M3WE-track-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos()
        ));
        std::fs::create_dir(&folder)?;
        let vpd = folder.join("current.vpd");
        let vmd = folder.join("motion.vmd");
        let result = std::thread::spawn(move || -> anyhow::Result<()> {
            pose.write(&vpd)?;
            keys.write(&vmd)?;
            let captured = crate::motion::load_vpd(&vpd)?;
            let saved = crate::motion::load_vmd(&vmd)?;
            assert_eq!(captured.faces[&face][0].value, 0.375);
            assert_eq!(saved.bones.values().map(Vec::len).sum::<usize>(), before);
            Ok(())
        })
        .join();
        let _ = std::fs::remove_file(folder.join("current.vpd"));
        let _ = std::fs::remove_file(folder.join("motion.vmd"));
        let _ = std::fs::remove_dir(folder);
        result.unwrap()
    }
}
