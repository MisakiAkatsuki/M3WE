//! Current local transforms only. The timeline's key clipboard is independent.
use crate::{edit::Document, motion::BoneKey, scene, track::Target};
use anyhow::{Context, Result, ensure};
use glam::{Quat, Vec3};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
};

pub(crate) struct Clipboard {
    tab: u64,
    actor: usize,
    model: PathBuf,
    bones: Vec<Transform>,
}

pub(crate) struct Transform {
    pub slot: usize,
    pub name: String,
    pub pos: Vec3,
    pub rot: Quat,
}

impl Transform {
    fn key(&self, frame: u32) -> BoneKey {
        BoneKey {
            frame,
            pos: self.pos,
            rot: self.rot,
            curves: [scene::LINE; 4],
            ..Default::default()
        }
    }
}

impl Clipboard {
    pub(crate) fn capture(d: &Document) -> Result<Self> {
        let names = d.pose_selection();
        ensure!(
            !names.is_empty(),
            "{}",
            if d.english_ui {
                "Select bones to copy."
            } else {
                "コピーするボーンを選択してください"
            }
        );
        let a = d.scene.actors.get(d.actor).context(if d.english_ui {
            "Select a model."
        } else {
            "モデルを選択してください"
        })?;
        let slots = a
            .model
            .bones
            .iter()
            .enumerate()
            .map(|(i, b)| (b.name.as_str(), i))
            .collect::<HashMap<_, _>>();
        let mut bones = Vec::with_capacity(names.len());
        for name in names {
            let &slot = slots.get(name.as_str()).context(if d.english_ui {
                "The source bone is missing."
            } else {
                "コピー元のボーンがありません"
            })?;
            let draft = d
                .draft
                .changes
                .get(&(d.actor, name.clone()))
                .filter(|k| d.frame == d.draft.frame && k.frame == d.frame);
            let (pos, rot) = if let Some(k) = draft {
                (k.pos, k.rot)
            } else {
                let keys = a
                    .motion
                    .bones
                    .get(&name)
                    .map(Vec::as_slice)
                    .unwrap_or_default();
                match keys.binary_search_by_key(&d.frame, |k| k.frame) {
                    Ok(i) => (keys[i].pos, keys[i].rot),
                    Err(_) => crate::parenting::bone_sample(a, slot, keys, d.frame as f32),
                }
            };
            ensure!(
                pos.is_finite() && rot.is_finite(),
                "{}",
                if d.english_ui {
                    format!("Cannot read the pose of {name}.")
                } else {
                    format!("「{name}」の姿勢を取得できません")
                }
            );
            bones.push(Transform {
                slot,
                name: a.model.bone_source(slot).into(),
                pos,
                rot,
            });
        }
        Ok(Self {
            tab: d.mcp_id,
            actor: d.actor,
            model: a.model.path.clone(),
            bones,
        })
    }
    // Validate every target before changing selection, history or a pending pose.
    // A duplicate name is safe only when its original slot is still available.
    pub(crate) fn resolve(&self, d: &Document, mirror: bool) -> Result<Vec<Transform>> {
        if d.draft.manual && d.draft.frame != d.frame && d.draft_count() > 0 {
            anyhow::bail!(
                "{}",
                if d.english_ui {
                    format!(
                        "Register or discard the pending edits at frame {} first.",
                        d.draft.frame
                    )
                } else {
                    format!(
                        "{} F の未登録の編集を登録または破棄してから貼り付けてください",
                        d.draft.frame
                    )
                }
            );
        }
        let a = d
            .scene
            .actors
            .get(d.actor)
            .filter(|a| a.accessory.is_empty())
            .context(if d.english_ui {
                "Select a destination model."
            } else {
                "貼り付け先のモデルを選択してください"
            })?;
        let model = &a.model;
        let original = self.tab == d.mcp_id && self.actor == d.actor && self.model == model.path;
        let mut lookup = HashMap::with_capacity(model.bones.len());
        for i in 0..model.bones.len() {
            lookup
                .entry(model.bone_source(i))
                .and_modify(|slot| *slot = None)
                .or_insert(Some(i));
        }
        let mut used = HashSet::new();
        let mut resolved = Vec::with_capacity(self.bones.len());
        for b in &self.bones {
            let name = if mirror {
                crate::sheet::opposite(&b.name)
            } else {
                b.name.clone()
            };
            let index = if original
                && b.name == name
                && b.slot < model.bones.len()
                && model.bone_source(b.slot) == name
            {
                Some(b.slot)
            } else {
                lookup.get(name.as_str()).copied().flatten()
            };
            let slot = index.filter(|&i| used.insert(i)).with_context(|| {
                if d.english_ui {
                    format!("Cannot identify a unique bone named {name}. No pose was pasted.")
                } else {
                    format!(
                        "「{name}」の対象を1本に特定できないため、ポーズの貼り付けを中止しました"
                    )
                }
            })?;
            let (mut pos, mut rot) = (b.pos, b.rot);
            if mirror {
                pos.x = -pos.x;
                rot.y = -rot.y;
                rot.z = -rot.z;
            }
            resolved.push(Transform {
                slot,
                name: model.bones[slot].name.clone(),
                pos,
                rot,
            });
        }
        Ok(resolved)
    }
}

