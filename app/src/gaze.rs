//! A scene constraint. Source motion and the physics simulation stay editable.
use crate::{
    edit::{Document, HistoryAction},
    focus::Focus,
    model::Model,
    motion::Scene,
    rig::Snapshot,
    scene::{self, Skeleton},
};
use anyhow::{Result, ensure};
use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[path = "gaze_vmd.rs"]
pub(crate) mod vmd;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Gaze {
    enabled: bool,
    // Without a fixed target, follow the active output camera across cuts.
    focus: Option<Focus>,
    eyes: u8,
    head: u8,
    neck: u8,
}

#[derive(Default, Clone, Copy)]
struct Channels {
    neck: Option<usize>,
    head: Option<usize>,
    eyes: [Option<usize>; 2],
}

impl Channels {
    fn for_model(m: &Model) -> Self {
        let mut result = Self::default();
        let mut both = None;
        for (i, b) in m.bones.iter().enumerate() {
            let is = |jp: &str, en: &str| {
                b.name == jp
                    || b.name.eq_ignore_ascii_case(en)
                    || b.english_name.eq_ignore_ascii_case(en)
            };
            if is("首", "neck") {
                result.neck.get_or_insert(i);
            } else if is("頭", "head") {
                result.head.get_or_insert(i);
            } else if is("左目", "eye_l") || is("左眼", "left eye") || is("左目", "eye.l") {
                result.eyes[0].get_or_insert(i);
            } else if is("右目", "eye_r") || is("右眼", "right eye") || is("右目", "eye.r") {
                result.eyes[1].get_or_insert(i);
            } else if is("両目", "eyes") {
                both.get_or_insert(i);
            }
        }
        if result.eyes == [None, None] {
            result.eyes[0] = both;
        }
        result
    }

    fn available(self) -> [bool; 3] {
        [
            self.eyes[0].is_some() || self.eyes[1].is_some(),
            self.head.is_some(),
            self.neck.is_some(),
        ]
    }
}

impl Gaze {
    fn valid(&self, scene: &Scene, actor: usize) -> bool {
        self.eyes <= 100
            && self.head <= 100
            && self.neck <= 100
            && scene
                .actors
                .get(actor)
                .is_some_and(|a| a.accessory.is_empty())
            && self.focus.as_ref().is_none_or(|f| f.valid(scene))
    }
}

pub(crate) fn state(s: &Scene, actor: usize) -> Option<serde_json::Value> {
    let model = &s
        .actors
        .get(actor)
        .filter(|a| a.accessory.is_empty())?
        .model;
    let channels = Channels::for_model(model).available();
    if !channels.contains(&true) && !s.rig.gaze.contains_key(&actor) {
        return None;
    }
    Some(serde_json::json!({"channels":channels, "setting":s.rig.gaze.get(&actor)}))
}

pub(crate) fn validate(s: &Scene) -> Result<()> {
    ensure!(
        s.rig.gaze.iter().all(|(&i, g)| g.valid(s, i)),
        "視線の追従先と強さを確認してください"
    );
    Ok(())
}

pub(crate) fn detach(settings: &mut BTreeMap<usize, Gaze>, removed: usize) {
    for (i, mut g) in std::mem::take(settings) {
        if i == removed || g.focus.as_mut().is_some_and(|t| !t.detach(removed)) {
            continue;
        }
        settings.insert(if i > removed { i - 1 } else { i }, g);
    }
}

pub(crate) fn change(
    d: &mut Document,
    actor: usize,
    revision: String,
    setting: Option<Gaze>,
) -> Result<()> {
    ensure!(
        actor == d.actor && d.changed.to_string() == revision,
        "対象モデルが変わりました。視線を設定し直してください"
    );
    if let Some(g) = &setting {
        ensure!(
            g.valid(&d.scene, actor)
                && Channels::for_model(&d.scene.actors[actor].model)
                    .available()
                    .contains(&true),
            "視線の追従先と強さを確認してください"
        );
    }
    if d.scene.rig.gaze.get(&actor) == setting.as_ref() {
        return Ok(());
    }
    let before = Snapshot::capture(&d.scene);
    if let Some(g) = setting {
        d.scene.rig.gaze.insert(actor, g);
    } else {
        d.scene.rig.gaze.remove(&actor);
    }
    d.commit_constraint(before, HistoryAction::Gaze);
    Ok(())
}

