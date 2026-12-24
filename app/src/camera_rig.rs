//! Additive camera motion. Sampling depends on absolute scene time, including
//! subframes. Seeking, saving and exporting never advance a random generator.
use crate::{
    edit::{Document, HistoryAction},
    focus::Focus,
    motion::Scene,
    rig::Snapshot,
    scene::{self, Camera, Joint},
};
use anyhow::{Result, ensure};
use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct CameraRig {
    pub enabled: bool,
    pub follow: Option<Focus>,
    pub amount: u8,
    pub orbit: f32,
    pub shake: u8,
    pub speed: f32,
    pub seed: u16,
    pub origin: u32,
    pub reference: [f32; 3],
}

impl CameraRig {
    fn valid(&self, s: &Scene) -> bool {
        self.amount <= 100
            && self.shake <= 100
            && (-360.0..=360.0).contains(&self.orbit)
            && (0.1..=6.0).contains(&self.speed)
            && self
                .reference
                .iter()
                .all(|n| n.is_finite() && n.abs() <= 1e7)
            && self
                .follow
                .as_ref()
                .is_none_or(|v| !matches!(v, Focus::Point { .. }) && v.valid(s))
    }

    pub(crate) fn active(&self) -> bool {
        self.enabled
            && (self.orbit != 0. || self.shake > 0 || self.follow.is_some() && self.amount > 0)
    }
}

pub(crate) fn validate(s: &Scene) -> Result<()> {
    ensure!(
        s.rig
            .motion
            .iter()
            .all(|(&i, r)| i < s.rig.cameras.len() && r.valid(s)),
        "カメラリグの設定を確認してください"
    );
    Ok(())
}

pub(crate) fn detach(s: &mut Scene, index: usize) {
    for r in s.rig.motion.values_mut() {
        if r.follow.as_mut().is_some_and(|f| !f.detach(index)) {
            r.follow = None;
            r.reference = [0.; 3];
        }
    }
}

fn reference_at(s: &Scene, focus: &Focus, frame: f32) -> Option<Vec3> {
    focus.position(s, frame, |i, b| {
        let values = scene::walk_subset(s, frame, Some(&[i]), |_, _, _| {});
        values.get(i)?.get(b).copied()
    })
}

pub(crate) fn set(
    d: &mut Document,
    index: usize,
    revision: String,
    mut setting: Option<CameraRig>,
    rebase: bool,
) -> Result<()> {
    ensure!(
        index == d.scene.rig.camera && d.changed.to_string() == revision,
        "カメラを選び直してください"
    );
    let previous = d.scene.rig.motion.get(&index);
    if let Some(next) = &mut setting {
        ensure!(
            next.valid(&d.scene),
            "カメラリグの対象と数値を確認してください"
        );
        // Reference positions belong to the scene, not the UI. Adjusting
        // strength on another frame must not reset either reference.
        next.origin = if rebase {
            d.frame
        } else {
            previous.map_or(d.frame, |p| p.origin)
        };
        next.reference = if let Some(focus) = &next.follow {
            if !rebase
                && let Some(p) = previous
                && p.follow == next.follow
            {
                p.reference
            } else {
                reference_at(&d.scene, focus, next.origin as f32)
                    .ok_or_else(|| anyhow::anyhow!("追従先の位置を取得できません"))?
                    .to_array()
            }
        } else {
            [0.; 3]
        };
        ensure!(next.valid(&d.scene), "追従先の座標が範囲外です");
    }
    if previous == setting.as_ref() {
        return Ok(());
    }
    let before = Snapshot::capture(&d.scene);
    if let Some(r) = setting {
        d.scene.rig.motion.insert(index, r);
    } else {
        d.scene.rig.motion.remove(&index);
    }
    d.commit_constraint(before, HistoryAction::CameraRig);
    Ok(())
}

// Three incommensurate bands give slow drift plus restrained high-frequency
// variation, without frame-to-frame jumps. No mutable state is shared by renders.
fn drift(time: f32, seed: u16, axis: u32) -> f32 {
    let mut h = (u32::from(seed) + axis * 65536).wrapping_mul(0x9e3779b9);
    h = (h ^ (h >> 16)).wrapping_mul(0x85ebca6b);
    let phase = |shift: u32| ((h >> shift) & 1023u32) as f32 * (std::f32::consts::TAU / 1024.);
    let k = 1. + axis as f32 * 0.137;
    0.62 * (time * 2.33 * k + phase(0)).sin()
        + 0.26 * (time * 5.52 / k + phase(10)).sin()
        + 0.12 * (time * 10.7 * k + phase(20)).sin()
}