// A cut to a different parent holds the pose on each side of the switch.
// No interpolated segment exists there to split.
fn insertion_mode(d: &Document, t: &Transform) -> crate::track::Insertion {
    use crate::track::Insertion;
    let mode = d.timeline.bone_insertion;
    let actor = &d.scene.actors[d.actor];
    if mode != Insertion::Split || actor.motion.switches.is_empty() {
        return mode;
    }
    let Some(keys) = actor.motion.bones.get(&t.name) else { return mode };
    let Err(i) = keys.binary_search_by_key(&d.frame, |key| key.frame) else { return mode };
    if i == 0 || i == keys.len() {
        return mode;
    }
    let (start, end) = (keys[i - 1].frame, keys[i].frame);
    let parent = |link: &crate::motion::ParentLink| {
        (link.ground || link.parent.is_some()).then_some((link.ground, link.parent))
    };
    let slot = t.slot as i32;
    let current = crate::parenting::links(actor, start as f32)
        .and_then(|links| links.get(&slot))
        .and_then(parent);
    let switches = &actor.motion.switches;
    let first = switches.partition_point(|key| key.frame <= start);
    let held = switches[first..].iter().take_while(|key| key.frame <= end).any(|key| {
        key.parents.as_ref().is_some_and(|links| links.get(&slot).and_then(parent) != current)
    });
    if held { Insertion::Linear } else { mode }
}