pub(crate) fn apply(s: &Scene, frame: f32, rigs: &mut [Skeleton]) {
    if s.rig.gaze.is_empty() {
        return;
    }
    let mut camera = None;
    // Sample every target before turning any model. Mutual gazes are
    // deterministic and do not depend on actor order or playback history.
    let goals: Vec<_> = s
        .rig
        .gaze
        .iter()
        .filter_map(|(&actor, g)| {
            if !g.enabled || g.eyes.max(g.head).max(g.neck) == 0 {
                return None;
            }
            let point = if let Some(target) = &g.focus {
                target.position(s, frame, |i, j| rigs.get(i)?.get(j).copied())?
            } else {
                *camera.get_or_insert_with(|| {
                    let c = scene::view_with_rigs(s, frame, rigs);
                    crate::target_camera::eye(&c)
                })
            };
            point.is_finite().then_some((actor, g, point))
        })
        .collect();
    for (actor, g, point) in goals {
        let (Some(a), Some(r)) = (s.actors.get(actor), rigs.get_mut(actor)) else {
            continue;
        };
        let m = &a.model;
        let c = Channels::for_model(m);
        let mut affected = vec![false; r.len()];
        let mut turn = |index: Option<usize>, amount: u8, yaw: f32, pitch: f32| {
            if amount == 0 {
                return;
            }
            let Some(i) = index else {
                return;
            };
            let Some(j) = r.get(i).copied() else {
                return;
            };
            let Some(v) = (j.q.conjugate() * (point - j.p)).try_normalize() else {
                return;
            };
            // MMD faces -Z. Constrain the correction in the animated bone's
            // own frame so existing tilt is preserved. Ease off behind it.
            let angle = (-v.x)
                .atan2(-v.z)
                .clamp(-yaw.to_radians(), yaw.to_radians());
            let elevation =
                v.y.clamp(-1., 1.)
                    .asin()
                    .clamp(-pitch.to_radians(), pitch.to_radians());
            let weight = amount as f32 / 100. * ((1. - v.z) * 2.).clamp(0., 1.);
            let local =
                Quat::from_rotation_y(angle * weight) * Quat::from_rotation_x(elevation * weight);
            let delta = (j.q * local * j.q.conjugate()).normalize();
            r.turn_branch(m, i, delta, &mut affected);
        };
        turn(c.neck, g.neck, 27., 19.);
        turn(c.head, g.head, 48., 35.);
        for eye in c.eyes {
            turn(eye, g.eyes, 29., 20.);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gaze() -> Gaze {
        Gaze {
            enabled: true,
            focus: Some(Focus::Point {
                xyz: [7., 13., -10.],
            }),
            eyes: 100,
            head: 65,
            neck: 25,
        }
    }

    #[test]
    fn gaze_follows_target_without_changing_keys_or_unrelated_bones() -> Result<()> {
        let mut s = crate::test_scene::scene();
        let m = &mut s.actors[0].model;
        let head = m.bones.iter().position(|b| b.name == "頭").unwrap();
        let neck = m.bones[head].parent.unwrap();
        let eye = m.bones.len();
        m.bones.push(crate::model::Bone {
            name: "左目".into(),
            parent: Some(head),
            pos: Vec3::new(0.3, 11.3, -0.3),
            ..Default::default()
        });
        m.deform_order.push(eye);
        m.hierarchy.push(eye);
        let mut d = Document::new(s, None);
        let before = scene::pose(&d.scene, 0.);
        let keys = d.scene.actors[0].motion.bones["頭"].clone();
        let rev = d.changed.to_string();
        change(&mut d, 0, rev, Some(gaze()))?;
        let after = scene::pose(&d.scene, 0.);
        let a = &after[0];
        assert_eq!(a.joints[0], before[0].joints[0]);
        assert_ne!(a.orientations[head], before[0].orientations[head]);
        assert_ne!(a.orientations[neck], before[0].orientations[neck]);
        let aimed = a.orientations[eye] * -Vec3::Z;
        assert!(aimed.dot((Vec3::new(7., 13., -10.) - a.joints[eye]).normalize()) > 0.999);
        assert_eq!(keys, d.scene.actors[0].motion.bones["頭"]);
        d.history(false);
        assert_eq!(
            scene::pose(&d.scene, 0.)[0].orientations,
            before[0].orientations
        );
        d.history(true);
        assert_eq!(
            scene::pose(&d.scene, 0.)[0].orientations,
            after[0].orientations
        );
        Ok(())
    }

    #[test]
    fn gaze_output_camera_and_bone_reference_survive_save() -> Result<()> {
        let mut s = crate::test_scene::scene();
        let _model = crate::test_scene::ModelFile::attach(&mut s)?;
        let head = s.actors[0]
            .model
            .bones
            .iter()
            .position(|b| b.name == "頭")
            .unwrap();
        let mut d = Document::new(s, None);
        let original = scene::pose(&d.scene, 0.);
        let mut setting = Gaze {
            focus: None,
            ..gaze()
        };
        d.scene.camera[0].target = Vec3::new(10., 12., 0.);
        let rev = d.changed.to_string();
        change(&mut d, 0, rev, Some(setting.clone()))?;
        assert_ne!(
            original[0].orientations[head],
            scene::pose(&d.scene, 0.)[0].orientations[head]
        );
        setting.focus = Some(Focus::Bone {
            actor: 0,
            bone: "右手首".into(),
        });
        let rev = d.changed.to_string();
        change(&mut d, 0, rev, Some(setting.clone()))?;
        let file = std::env::temp_dir().join(format!("m3we-gaze-{}.m3we", crate::project::guid()?));
        d.save_snapshot()?.write(&file, false)?;
        let copy = Document::open(&file)?;
        std::fs::remove_file(file)?;
        assert_eq!(copy.scene.rig.gaze[&0], setting);
        let mut map = BTreeMap::from([(1, setting)]);
        detach(&mut map, 0);
        assert!(map.is_empty());
        Ok(())
    }
}
