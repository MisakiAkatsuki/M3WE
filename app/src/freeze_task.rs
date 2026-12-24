//! Calculate a physics bake on a copy of the animation data. A cancelled,
//! stale or failed result must never replace the currently displayed bake.
use crate::{
    model::{Model, Morph},
    motion::{Actor, Motion, Scene},
    scene,
};

/// No vertices, textures, material morphs or renderer allocations are needed
/// for FK, IK, bone morphs, external parenting, impulses and body collisions.
pub(crate) fn animation(s: &Scene) -> Scene {
    let mut copy = scene::blank();
    copy.end = s.end;
    copy.wind.clone_from(&s.wind);
    copy.calculation_order.clone_from(&s.calculation_order);
    copy.actors = s
        .actors
        .iter()
        .map(|a| {
            let m = &a.model;
            Actor {
                model: Model {
                    actor_guid: m.actor_guid.clone(),
                    pmx: m.pmx,
                    hierarchy: m.hierarchy.clone(),
                    deform_order: m.deform_order.clone(),
                    morph_order: m.morph_order.clone(),
                    has_bone_morphs: m.has_bone_morphs,
                    bones: m.bones.clone(),
                    morphs: m
                        .morphs
                        .iter()
                        .map(|v| Morph {
                            name: v.name.clone(),
                            kind: v.kind,
                            members: v.members.clone(),
                            bone_offsets: v.bone_offsets.clone(),
                            ..Default::default()
                        })
                        .collect(),
                    iks: m.iks.clone(),
                    impulses: m.impulses.clone(),
                    bodies: m.bodies.clone(),
                    root_sections: m.root_sections.clone(),
                    limb_surfaces: m.limb_surfaces.clone(),
                    joints: m.joints.clone(),
                    ..Default::default()
                },
                motion: Motion {
                    bones: a.motion.bones.clone(),
                    faces: a.motion.faces.clone(),
                    switches: a.motion.switches.clone(),
                    physics_off: a.motion.physics_off.clone(),
                    corrections: a.motion.corrections.clone(),
                    ..Default::default()
                },
                accessory: a.accessory.clone(),
            }
        })
        .collect();
    copy
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Body, Bone, Vertex};
    use crate::motion::{BoneKey, FaceKey};
    use glam::{Quat, Vec3};
    #[test]
    fn independent_bake_range_preserves_playback_and_edit_history() -> Result<()> {
        let mut d = crate::edit::Document::new(scene::blank(), None);
        d.start = 15;
        d.last = 40;
        let version = d.version;
        assert_eq!(d.bake_interval_checked()?, (15, 40));
        d.set_bake_frame(true, 62.)?;
        assert!(d.bake_interval_checked().is_err());
        d.set_bake_frame(false, 90.)?;
        assert_eq!(d.bake_interval_checked()?, (62, 90));
        assert!(d.set_bake_frame(false, 900.).is_err());
        assert!(d.set_bake_frame(true, 10.4).is_err());
        assert_eq!(d.bake_interval_checked()?, (62, 90));
        assert_eq!((d.start, d.last), (15, 40));
        assert_eq!(d.version, version);
        assert!(d.undo.is_empty());
        Ok(())
    }
    #[test]
    fn animation_only_bake_matches_full_scene() -> Result<()> {
        let mut s = scene::blank();
        let point = Vec3::Y * 6.;
        let model = Model {
            pmx: true,
            has_bone_morphs: true,
            bones: vec![Bone {
                name: "髪".into(),
                pos: point,
                ..Default::default()
            }],
            bodies: vec![Body {
                mode: 1,
                bone: Some(0),
                size: Vec3::splat(0.1),
                mass: 1.,
                position: point,
                ..Default::default()
            }],
            hierarchy: vec![0],
            deform_order: vec![0],
            vertices: vec![Vertex::default()],
            morphs: vec![Morph {
                name: "揺れ".into(),
                kind: 2,
                bone_offsets: vec![(0, Vec3::X, Quat::IDENTITY)],
                offsets: vec![(0, Vec3::Z)],
                ..Default::default()
            }],
            ..Default::default()
        };
        let mut motion = Motion::default();
        motion.faces.insert(
            "揺れ".into(),
            vec![FaceKey {
                value: 0.75,
                ..Default::default()
            }],
        );
        motion.bones.insert(
            "髪".into(),
            vec![BoneKey {
                pos: Vec3::Z,
                ..Default::default()
            }],
        );
        s.actors.push(Actor {
            model,
            motion,
            accessory: vec![],
        });
        let input = animation(&s);
        assert!(
            input.actors[0].model.vertices.is_empty()
                && input.actors[0].model.morphs[0].offsets.is_empty()
        );
        let mut original = Cache::default();
        original.freeze(&s, 2, 8, 0, &Default::default())?;
        let mut worker = Cache::default();
        worker.freeze_progress(&input, 2, 8, 0, &Default::default(), |_| true)?;
        assert_eq!(worker, original);
        Ok(())
    }
}

#[cfg(test)] use anyhow::Result;
#[cfg(test)] use crate::physics::Cache;
