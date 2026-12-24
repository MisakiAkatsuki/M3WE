//! World-space targets evaluated from the current frame, before aiming.
//! Bone names stay stable when a replacement model changes its bone order.
use crate::{
    motion::Scene,
    scene::{self, Joint},
};
use glam::Vec3;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum Focus {
    Point { xyz: [f32; 3] },
    Bone { actor: usize, bone: String },
    Accessory { actor: usize },
}

impl Focus {
    pub(crate) fn valid(&self, scene: &Scene) -> bool {
        match self {
            Self::Point { xyz } => xyz.iter().all(|n| n.is_finite() && n.abs() <= 1_000_000.),
            Self::Bone { actor, bone } => scene.actors.get(*actor).is_some_and(|a| {
                a.accessory.is_empty() && a.model.bones.iter().any(|b| b.name == *bone)
            }),
            Self::Accessory { actor } => scene
                .actors
                .get(*actor)
                .is_some_and(|a| !a.accessory.is_empty()),
        }
    }

    pub(crate) fn position(
        &self,
        scene: &Scene,
        frame: f32,
        mut joint: impl FnMut(usize, usize) -> Option<Joint>,
    ) -> Option<Vec3> {
        match self {
            Self::Point { xyz } => Some(Vec3::from_array(*xyz)),
            Self::Bone { actor, bone } => {
                let m = &scene.actors.get(*actor)?.model;
                let index = m.bones.iter().position(|b| b.name == *bone)?;
                Some(joint(*actor, index)?.p)
            }
            Self::Accessory { actor } => {
                let keys = &scene.actors.get(*actor)?.accessory;
                let (a, b, t) = scene::between(keys, frame, |k| k.frame)?;
                let (offset, _, _) = scene::accessory_motion(a, b, t);
                let parent = a.parent.and_then(|(i, j)| joint(i, j)).unwrap_or_default();
                Some(parent.p + parent.q * offset)
            }
        }
    }

    pub(crate) fn detach(&mut self, removed: usize) -> bool {
        let actor = match self {
            Self::Point { .. } => return true,
            Self::Bone { actor, .. } | Self::Accessory { actor } => actor,
        };
        if *actor == removed {
            return false;
        }
        if *actor > removed {
            *actor -= 1;
        }
        true
    }
}
