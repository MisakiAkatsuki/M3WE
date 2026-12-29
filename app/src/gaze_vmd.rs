//! VMD has no gaze constraint. Sample the final pose of the affected bones
//! in the same order as playback, keeping the other channels sparse.
use super::{Channels, Focus};
use crate::{
    edit::Document,
    motion::{self, BoneKey, Motion, Scene, SwitchKey},
    parenting, physics, scene,
};
use anyhow::{Context, Result, ensure};
use std::{
    collections::BTreeSet,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

pub(crate) fn active(s: &Scene, actor: usize) -> bool {
    s.rig.gaze.get(&actor).is_some_and(|g| {
        g.enabled && g.eyes.max(g.head).max(g.neck) > 0
    })
}

pub(crate) fn dependencies(s: &Scene, actor: usize) -> Vec<usize> {
    let mut models = vec![actor];
    let mut cameras = BTreeSet::new();
    match &s.rig.gaze[&actor].focus {
        Some(Focus::Point { .. }) => {}
        Some(Focus::Bone { actor, .. }) => models.push(*actor),
        Some(Focus::Accessory { actor }) => {
            models.extend(s.actors[*actor].accessory.iter()
                .filter_map(|k| k.parent.map(|(owner, _)| owner)));
        }
        None => {
            cameras.insert(s.rig.output);
            cameras.extend(s.rig.cuts.range(..=s.end).map(|(_, &camera)| camera));
        }
    }
    parenting::sampling_actors(s, s.end, &models, cameras)
}

pub(crate) struct Snapshot {
    scene: Scene,
    actor: usize,
    bones: Vec<usize>,
    reviewed_switches: Option<Vec<SwitchKey>>,
    physics: physics::Options,
    cache: physics::Cache,
    version: u64,
    english: bool,
}

impl Snapshot {
    pub(crate) fn new(d: &Document, reviewed: Option<Motion>) -> Result<Self> {
        let mut job = Self::from_scene(&d.scene, d.actor, d.english_ui)?;
        job.physics = d.physics.clone();
        job.cache = d.cache.clone();
        job.version = d.version;
        if let Some(mut motion) = reviewed {
            // A reviewed export drops external parent links. Keep them while
            // evaluating the model and filter the exported switches only.
            let source = &mut job.scene.actors[d.actor].motion;
            std::mem::swap(&mut motion.switches, &mut source.switches);
            job.reviewed_switches = Some(std::mem::take(&mut source.switches));
            *source = motion;
        }
        Ok(job)
    }

    pub(crate) fn from_scene(s: &Scene, actor: usize, english: bool) -> Result<Self> {
        ensure!(s.end <= 180_000, "{}", if english {
            "Gaze tracking can be converted to VMD keys up to frame 180,000."
        } else {
            "視線の追従をVMDのキーに変換できるのは、最終フレームが180,000 Fまでのシーンです。"
        });
        parenting::validate(s)?;
        let source = &s.actors[actor];
        let gaze = &s.rig.gaze[&actor];
        let channels = Channels::for_model(&source.model);
        let mut bones = Vec::new();
        for (bone, amount) in [
            (channels.neck, gaze.neck),
            (channels.head, gaze.head),
            (channels.eyes[0], gaze.eyes),
            (channels.eyes[1], gaze.eyes),
        ] {
            if let Some(index) = bone.filter(|_| amount > 0) {
                bones.push(index);
            }
        }
        ensure!(!bones.is_empty(), "{}", if english {
            "No matching eye, head or neck bone was found. Check the gaze tracking settings."
        } else {
            "視線の追従に使うボーンがありません。目・頭・首の設定を確認してください。"
        });
        let mut scene = parenting::camera_snapshot(s);
        // All gaze targets are sampled before any of the turns are applied.
        // Only the exported model needs the second part of that evaluation.
        scene.rig.gaze.retain(|&id, _| id == actor);
        let output = &mut scene.actors[actor];
        output.motion.name.clone_from(&source.motion.name);
        output.model.pmm_bone_names.clone_from(&source.model.pmm_bone_names);
        output.model.pmm_face_names.clone_from(&source.model.pmm_face_names);
        Ok(Self {
            scene, actor, bones, reviewed_switches: None, english,
            physics: Default::default(), cache: Default::default(), version: 0,
        })
    }

    pub(crate) fn frames(&self) -> u32 {
        self.scene.end + 1
    }

    pub(crate) fn bake(self, stop: &AtomicBool, mut publish: impl FnMut(u32, u32)) -> Result<Motion> {
        let total = self.frames();
        let cancelled = if self.english { "VMD export cancelled." } else { "VMDの書き出しを中止しました" };
        ensure!(!stop.load(Ordering::Relaxed), "{cancelled}");
        let s = &self.scene;
        let actor = &s.actors[self.actor];
        let mut data = actor.motion.clone();
        crate::corrections::bake(actor, &mut data, s.end)?;
        if let Some(switches) = self.reviewed_switches {
            data.switches = switches;
        }
        let mut tracks = self.bones.into_iter().map(|index| {
            (index, Vec::with_capacity(total as usize))
        }).collect::<Vec<_>>();
        let actors = dependencies(s, self.actor);
        let mut sample = self.cache.camera_frames(s, self.version, &self.physics, &actors);
        let mut prior = None;
        for frame in 0..total {
            let percent = frame * 100 / total;
            if prior != Some(percent) || frame == s.end {
                publish(frame, total);
                prior = Some(percent);
            }
            ensure!(!stop.load(Ordering::Relaxed), "{cancelled}");
            let at = frame as f32;
            let mut rigs = sample(at);
            super::apply(s, at, &mut rigs);
            let skeleton = &rigs[self.actor];
            let weights = skeleton.resolved_weights.as_deref().unwrap_or_default();
            for (index, row) in &mut tracks {
                let name = &actor.model.bones[*index].name;
                // Remove the parent, grant and bone morph transforms. Writing
                // world rotations here would apply those transforms twice.
                let local = skeleton.local_pose(*index, actor, at, weights)
                    .filter(|joint| joint.q.is_finite())
                    .with_context(|| if self.english {
                        format!("Could not sample gaze tracking for {name} at frame {frame}.")
                    } else {
                        format!("{frame} Fの「{name}」の視線を変換できません。")
                    })?;
                let base = data.bones.get(name).map(Vec::as_slice).unwrap_or_default();
                let mut key = match base.binary_search_by_key(&frame, |k| k.frame) {
                    Ok(i) => base[i].clone(),
                    Err(_) => BoneKey {
                        frame,
                        pos: parenting::bone_sample(actor, *index, base, at).0,
                        curves: [scene::LINE; 4],
                        ..Default::default()
                    },
                };
                key.rot = local.q;
                row.push(key);
            }
        }
        ensure!(!stop.load(Ordering::Relaxed), "{cancelled}");
        for (index, mut keys) in tracks {
            let name = &actor.model.bones[index].name;
            if let Some(base) = data.bones.get(name) {
                keys.extend_from_slice(&base[base.partition_point(|k| k.frame <= s.end)..]);
            }
            // A physics flag applies until the next key, including on the
            // newly inserted samples between two original keys.
            if actor.motion.physics_off.contains_key(name) || actor.motion.overlays.bones.contains_key(name) {
                let mut off = Vec::new();
                for k in &keys {
                    let Some((source, flags)) = actor.motion.physics_track(name, k.frame as f32) else { continue };
                    let n = source.partition_point(|old| old.frame <= k.frame);
                    if n > 0 && flags.binary_search(&source[n - 1].frame).is_ok() {
                        off.push(k.frame);
                    }
                }
                data.physics_off.insert(name.clone(), off);
            }
            data.bones.insert(name.clone(), keys);
        }
        motion::validate_vmd_channels(&actor.model, &data)?;
        Ok(data)
    }

    pub(crate) fn write(
        self, path: &Path, stop: &AtomicBool, publish: impl FnMut(u32, u32),
    ) -> Result<()> {
        let data = self.bake(stop, publish)?;
        let bytes = motion::encode_vmd(&data)?;
        crate::camera_follow::vmd::save_new(path, &bytes, stop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        app::{Cmd, file_queue::FileOutput},
        gaze::Gaze,
        ui::assign::model_export::{Choice, Review},
    };
    use glam::Vec3;

    fn document() -> Document {
        let mut scene = crate::test_scene::scene();
        scene.end = 8;
        let model = &mut scene.actors[0].model;
        let head = model.bones.iter().position(|b| b.name == "頭").unwrap();
        for (name, x) in [("左目", 0.3), ("右目", -0.3)] {
            let eye = model.bones.len();
            model.bones.push(crate::model::Bone {
                name: name.into(), parent: Some(head), pos: Vec3::new(x, 11.3, -0.3),
                ..Default::default()
            });
            model.deform_order.push(eye);
            model.hierarchy.push(eye);
        }
        scene.rig.gaze.insert(0, Gaze {
            enabled: true, focus: None, eyes: 100, head: 50, neck: 25,
        });
        Document::new(scene, None)
    }

    #[test]
    fn gaze_vmd_matches_head_neck_and_eyes_across_camera_cut() -> Result<()> {
        let mut d = document();
        let s = &mut d.scene;
        s.actors.push(s.actors[0].clone());
        let mut second = s.camera[0].clone();
        second.target.x = 15.;
        s.rig.cameras.push(vec![second]);
        s.rig.cuts.insert(4, 1);
        s.rig.motion.insert(1, crate::camera_rig::CameraRig {
            enabled: true, amount: 70, follow: Some(Focus::Bone { actor: 1, bone: "左手首".into() }),
            orbit: 30., shake: 20, speed: 1., seed: 77, origin: 0, reference: [0.; 3],
        });
        let source = &mut s.actors[0].motion;
        source.physics_off.insert("頭".into(), vec![0]);
        source.bones.get_mut("頭").unwrap()[0].pos.x = 0.25;
        let original = source.bones.clone();
        d.start = 2;
        d.last = 6;
        let job = FileOutput::snapshot(&d, &Cmd::Vmd)?;
        assert_eq!(job.frames(), 9);
        let dir = std::env::temp_dir().join(format!("M3WE-gaze-{}", crate::project::guid()?));
        std::fs::create_dir(&dir)?;
        let path = dir.join("motion.vmd");
        job.write(&path)?;
        let saved = motion::load_vmd(&path)?;
        std::fs::remove_file(&path)?;
        std::fs::remove_dir(&dir)?;
        assert_eq!(saved.name, d.scene.actors[0].motion.name);
        assert_eq!(saved.bones["左腕"].len(), original["左腕"].len());
        assert_eq!(saved.bones["頭"][0].pos, original["頭"][0].pos);
        assert_eq!(saved.bones["頭"][0].curves, original["頭"][0].curves);
        assert_eq!(saved.bones["頭"][9].frame, 30);
        assert_eq!(saved.physics_off["頭"], (0..=8).collect::<Vec<_>>());
        assert_eq!(saved.bones["右目"].len(), 9);
        assert_eq!(d.scene.actors[0].motion.bones, original);
        assert_eq!(crate::project::motion_snapshot(&d.scene, Some(1))?.bones["頭"].len(), 5);
        let mut loaded = d.scene.clone();
        loaded.actors[0].motion = saved;
        loaded.rig.gaze.clear();
        for frame in 0..=8 {
            let expected = scene::pose(&d.scene, frame as f32);
            let actual = scene::pose(&loaded, frame as f32);
            for (i, b) in loaded.actors[0].model.bones.iter().enumerate() {
                if matches!(b.name.as_str(), "頭" | "首" | "左目" | "右目") {
                    let dot = expected[0].orientations[i].dot(actual[0].orientations[i]).abs();
                    assert!(dot > 0.99999, "{} at {frame} F: {dot}", b.name);
                    assert!(expected[0].joints[i].distance(actual[0].joints[i]) < 1e-4);
                }
            }
        }
        Ok(())
    }

    #[test]
    fn gaze_vmd_keeps_selection_sparse_and_respects_review_and_disabled_state() -> Result<()> {
        let mut d = document();
        d.target = crate::track::Target::Bone(0, "頭".into());
        d.timeline.mode = crate::sheet::Mode::Graph;
        d.sel = BTreeSet::from([0]);
        let selected = crate::transfer::selection_motion(&d)?;
        assert_eq!(selected.bones.len(), 1);
        assert_eq!(selected.bones["頭"], d.scene.actors[0].motion.bones["頭"][..1]);
        let setting = d.scene.rig.gaze.get_mut(&0).unwrap();
        setting.enabled = false;
        assert_eq!(crate::project::motion_snapshot(&d.scene, Some(0))?.bones,
            d.scene.actors[0].motion.bones);
        d.scene.rig.gaze.get_mut(&0).unwrap().enabled = true;
        d.scene.rig.gaze.get_mut(&0).unwrap().focus =
            Some(Focus::Bone { actor: 0, bone: "右手首".into() });
        let motion = &mut d.scene.actors[0].motion;
        motion.bones.clear();
        motion.faces.clear();
        motion.bones.insert("extra".into(), vec![BoneKey::default()]);
        let mut review = Review::open(&d)?.unwrap();
        review.choose(Choice::All(false));
        let data = Snapshot::new(&d, Some(review.snapshot(&d)?))?
            .bake(&AtomicBool::new(false), |_, _| {})?;
        assert_eq!(data.bones.len(), 4);
        assert_eq!(data.bones["首"].len(), 9);
        assert!(!data.bones.contains_key("extra"));
        Ok(())
    }

    #[test]
    fn gaze_vmd_cancel_and_length_limit_leave_no_file() -> Result<()> {
        let mut d = document();
        let dir = std::env::temp_dir().join(format!("M3WE-gaze-{}", crate::project::guid()?));
        std::fs::create_dir(&dir)?;
        let path = dir.join("cancel.vmd");
        let stop = AtomicBool::new(false);
        let job = FileOutput::snapshot(&d, &Cmd::Vmd)?;
        let result = job.write_with_progress(&path, &stop, |i, _| {
            if i == 3 { stop.store(true, Ordering::Relaxed); }
        });
        assert!(stop.load(Ordering::Relaxed) && result.is_err() && !path.try_exists()?);
        std::fs::remove_dir(dir)?;
        d.scene.end = 180_001;
        assert!(FileOutput::snapshot(&d, &Cmd::Vmd).is_err());
        d.scene.rig.gaze.get_mut(&0).unwrap().enabled = false;
        assert_eq!(FileOutput::snapshot(&d, &Cmd::Vmd)?.frames(), 1);
        Ok(())
    }
}
