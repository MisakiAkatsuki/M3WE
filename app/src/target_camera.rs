//! Each camera may aim independently, including cameras without any motion keys.
use crate::{
    edit::{Document, HistoryAction},
    focus::Focus,
    motion::Scene,
    rig::Snapshot,
    scene::{self, Camera, Joint},
};
use anyhow::{Result, ensure};
use glam::Vec3;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TargetCamera {
    pub enabled: bool,
    pub focus: Focus,
    pub offset: [f32; 3],
}

impl TargetCamera {
    pub(crate) fn from_view(c: Camera) -> Self {
        Self {
            enabled: true,
            focus: Focus::Point {
                xyz: c.target.to_array(),
            },
            offset: [0.; 3],
        }
    }

    fn valid(&self, s: &Scene) -> bool {
        self.focus.valid(s)
            && self
                .offset
                .iter()
                .all(|x| x.is_finite() && x.abs() <= 100_000.)
    }
}

pub(crate) fn validate(s: &Scene) -> Result<()> {
    ensure!(
        s.rig
            .targets
            .iter()
            .all(|(&id, c)| id < s.rig.cameras.len() && c.valid(s)),
        "ターゲットカメラの対象と位置を確認してください"
    );
    Ok(())
}

pub(crate) fn detach_camera<T>(settings: &mut BTreeMap<usize, T>, removed: usize) {
    for (id, c) in std::mem::take(settings) {
        if id != removed {
            settings.insert(if id > removed { id - 1 } else { id }, c);
        }
    }
}

pub(crate) fn set(
    d: &mut Document,
    index: usize,
    revision: String,
    setting: Option<TargetCamera>,
) -> Result<()> {
    ensure!(
        index == d.scene.rig.camera && d.changed.to_string() == revision,
        "カメラを選び直してください"
    );
    ensure!(
        setting.as_ref().is_none_or(|c| c.valid(&d.scene)),
        "注視する対象と位置を確認してください"
    );
    if d.scene.rig.targets.get(&index) == setting.as_ref() {
        return Ok(());
    }
    let before = Snapshot::capture(&d.scene);
    if let Some(config) = setting {
        d.scene.rig.targets.insert(index, config);
    } else {
        d.scene.rig.targets.remove(&index);
    }
    d.commit_constraint(before, HistoryAction::TargetCamera);
    Ok(())
}

pub(crate) fn active(s: &Scene, index: usize) -> bool {
    s.rig.targets.get(&index).is_some_and(|t| t.enabled)
        || s.rig.motion.get(&index).is_some_and(|r| r.active())
}

pub(crate) fn dependencies(s: &Scene, index: usize, mut add: impl FnMut(usize)) {
    let aim = s
        .rig
        .targets
        .get(&index)
        .filter(|t| t.enabled)
        .map(|t| &t.focus);
    let follow = s
        .rig
        .motion
        .get(&index)
        .filter(|r| r.enabled && r.amount > 0)
        .and_then(|r| r.follow.as_ref());
    for focus in aim.into_iter().chain(follow) {
        match focus {
            Focus::Point { .. } => {}
            Focus::Bone { actor, .. } => add(*actor),
            Focus::Accessory { actor } => {
                if let Some(a) = s.actors.get(*actor) {
                    for k in &a.accessory {
                        if let Some((owner, _)) = k.parent {
                            add(owner);
                        }
                    }
                }
            }
        }
    }
}

pub(crate) fn eye(c: &Camera) -> Vec3 {
    c.target + scene::rotate(-c.rotation) * Vec3::Z * c.distance
}

fn look_at(mut c: Camera, pos: Vec3, target: Vec3) -> Camera {
    let direction = target - pos;
    let Some(dir) = direction.try_normalize() else {
        return c;
    };
    if !direction.length_squared().is_finite() || direction.length_squared() < 1e-8 {
        return c;
    }
    // A VMD camera faces +Z at zero angles. Preserve position, roll and
    // lens. At a pole, keep the authored heading to avoid an arbitrary flip.
    c.rotation.x = dir.y.clamp(-1., 1.).asin();
    if dir.x * dir.x + dir.z * dir.z > 1e-10 {
        c.rotation.y = (-dir.x).atan2(dir.z);
    }
    c.distance = -direction.length();
    c.target = target;
    c
}