pub(crate) fn evaluate(
    s: &Scene,
    index: usize,
    frame: f32,
    mut c: Camera,
    goal: Option<Vec3>,
    joint: impl FnMut(usize, usize) -> Option<Joint>,
) -> Camera {
    let Some(r) = s.rig.motion.get(&index).filter(|r| r.active()) else {
        return c;
    };
    if r.amount > 0
        && let Some(f) = &r.follow
        && let Some(p) = f.position(s, frame, joint)
    {
        c.target += (p - Vec3::from_array(r.reference)) * (r.amount as f32 * 0.01);
    }
    let seconds = (frame - r.origin as f32) / 30.;
    if r.orbit != 0. {
        let angle = (seconds * r.orbit).to_radians();
        if let Some(center) = goal {
            c.target = center + Quat::from_rotation_y(-angle) * (c.target - center);
        }
        c.rotation.y += angle;
    }
    if r.shake != 0 {
        let amplitude = r.shake as f32 * 0.01;
        let noise = |axis| drift(seconds * r.speed, r.seed, axis);
        let local = Vec3::new(noise(0) * 0.4, noise(1) * 0.32, noise(2) * 0.19);
        c.target += scene::rotate(-c.rotation) * local * amplitude;
        c.rotation.z += noise(3) * 0.019 * amplitude;
    }
    c
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::target_camera::{self, TargetCamera, eye};

    fn example() -> CameraRig {
        CameraRig {
            enabled: true,
            follow: None,
            amount: 100,
            orbit: 90.,
            shake: 0,
            speed: 1.,
            seed: 7,
            origin: 0,
            reference: [0.; 3],
        }
    }

    fn edit(d: &mut Document, r: CameraRig, rebase: bool) -> Result<()> {
        set(
            d,
            d.scene.rig.camera,
            d.changed.to_string(),
            Some(r),
            rebase,
        )
    }

    #[test]
    fn camera_rig_orbits_around_explicit_target_and_preserves_authored_keys() -> Result<()> {
        let mut d = Document::new(crate::test_scene::scene(), None);
        let original = d.scene.camera.clone();
        let base = scene::view(&d.scene, 0.);
        edit(&mut d, example(), false)?;
        let v = scene::view(&d.scene, 30.);
        assert!(eye(&v).abs_diff_eq(
            base.target
                + Quat::from_rotation_y(-std::f32::consts::FRAC_PI_2) * (eye(&base) - base.target),
            1e-4
        ));
        let point = Vec3::new(2., 13., 4.);
        let revision = d.changed.to_string();
        target_camera::set(
            &mut d,
            0,
            revision,
            Some(TargetCamera {
                enabled: true,
                focus: Focus::Point {
                    xyz: point.to_array(),
                },
                offset: [0.; 3],
            }),
        )?;
        let v = scene::view(&d.scene, 30.);
        assert_eq!(v.target, point);
        assert!(eye(&v).abs_diff_eq(
            point + Quat::from_rotation_y(-std::f32::consts::FRAC_PI_2) * (eye(&base) - point),
            1e-4
        ));
        d.history(false);
        d.history(false);
        assert_eq!(eye(&scene::view(&d.scene, 30.)), eye(&base));
        assert_eq!(d.scene.camera, original);
        d.history(true);
        assert!(target_camera::active(&d.scene, 0));
        Ok(())
    }

    #[test]
    fn camera_rig_follow_and_handheld_repeat_after_seek_save_and_camera_bake() -> Result<()> {
        let mut s = crate::test_scene::scene();
        let _model = crate::test_scene::ModelFile::attach(&mut s)?;
        let mut d = Document::new(s, None);
        let original = scene::view(&d.scene, 0.);
        let subject = Focus::Bone {
            actor: 0,
            bone: "左手首".into(),
        };
        let delta = reference_at(&d.scene, &subject, 30.).unwrap()
            - reference_at(&d.scene, &subject, 0.).unwrap();
        assert!(delta.length() > 0.01);
        let mut rig = CameraRig {
            amount: 50,
            orbit: 0.,
            follow: Some(subject),
            ..example()
        };
        edit(&mut d, rig.clone(), false)?;
        assert_eq!(scene::view(&d.scene, 0.).target, original.target);
        assert!(
            scene::view(&d.scene, 30.)
                .target
                .abs_diff_eq(original.target + delta * 0.5, 1e-4)
        );
        d.frame = 30;
        edit(&mut d, rig.clone(), true)?;
        assert_eq!(scene::view(&d.scene, 30.).target, original.target);
        rig.shake = 70;
        rig.orbit = -27.;
        rig.seed = 300;
        d.frame = 60;
        edit(&mut d, rig.clone(), false)?;
        let sample = |d: &Document| scene::view(&d.scene, 42.5);
        let v = sample(&d);
        assert_eq!(d.scene.rig.motion[&0].origin, 30);
        let motion = crate::parenting::camera_motion(&d)?;
        assert_eq!(sample(&d).target, v.target);
        assert_eq!(motion.camera.len(), 121);
        for frame in [0, 30, 42, 83, 120] {
            let c = scene::view(&d.scene, frame as f32);
            assert!(motion.camera[frame].target.abs_diff_eq(c.target, 1e-4));
            assert!(motion.camera[frame].rotation.abs_diff_eq(c.rotation, 1e-4));
        }
        rig.seed += 1;
        edit(&mut d, rig.clone(), false)?;
        assert_ne!(sample(&d).target, v.target);
        d.history(false);
        let path = std::env::temp_dir().join(format!("m3we-rig-{}.m3we", crate::project::guid()?));
        d.save_snapshot()?.write(&path, false)?;
        let loaded = Document::open(&path)?;
        std::fs::remove_file(path)?;
        assert_eq!(sample(&loaded).target, v.target);
        assert_eq!(sample(&loaded).rotation, v.rotation);
        rig.enabled = false;
        edit(&mut d, rig, false)?;
        assert_eq!(sample(&d).target, original.target);
        assert_eq!(sample(&d).rotation, original.rotation);
        Ok(())
    }
}