// Both a pasted pose and a shelf blend replace only their resolved bones.
// Other pending edits, including expressions, stay independent.
pub(crate) fn apply(d: &mut Document, transforms: Vec<Transform>) {
    if transforms.is_empty() { return; }
    let actor = d.actor;
    let frame = d.frame;
    let rows = transforms
        .iter()
        .map(|t| Target::Bone(actor, t.name.clone()))
        .collect::<std::collections::BTreeSet<_>>();
    if !rows.contains(&d.target) {
        d.choose(Target::Bone(actor, transforms[0].name.clone()));
    }
    d.timeline.selected_rows = rows;
    d.timeline.clear_key_pick();
    d.sel.clear();
    if d.draft.manual {
        d.draft.frame = frame;
        for t in transforms {
            let key = d
                .draft
                .changes
                .entry((actor, t.name.clone()))
                .or_insert_with(|| {
                    d.scene.actors[actor]
                        .motion
                        .bones
                        .get(&t.name)
                        .and_then(|keys| {
                            keys.binary_search_by_key(&frame, |k| k.frame)
                                .ok()
                                .map(|i| keys[i].clone())
                        })
                        .unwrap_or_else(|| t.key(frame))
                });
            key.pos = t.pos;
            key.rot = t.rot;
        }
        d.version += 1;
    } else {
        let mut before = d.snapshot();
        for t in transforms {
            let target = Target::Bone(actor, t.name.clone());
            if target != d.target {
                before.remember(&d.scene, target.clone(), target.read(&d.scene));
            }
            // A pose supplies the transform only. The destination owns its
            // curves and the user's insertion mode for a new key.
            let mode = insertion_mode(d, &t);
            let keys = d.scene.actors[actor]
                .motion
                .bones
                .entry(t.name.clone())
                .or_default();
            match keys.binary_search_by_key(&frame, |k| k.frame) {
                Ok(i) => {
                    keys[i].pos = t.pos;
                    keys[i].rot = t.rot;
                }
                Err(i) => {
                    use crate::track::{Insertion, Keys};
                    // Automatic tangents depend on all three pasted position
                    // channels. Compute them once, after setting Y and Z.
                    if mode == Insertion::Automatic {
                        keys.insert(i, t.key(frame));
                    }
                    let mut lane = Keys::Bone(std::mem::take(keys));
                    lane.put_mode(frame, 0, t.pos.x, mode);
                    let Keys::Bone(mut inserted) = lane else { unreachable!() };
                    if let Some(key) = inserted.get_mut(i).filter(|key| key.frame == frame) {
                        key.pos = t.pos;
                        key.rot = t.rot;
                    }
                    *keys = inserted;
                }
            }
        }
        d.select_pose_keys(d.timeline.selected_rows.clone());
        d.commit(before);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        model::{Bone, Model},
        motion::Actor,
    };

    fn document(names: &[&str]) -> Document {
        let mut model = Model {
            bones: names
                .iter()
                .map(|name| Bone {
                    name: (*name).into(),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        model.distinguish_channels();
        let mut scene = scene::blank();
        scene.end = 40;
        scene.actors.push(Actor {
            model,
            motion: Default::default(),
            accessory: vec![],
        });
        let mut d = Document::new(scene, None);
        d.frame = 10;
        d.choose(Target::Bone(0, names[0].into()));
        d.timeline.selected_rows = names.iter().map(|n| Target::Bone(0, (*n).into())).collect();
        d
    }

    fn key(frame: u32, x: f32) -> BoneKey {
        BoneKey {
            frame,
            pos: Vec3::new(x, 2., 3.),
            rot: Quat::IDENTITY,
            curves: [scene::LINE; 4],
            ..Default::default()
        }
    }

    #[test]
    fn pose_paste_splits_incoming_curves_except_across_parent_switches() -> Result<()> {
        use crate::motion::{ParentLink, SwitchKey};
        use std::collections::BTreeMap;
        let names = ["腕", "ひじ"];
        let mut src = document(&names);
        let mut d = document(&names);
        d.timeline.mode = crate::sheet::Mode::Overview;
        d.draft.manual = false;
        let mut after = key(20, 8.);
        after.curves[0] = [20, 70, 110, 112];
        for name in names {
            src.scene.actors[0].motion.bones.insert(name.into(), vec![key(10, 4.)]);
            d.scene.actors[0].motion.bones.insert(name.into(), vec![key(0, 1.), after.clone()]);
        }
        d.scene.actors[0].motion.switches.push(SwitchKey {
            frame: 6,
            parent_only: true,
            parents: Some(BTreeMap::from([(
                1,
                ParentLink { ground: true, ..Default::default() },
            )])),
            ..Default::default()
        });
        let original = d.scene.actors[0].motion.bones.clone();
        let clipboard = Clipboard::capture(&src)?;
        let targets = clipboard.resolve(&d, false)?;
        apply(&mut d, targets);
        let (first, second) = crate::track::split_bezier(after.curves[0], 0.5);
        let keys = &d.scene.actors[0].motion.bones;
        assert_eq!(keys["腕"][1].curves[0], first);
        assert_eq!(keys["腕"][2].curves[0], second);
        assert_eq!(keys["ひじ"][1], key(10, 4.));
        assert_eq!(keys["ひじ"][2], after);
        assert_eq!(d.timeline.group.len(), 2);
        assert!(d.timeline.group.values().all(|frames| frames.iter().copied().eq([10])));
        assert_eq!(d.undo.len(), 1);
        d.history(false);
        assert_eq!(d.scene.actors[0].motion.bones, original);
        Ok(())
    }

    #[test]
    fn mirror_draft_and_interpolated_pose_in_one_undo() -> Result<()> {
        let mut source = document(&["右腕", "右ひじ"]);
        source.draft.manual = true;
        source.draft.frame = 10;
        let mut pending = key(10, 3.);
        pending.rot = scene::rotate(Vec3::new(0.2, 0.4, 0.6));
        source
            .draft
            .changes
            .insert((0, "右腕".into()), pending.clone());
        source.scene.actors[0]
            .motion
            .bones
            .insert("右ひじ".into(), vec![key(0, 1.), key(20, 5.)]);
        let clip = Clipboard::capture(&source)?;
        let mut d = document(&["左腕", "左ひじ"]);
        d.draft.manual = false;
        d.timeline.bone_insertion = crate::track::Insertion::Linear;
        let motion = &mut d.scene.actors[0].motion;
        let mut existing = key(10, 8.);
        existing.curves[2] = [5, 90, 70, 99];
        motion.bones.insert("左腕".into(), vec![existing.clone()]);
        motion.physics_off.insert("左腕".into(), vec![10]);
        let mut after = key(20, 8.);
        after.curves[0] = [20, 70, 110, 112];
        motion
            .bones
            .insert("左ひじ".into(), vec![key(0, 2.), after.clone()]);
        let original = motion.bones.clone();
        let targets = clip.resolve(&d, true)?;
        apply(&mut d, targets);
        assert_eq!(d.pose_selection(), ["左腕", "左ひじ"]);
        let motion = &d.scene.actors[0].motion;
        let arm = &motion.bones["左腕"][0];
        assert_eq!(arm.pos, Vec3::new(-3., 2., 3.));
        pending.rot.y = -pending.rot.y;
        pending.rot.z = -pending.rot.z;
        assert_eq!(arm.rot, pending.rot);
        assert_eq!(arm.curves, existing.curves);
        assert_eq!(motion.physics_off["左腕"], [10]);
        let elbow = &motion.bones["左ひじ"];
        assert_eq!(elbow[0], key(0, 2.));
        assert!((elbow[1].pos.x + 3.).abs() < 0.001);
        assert_eq!(elbow[2], after);
        assert_eq!(d.undo.len(), 1);
        d.history(false);
        assert_eq!(d.scene.actors[0].motion.bones, original);
        Ok(())
    }

    #[test]
    fn manual_paste_keeps_other_drafts_and_records_on_enter() -> Result<()> {
        let mut d = document(&["腕.L", "腕.R"]);
        d.timeline.selected_rows.clear();
        d.scene.actors[0]
            .motion
            .bones
            .insert("腕.L".into(), vec![key(10, 4.)]);
        let clip = Clipboard::capture(&d)?;
        d.frame = 20;
        d.draft.manual = true;
        d.draft.frame = 20;
        let other = (0, "腕.L".into());
        d.draft.changes.insert(other.clone(), key(20, 9.));
        d.frame = 21;
        assert!(clip.resolve(&d, true).is_err());
        assert_eq!(d.draft.changes[&other], key(20, 9.));
        d.frame = 20;
        let targets = clip.resolve(&d, true)?;
        apply(&mut d, targets);
        assert_eq!(d.pose_selection(), ["腕.R"]);
        assert_eq!(d.draft.changes[&other], key(20, 9.));
        assert_eq!(d.draft.changes[&(0, "腕.R".into())], key(20, -4.));
        assert!(!d.scene.actors[0].motion.bones.contains_key("腕.R"));
        assert!(d.undo.is_empty());
        d.record_pose();
        assert_eq!(d.scene.actors[0].motion.bones["腕.R"], [key(20, -4.)]);
        Ok(())
    }

    #[test]
    fn duplicate_bone_requires_original_slot_and_missing_bone_cancels_batch() -> Result<()> {
        let mut d = document(&["腕", "腕", "頭"]);
        let name = d.scene.actors[0].model.bones[1].name.clone();
        d.choose(Target::Bone(0, name.clone()));
        d.timeline.selected_rows = [d.target.clone(), Target::Bone(0, "頭".into())]
            .into_iter()
            .collect();
        d.scene.actors[0]
            .motion
            .bones
            .insert(name.clone(), vec![key(10, 7.)]);
        let clip = Clipboard::capture(&d)?;
        let mut other = document(&["腕", "腕", "頭"]);
        assert!(clip.resolve(&other, false).is_err());
        other = document(&["腕"]);
        assert!(clip.resolve(&other, false).is_err());
        assert!(other.undo.is_empty() && other.scene.actors[0].motion.bones.is_empty());
        d.frame = 20;
        d.draft.manual = false;
        let targets = clip.resolve(&d, false)?;
        apply(&mut d, targets);
        assert_eq!(d.scene.actors[0].motion.bones[&name][1], key(20, 7.));
        assert!(!d.scene.actors[0].motion.bones.contains_key("腕"));
        Ok(())
    }
}
