//! Bone roles, near-point cycling and deliberate cross-model selection.
//! Work in the same display coordinates as the projected skeleton handles.
use super::*;
use crate::edit::Document;
use glam::Vec3;

pub(crate) fn visible(d: &Document, i: usize) -> bool {
    if d.hidden_in_work_view(i) {
        return false;
    }
    let Some(a) = d.scene.actors.get(i) else {
        return false;
    };
    if a.motion.hidden_all || !a.accessory.is_empty() || a.model.bones.is_empty() {
        return false;
    }
    let n = a.motion.switches.partition_point(|s| s.frame <= d.frame);
    a.motion.switches[..n]
        .iter()
        .rev()
        .find(|k| !k.parent_only)
        .is_none_or(|k| k.visible)
}

/// PMX offsets are relative to the posed bone, not the model origin.
/// A missing destination still leaves a selectable joint.
pub(crate) fn display_tip(pose: &crate::scene::Pose, i: usize, tail: crate::model::BoneTail) -> Option<Vec3> {
    use crate::model::BoneTail;
    match tail {
        BoneTail::Joint(j) if j != i => pose.joints.get(j).copied(),
        BoneTail::Offset(v) if v != Vec3::ZERO => Some(*pose.joints.get(i)? + *pose.orientations.get(i)? * v),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hierarchy {
    Parent,
    FindChild,
    Child(usize),
    Children,
    Branch,
    Opposite,
    Both,
}

/// Never leave invisible helpers in a multi-bone transform when narrowing
/// the filter. For a lone end point use the closest controllable ancestor.
pub(crate) fn restrict_to_controls(d: &mut Document) -> anyhow::Result<()> {
    let Target::Bone(actor, active) = &d.target else { return Ok(()) };
    let Some(a) = d.scene.actors.get(*actor) else { return Ok(()) };
    let bones = &a.model.bones;
    let mut keep = d.picked_bones();
    let before = keep.len();
    for bone in bones.iter().filter(|b| b.auxiliary) {
        keep.remove(&bone.name);
    }
    if keep.len() == before { return Ok(()) }
    if keep.is_empty() {
        let mut current = bones.iter().find(|b| b.name == *active);
        while let Some(bone) = current.filter(|b| b.auxiliary) {
            current = bone.parent.and_then(|p| bones.get(p));
        }
        let Some(control) = current.or_else(|| a.model.root_bone().filter(|b| !b.auxiliary))
            .or_else(|| bones.iter().find(|b| !b.auxiliary)) else {
                anyhow::bail!(if d.english_ui { "This model has no control bones." }
                    else { "このモデルには操作用ボーンがありません" });
            };
        keep.insert(control.name.clone());
    }
    d.apply_rows(keep);
    Ok(())
}

fn bone_selection(d: &Document) -> Vec<usize> {
    let Target::Bone(actor, active) = &d.target else {
        return vec![];
    };
    let Some(model) = d.scene.actors.get(*actor).map(|a| &a.model) else {
        return vec![];
    };
    let mut names: std::collections::HashSet<_> = d
        .timeline
        .selected_rows
        .iter()
        .filter_map(|t| {
            if let Target::Bone(i, name) = t
                && i == actor
            {
                Some(name)
            } else {
                None
            }
        })
        .collect();
    names.insert(active);
    let mut ids = model
        .bones
        .iter()
        .enumerate()
        .filter(|(_, b)| names.contains(&b.name))
        .map(|(i, _)| i)
        .collect::<Vec<_>>();
    if let Some(focus) = ids.iter().position(|&i| model.bones[i].name == *active) {
        ids.swap(0, focus)
    }
    ids
}

#[derive(Default, Debug)]
pub(crate) struct SideReport {
    missing: usize,
    ambiguous: usize,
    neutral: usize,
    added: usize,
}

impl SideReport {
    fn retained(&self) -> usize {
        self.missing + self.ambiguous + self.neutral
    }
    pub(crate) fn details(&self, english: bool) -> String {
        let reasons = [
            (self.missing, "相手なし", "No counterpart"),
            (self.ambiguous, "同名が複数", "Duplicate names"),
            (self.neutral, "左右の区別なし", "No side"),
        ];
        reasons
            .into_iter()
            .filter(|(count, ..)| *count > 0)
            .map(|(count, ja, en)| format!("{} {count}", if english { en } else { ja }))
            .collect::<Vec<_>>()
            .join(if english { ", " } else { "、" })
    }
}

pub(crate) fn apply_branch(d: &mut Document, request: Hierarchy) -> anyhow::Result<SideReport> {
    use anyhow::{Context as _, ensure};
    use std::collections::{HashMap, HashSet};
    let source = bone_selection(d);
    let current = *source.first().context("モデルのボーンを選択してください")?;
    let m = &d.scene.actors[d.actor].model;
    let mut report = SideReport::default();
    let indices = match request {
        Hierarchy::FindChild | Hierarchy::Child(_) => anyhow::bail!("子ボーンを選び直してください"),
        Hierarchy::Parent => vec![
            m.bones[current]
                .parent
                .filter(|&i| i != current && i < m.bones.len())
                .context("親ボーンがありません")?,
        ],
        Hierarchy::Children | Hierarchy::Branch => {
            let mut children = vec![vec![]; m.bones.len()];
            for (i, b) in m.bones.iter().enumerate() {
                if let Some(p) = b.parent
                    && p < children.len()
                {
                    children[p].push(i)
                }
            }
            ensure!(!children[current].is_empty(), "子ボーンがありません");
            if request == Hierarchy::Children {
                std::mem::take(&mut children[current])
            } else {
                let mut ids = vec![current];
                let mut n = 0;
                let mut seen = vec![false; m.bones.len()];
                while n < ids.len() {
                    let i = ids[n];
                    n += 1;
                    ensure!(!seen[i], "ボーン階層が循環しています");
                    seen[i] = true;
                    ids.extend(&children[i]);
                }
                ids
            }
        }
        Hierarchy::Opposite | Hierarchy::Both => {
            let mut by_name = HashMap::new();
            for (i, b) in m.bones.iter().enumerate() {
                by_name
                    .entry(&b.name)
                    .and_modify(|v| *v = None)
                    .or_insert(Some(i));
            }
            let original: HashSet<_> = source.iter().copied().collect();
            let mut mapped = vec![];
            for &i in &source {
                let name = &m.bones[i].name;
                let other = crate::sheet::opposite(name);
                let opposite = match by_name.get(&other) {
                    _ if other == *name => {
                        report.neutral += 1;
                        i
                    }
                    None => {
                        report.missing += 1;
                        i
                    }
                    Some(Some(j)) if by_name.get(name) == Some(&Some(i)) => {
                        report.added += usize::from(!original.contains(j));
                        *j
                    }
                    _ => {
                        report.ambiguous += 1;
                        i
                    }
                };
                mapped.push(opposite);
            }
            let en = d.english_ui;
            ensure!(
                report.retained() < source.len(),
                "{}    {}",
                if en {
                    "No unique opposite bone"
                } else {
                    "反対側のボーンを特定できません"
                },
                report.details(en)
            );
            // Reapplying the same selection would clear the selected keyframes.
            // A pure focus change is meaningful when mirroring both sides.
            ensure!(
                report.added != 0 || request == Hierarchy::Opposite && mapped[0] != current,
                "{}",
                if en {
                    "Both sides are already selected"
                } else {
                    "対応するボーンは両側とも選択済みです"
                }
            );
            if request == Hierarchy::Both {
                [source, mapped].concat()
            } else {
                mapped
            }
        }
    };
    let targets: Vec<_> = indices
        .iter()
        .map(|&i| Target::Bone(d.actor, m.bones[i].name.clone()))
        .collect();
    let selected = targets
        .first()
        .context("選択するボーンがありません")?
        .clone();
    d.choose(selected);
    d.timeline.selected_rows = targets.into_iter().collect();
    Ok(report)
}
use glam::Quat;

fn link_for(d: &Document, index: usize) -> Option<(Quat, bool, Option<(usize, usize)>)> {
    let actor = d.scene.actors.get(d.actor)?;
    let bone = actor.model.bones.get(index)?;
    let map = crate::parenting::links(actor, d.frame as f32)?;
    let (link, local) = if let Some(link) = map.get(&(index as i32)) {
        (link, false)
    } else if bone.parent.is_none() {
        (map.get(&-1)?, true)
    } else {
        return None;
    };
    Some((link.basis, link.ground && !local, link.parent))
}

pub(crate) fn position_basis(d: &Document, rotations: &[Vec<Quat>], i: usize) -> Quat {
    let actor = &d.scene.actors[d.actor];
    let get = |slot: usize, index: usize| rotations.get(slot).and_then(|q| q.get(index)).copied();
    let parent = actor.model.bones[i]
        .parent
        .and_then(|b| get(d.actor, b))
        .unwrap_or(Quat::IDENTITY);
    let Some((basis, world, target)) = link_for(d, i) else {
        return parent;
    };
    let q = target
        .and_then(|(a, b)| get(a, b))
        .unwrap_or(Quat::IDENTITY)
        * basis;
    if world {
        q.normalize()
    } else {
        (q * parent).normalize()
    }
}

#[cfg(test)]
mod child_bone_tests {
    use super::{Hierarchy, apply_branch};
    use crate::{
        edit::Document,
        model::{Bone, Model},
        motion::{Actor, Motion},
        scene,
        track::Target,
    };

    #[test]
    fn bone_display_uses_posed_destination_or_rotated_offset() {
        use super::display_tip;
        use crate::model::BoneTail::{Joint, Offset};
        use glam::{Quat, Vec3};
        let pose = scene::Pose {
            joints: vec![Vec3::X, Vec3::Z],
            orientations: vec![Quat::from_rotation_z(std::f32::consts::FRAC_PI_2)],
            ..Default::default()
        };
        assert_eq!(display_tip(&pose, 0, Joint(1)), Some(Vec3::Z));
        let tip = display_tip(&pose, 0, Offset(Vec3::X)).unwrap();
        assert!(tip.abs_diff_eq(Vec3::X + Vec3::Y, 1e-5));
        for tail in [Joint(0), Joint(99), Offset(Vec3::ZERO), crate::model::BoneTail::None] {
            assert_eq!(display_tip(&pose, 0, tail), None);
        }
    }

    fn document(bones: Vec<Bone>) -> Document {
        let mut source = scene::blank();
        source.actors.push(Actor {
            model: Model {
                bones,
                ..Model::default()
            },
            motion: Motion::default(),
            accessory: vec![],
        });
        let mut d = Document::new(source, None);
        d.choose(Target::Bone(0, "左腕".into()));
        d
    }

    #[test]
    fn control_filter_excludes_helpers_and_follows_end_points_to_their_parent() -> anyhow::Result<()> {
        let mut d = document(vec![
            Bone { name: "左腕".into(), ..Default::default() },
            Bone { name: "右腕".into(), ..Default::default() },
            Bone { name: "左腕先".into(), parent: Some(0), auxiliary: true, ..Default::default() },
        ]);
        d.apply_rows(["左腕", "右腕", "左腕先"].map(String::from).into());
        super::restrict_to_controls(&mut d)?;
        assert_eq!(d.picked_bones(), ["左腕".to_owned(), "右腕".to_owned()].into());
        d.choose_scene_row(Target::Bone(0, "左腕先".into()));
        super::restrict_to_controls(&mut d)?;
        assert_eq!(d.picked_bones(), ["左腕".to_owned()].into());
        Ok(())
    }

    #[test]
    fn mirrored_selection_preserves_unpaired_bones_and_reports_each_reason() -> anyhow::Result<()> {
        let mut d = document(
            ["左腕", "右腕", "左足", "左肩", "右肩", "右肩", "センター"]
                .into_iter()
                .map(|name| Bone {
                    name: name.into(),
                    ..Bone::default()
                })
                .collect(),
        );
        d.timeline.selected_rows = ["左腕", "左足", "左肩", "センター"]
            .into_iter()
            .map(|name| Target::Bone(0, name.into()))
            .collect();
        let report = apply_branch(&mut d, Hierarchy::Both)?;
        assert_eq!(
            (
                report.added,
                report.missing,
                report.ambiguous,
                report.neutral
            ),
            (1, 1, 1, 1)
        );
        let selected = d.timeline.selected_rows.clone();
        assert_eq!(selected.len(), 5);
        assert!(apply_branch(&mut d, Hierarchy::Both).is_err());
        assert_eq!(d.timeline.selected_rows, selected);
        apply_branch(&mut d, Hierarchy::Opposite)?;
        assert_eq!(d.target, Target::Bone(0, "右腕".into()));
        assert_eq!(d.timeline.selected_rows, selected);
        Ok(())
    }
}