pub(crate) fn evaluate(
    s: &Scene,
    index: usize,
    frame: f32,
    c: Camera,
    mut joint: impl FnMut(usize, usize) -> Option<Joint>,
) -> Camera {
    let goal = s
        .rig
        .targets
        .get(&index)
        .filter(|c| c.enabled)
        .and_then(|target| {
            target
                .focus
                .position(s, frame, &mut joint)
                .map(|p| p + Vec3::from_array(target.offset))
        });
    let c = crate::camera_rig::evaluate(s, index, frame, c, goal, joint);
    goal.map_or(c, |center| look_at(c, eye(&c), center))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_camera_preserves_pivot_roll_and_lens() {
        let c = Camera {
            target: Vec3::new(-8., 2., 5.),
            rotation: Vec3::new(0.12, -0.4, 0.28),
            distance: -19.,
            fov: 25.,
            ..Default::default()
        };
        let p = eye(&c);
        for goal in [
            Vec3::new(2., 11., -5.),
            p - Vec3::Z,
            p + Vec3::Y * 40.,
            p + Vec3::X * 20.,
        ] {
            let result = look_at(c, p, goal);
            assert_eq!(result.target, goal);
            assert_eq!(result.fov, c.fov);
            assert_eq!(result.rotation.z, c.rotation.z);
            assert!(eye(&result).abs_diff_eq(p, 1e-4));
            assert!(
                (scene::rotate(-result.rotation) * Vec3::Z).dot((goal - p).normalize()) > 0.99999
            );
        }
        let zero = look_at(c, p, p);
        assert_eq!(zero.rotation, c.rotation);
        assert_eq!(zero.distance, c.distance);
    }

    #[test]
    fn target_camera_independent_track_save_and_bake() -> Result<()> {
        use crate::rig::Action::*;
        let mut s = crate::test_scene::scene();
        let _model = crate::test_scene::ModelFile::attach(&mut s)?;
        let mut d = Document::new(s, None);
        let original = d.scene.camera.clone();
        let source = scene::view(&d.scene, 0.);
        d.rig_action(AddTargetCamera)?;
        assert_eq!(d.scene.rig.camera, 1);
        assert!(active(&d.scene, 1) && !active(&d.scene, 0));
        let config = TargetCamera {
            enabled: true,
            focus: Focus::Bone {
                actor: 0,
                bone: "左手首".into(),
            },
            offset: [0., 1., 0.],
        };
        let rev = d.changed.to_string();
        set(&mut d, 1, rev, Some(config.clone()))?;
        assert_eq!(scene::view(&d.scene, 0.).target, source.target);
        assert_eq!(d.scene.camera_track(0), original);
        d.rig_action(Base)?;
        let track = crate::parenting::camera_motion(&d)?.camera;
        assert_eq!(track.len(), d.scene.end as usize + 1);
        let wrist = d.scene.actors[0]
            .model
            .bones
            .iter()
            .position(|b| b.name == "左手首")
            .unwrap();
        for f in [0, 15, 30] {
            let pose = scene::pose(&d.scene, f as f32);
            let view = scene::view_with_pose(&d.scene, f as f32, &pose);
            assert!(
                view.target
                    .abs_diff_eq(pose[0].joints[wrist] + Vec3::Y, 1e-4)
            );
            assert!(view.target.abs_diff_eq(track[f].target, 1e-4));
            assert!(view.rotation.abs_diff_eq(track[f].rotation, 1e-4));
        }
        let path = std::env::temp_dir().join(format!("m3we-aim-{}.m3we", crate::project::guid()?));
        d.save_snapshot()?.write(&path, false)?;
        let loaded = Document::open(&path)?;
        std::fs::remove_file(path)?;
        assert_eq!(loaded.scene.rig.targets[&1], config);
        d.history(false);
        assert_eq!(d.scene.rig.output, 0);
        d.rig_action(RemoveCamera)?;
        assert!(d.scene.rig.targets.is_empty());
        d.history(false);
        assert_eq!(d.scene.rig.targets[&1], config);
        Ok(())
    }
}
