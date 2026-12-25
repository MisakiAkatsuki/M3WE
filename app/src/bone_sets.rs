use super::{PathBuf,Target};
use anyhow::{Context as _, Result, ensure};
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

struct SetEdit {
    actor: usize,
    model: PathBuf,
    before: Vec<Set>,
}

struct NumberTarget {
    actor: usize,
    frame: u32,
    names: BTreeSet<String>,
    original: [Option<f32>; 6],
}

#[derive(Default)]
pub struct Bank {
    pub(crate) resume_draft_navigation: bool,
    pub name: String,
    name_owner: Option<(usize, PathBuf)>,
    pub pose: [String; 6],
    pose_target: Option<NumberTarget>,
    pub camera: [String; 8],
    pub camera_original: [f32; 8],
    pub camera_frame: Option<u32>,
    sets: Vec<Set>,
    edits: Vec<SetEdit>,
}
impl Bank {
    // The bank belongs to one tab. Only the active model's rows are restored,
    // including their order and focus, without rewinding any pose or key edits.
    fn remember(&mut self, actor: usize, model: &Path) {
        if self.edits.len() == 80 {
            self.edits.remove(0);
        }
        self.edits.push(SetEdit {
            actor,
            model: model.to_owned(),
            before: self
                .sets
                .iter()
                .filter(|s| s.actor == actor && s.model == model)
                .cloned()
                .collect(),
        });
    }

    fn last_edit(&self, actor: usize, model: &Path) -> Option<usize> {
        self.edits
            .iter()
            .rposition(|e| e.actor == actor && e.model == model)
    }

    fn undo_edit(&mut self, actor: usize, model: &Path) -> bool {
        let Some(index) = self.last_edit(actor, model) else {
            return false;
        };
        let edit = self.edits.remove(index);
        self.sets.retain(|s| s.actor != actor || s.model != model);
        let focus = edit.before.iter().position(|s| s.selected);
        let start = self.sets.len();
        self.sets.extend(edit.before);
        if let Some(row) = focus {
            self.select(start + row);
        } else {
            self.name_owner = None;
            self.name.clear();
        }
        true
    }

    fn select(&mut self, index: usize) {
        let set = &self.sets[index];
        let actor = set.actor;
        let model = set.model.clone();
        self.name.clone_from(&set.label);
        for (i, item) in self.sets.iter_mut().enumerate() {
            if item.actor == actor && item.model == model {
                item.selected = i == index;
            }
        }
        self.name_owner = Some((actor, model));
    }
    pub(crate) fn detach_actor(&mut self, i: usize) {
        self.edits.retain_mut(|edit| {
            if edit.actor == i {
                return false;
            }
            if edit.actor > i {
                edit.actor -= 1;
                for set in &mut edit.before {
                    set.actor = edit.actor;
                }
            }
            true
        });
        if let Some((owner, _)) = self.name_owner.as_mut() {
            if *owner == i {
                self.name_owner = None;
                self.name.clear();
            } else if *owner > i {
                *owner -= 1;
            }
        }
        self.sets.retain_mut(|s| {
            if s.actor == i {
                return false;
            }
            if s.actor > i {
                s.actor -= 1;
            }
            true
        });
    }
}
#[derive(Clone)]
struct Set {
    actor: usize,
    model: PathBuf,
    selected: bool,
    label: String,
    // The first member is the active bone. Appends keep the existing order.
    members: Arc<Vec<String>>,
}

/// One model instance owns each set. Keep the active bone first and never
/// persist an absolute source path or the per-tab set edit history.
#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct SavedSet {
    actor: usize,
    label: String,
    members: Vec<String>,
    #[serde(default)]
    selected: bool,
}

impl Bank {
    pub(crate) fn snapshot(&self, scene: &crate::motion::Scene) -> Vec<SavedSet> {
        self.sets.iter().filter_map(|s| {
            let actor = scene.actors.get(s.actor)?;
            (actor.model.path == s.model).then(|| SavedSet {
                actor: s.actor,
                label: s.label.clone(),
                members: s.members.as_ref().clone(),
                selected: s.selected,
            })
        }).collect()
    }

    pub(crate) fn restore(&mut self, scene: &crate::motion::Scene, sets: Vec<SavedSet>) -> usize {
        use std::collections::HashMap;
        let mut names = HashMap::new();
        let mut labels = BTreeSet::new();
        let mut selected = BTreeSet::new();
        let mut skipped = 0;
        for SavedSet { actor, label, members, selected: current } in sets {
            let Some(model) = scene.actors.get(actor).map(|a| &a.model) else {
                skipped += 1;
                continue;
            };
            let valid = names.entry(actor).or_insert_with(|| {
                let mut unique = HashMap::new();
                for b in &model.bones {
                    unique.entry(b.name.as_str()).and_modify(|v| *v = false).or_insert(true);
                }
                unique
            });
            let mut seen = BTreeSet::new();
            if label.trim().is_empty() || members.is_empty() ||
                !members.iter().all(|n| valid.get(n.as_str()) == Some(&true) && seen.insert(n)) ||
                !labels.insert((actor, label.to_lowercase()))
            {
                skipped += 1;
                continue;
            }
            self.sets.push(Set {
                actor,
                model: model.path.clone(),
                selected: current && selected.insert(actor),
                label,
                members: Arc::new(members),
            });
        }
        skipped
    }
}

// WPF shows the saved focus and up to seven other bones. Limit the work
// before looking up translated model names, even for a whole-rig selection.
fn preview_labels<'a>(
    model: &'a crate::model::Model,
    members: &'a [String],
    english_names: bool,
) -> impl ExactSizeIterator<Item = &'a str> {
    members.iter().take(8).map(move |name| model.bone_label(name, english_names))
}

fn combine_members(base: &[String], other: &[String], add: bool) -> Vec<String> {
    if add {
        let existing = base.iter().collect::<BTreeSet<_>>();
        let mut result = base.to_vec();
        result.extend(other.iter().filter(|n| !existing.contains(*n)).cloned());
        result
    } else {
        let excluded = other.iter().collect::<BTreeSet<_>>();
        base.iter()
            .filter(|n| !excluded.contains(*n))
            .cloned()
            .collect()
    }
}
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    New,
    Focus(usize),
    Update(usize, bool),
    Use(usize, i32),
    Rename(usize),
    Remove(usize),
    UndoEdit,
    Select(Target),
    Draft,
    Zero(u8),
    ApplyNumbers,
    ClearNumbers,
}
impl crate::edit::Document {
    fn selected_set(&self) -> Option<usize> {
        let model = &self.scene.actors.get(self.actor)?.model.path;
        self.sets
            .sets
            .iter()
            .position(|s| s.actor == self.actor && &s.model == model && s.selected)
    }
    pub(crate) fn set_name_action(&self, control: bool) -> Action {
        if !control && let Some(i) = self.selected_set() {
            return Action::Rename(i);
        }
        Action::New
    }
    pub(crate) fn set_name_text(&self) -> &str {
        if self.sets.name_owner.as_ref().is_some_and(|(i, path)| {
            self.actor == *i
                && self
                    .scene
                    .actors
                    .get(*i)
                    .is_some_and(|a| a.model.path == *path)
        }) {
            &self.sets.name
        } else if let Some(i) = self.selected_set() {
            &self.sets.sets[i].label
        } else if let Target::Bone(i, name) = &self.target
            && *i == self.actor
        {
            name
        } else {
            ""
        }
    }
    pub(crate) fn begin_set_name(&mut self) {
        self.sets.name = self.set_name_text().to_owned();
        self.sets.name_owner = self
            .scene
            .actors
            .get(self.actor)
            .map(|a| (self.actor, a.model.path.clone()));
    }
    pub(crate) fn picked_bones(&self) -> BTreeSet<String> {
        if let Target::Bone(i, name) = &self.target
            && *i == self.actor && !self.timeline.selected_rows.contains(&self.target) {
            return [name.clone()].into();
        }
        let mut rows = self
            .timeline
            .selected_rows
            .iter()
            .filter_map(|t| {
                if let Target::Bone(i, n) = t
                    && *i == self.actor
                {
                    Some(n.clone())
                } else {
                    None
                }
            })
            .collect::<BTreeSet<_>>();
        if rows.is_empty()
            && let Target::Bone(i, n) = &self.target
            && *i == self.actor
        {
            rows.insert(n.clone());
        }
        rows
    }
    pub(crate) fn all_movable(&self, picked: &BTreeSet<String>) -> bool {
        self.scene.actors.get(self.actor).is_some_and(|actor| {
            actor.model.bones.iter()
                .filter(|b| b.movable && picked.contains(&b.name))
                .count() == picked.len()
        })
    }
    fn numbers_match(&self, names: &BTreeSet<String>) -> bool {
        self.sets.pose_target.as_ref().is_some_and(|t|
            t.actor == self.actor && t.frame == self.frame && &t.names == names)
    }

    pub(crate) fn begin_bone_numbers(&mut self, refresh: bool) {
        let names = self.picked_bones();
        if !refresh && self.numbers_match(&names) {
            return;
        }
        // Gather once on entry. Showing the editor during playback must not
        // sample every selected track again at each redraw.
        let mut original = [None; 6];
        let model = self.scene.actors.get(self.actor);
        for (index, name) in names.iter().enumerate() {
            let draft = self.has_drafts().then(|| self.draft.changes.get(&(self.actor, name.clone()))).flatten();
            let (p, q) = draft.map(|k| (k.pos, k.rot)).unwrap_or_else(|| {
                let keys = model.and_then(|a| a.motion.bones.get(name))
                    .map(Vec::as_slice).unwrap_or_default();
                crate::scene::bone(keys, self.frame as f32)
            });
            let r = crate::scene::angles(q);
            let pose = [p.x, p.y, p.z, r.x.to_degrees(), r.y.to_degrees(), r.z.to_degrees()];
            for (value, current) in original.iter_mut().zip(pose) {
                if index == 0 {
                    *value = Some(current);
                } else if *value != Some(current) {
                    *value = None;
                }
            }
        }
        self.sets.pose = original.map(|v| v.map(|n| n.to_string()).unwrap_or_default());
        self.sets.pose_target = Some(NumberTarget { actor: self.actor, frame: self.frame, names, original });
    }

    pub(crate) fn bone_number_text(&self, axis: usize) -> &str {
        let Some(target) = &self.sets.pose_target else { return "" };
        if target.frame != self.frame || target.actor != self.actor {
            return "";
        }
        if let Target::Bone(actor, name) = &self.target
            && *actor == self.actor && !self.timeline.selected_rows.contains(&self.target) {
            return if target.names.len() == 1 && target.names.contains(name) {
                &self.sets.pose[axis]
            } else { "" };
        }
        let mut rows = self.timeline.selected_rows.iter().filter_map(|row| match row {
            Target::Bone(actor, name) if *actor == self.actor => Some(name),
            _ => None,
        }).peekable();
        let same = if rows.peek().is_some() {
            rows.eq(target.names.iter())
        } else {
            matches!(&self.target, Target::Bone(actor, name)
                if *actor == self.actor && target.names.len() == 1 && target.names.contains(name))
        };
        if !same {
            return "";
        }
        &self.sets.pose[axis]
    }

    fn apply_pose_numbers(&mut self, picked: &BTreeSet<String>) -> Result<usize> {
        ensure!(self.numbers_match(picked), "{}", if self.english_ui {
            "The frame or bone selection changed. Reopen numeric entry."
        } else { "フレームまたは選択ボーンが変わりました。数値入力を開き直してください" });
        let Some(owner) = self.sets.pose_target.as_ref() else { return Ok(0) };
        let movable = self.all_movable(picked);
        let mut values = [None; 6];
        for (i, text) in self.sets.pose.iter().enumerate() {
            if (i < 3 && !movable) || text.trim().is_empty() {
                continue;
            }
            let value = text.trim().parse::<f32>().ok()
                .filter(|v| v.is_finite() && v.abs() <= 100_000.)
                .with_context(|| {
                    let label = match (i < 3, self.english_ui) {
                        (true, true) => "Position", (false, true) => "Rotation",
                        (true, false) => "移動", (false, false) => "回転",
                    };
                    format!("{label} {}   −100000 … 100000", ["X", "Y", "Z"][i % 3])
                })?;
            if owner.original[i] != Some(value) {
                values[i] = Some(value);
            }
        }
        if values.iter().all(Option::is_none) {
            return Ok(0);
        }
        let changed = self.apply_bone_values(picked, values);
        self.begin_bone_numbers(true);
        Ok(changed)
    }
    fn ordered_bones(&self, picked: &BTreeSet<String>) -> Result<Vec<String>> {
        let actor = self
            .scene
            .actors
            .get(self.actor)
            .context("モデルを選択してください")?;
        let mut remaining = picked.iter().collect::<BTreeSet<_>>();
        let mut ordered = Vec::with_capacity(picked.len());
        for bone in &actor.model.bones {
            if picked.contains(&bone.name) {
                ensure!(remaining.remove(&bone.name), "同名のボーンを区別できません");
                ordered.push(bone.name.clone());
            }
        }
        ensure!(remaining.is_empty(), "選択中のボーンが見つかりません");
        if let Target::Bone(i, name) = &self.target
            && *i == self.actor
            && let Some(at) = ordered.iter().position(|n| n == name)
        {
            ordered[..=at].rotate_right(1);
        }
        Ok(ordered)
    }
    fn recall_bones(&mut self, i: usize, op: i32, picked: &BTreeSet<String>) -> Result<usize> {
        let members = &self.sets.sets[i].members;
        let ordered = if op == 0 {
            members.as_ref().clone()
        } else {
            combine_members(&self.ordered_bones(picked)?, members, op == 1)
        };
        let first = ordered
            .first()
            .context("操作するボーンを1本以上残してください")?;
        let focus = Target::Bone(self.actor, first.clone());
        let count = ordered.len();
        self.sets.select(i);
        if self.target != focus {
            self.choose(focus);
        }
        self.apply_rows(ordered.into_iter().collect());
        Ok(count)
    }
    pub(crate) fn apply_rows(&mut self, rows: BTreeSet<String>) {
        let selected: BTreeSet<_> = rows
            .into_iter()
            .map(|n| Target::Bone(self.actor, n))
            .collect();
        if !selected.contains(&self.target)
            && let Some(t) = selected.first().cloned()
        {
            self.choose(t)
        }
        // A focus change may leave a display frame and clear its prior selection.
        self.timeline.selected_rows = selected;
    }
}
impl crate::edit::Document {
    pub(crate) fn bone_set_rows(&self)->Vec<(usize,&str,usize,bool)>{
        let Some(a)=self.scene.actors.get(self.actor) else{return vec![]};
        self.sets.sets.iter().enumerate().filter(|(_,s)|s.actor==self.actor&&s.model==a.model.path)
            .map(|(i,s)|(i,s.label.as_str(),s.members.len(),s.selected)).collect()
    }
    pub(crate) fn edit_bone_set(&mut self, action: Action) -> Result<String> {
        use self::Action::*;
        let d = self;
        let mut message = String::new();
        let actor = d.actor;
        let mut picked = d.picked_bones();
        let model = d
            .scene
            .actors
            .get(actor)
            .context("モデルを選択してください")?
            .model
            .path
            .clone();
        let at = match action {
            Focus(i) | Rename(i) | Remove(i) | Update(i, _) | Use(i, _) => Some(i),
            _ => None,
        };
        if let Some(i) = at {
            ensure!(
                d.sets
                    .sets
                    .get(i)
                    .is_some_and(|s| s.model == model && s.actor == actor),
                "別のモデルの選択セットです"
            );
        }
        match action {
            Focus(i) => d.sets.select(i),
            UndoEdit => {
                ensure!(
                    d.sets.undo_edit(actor, &model),
                    "元に戻せるセット編集はありません"
                );
                message = if d.english_ui {
                    "Undid the edit to the selection set.".into()
                } else {
                    "選択セットの編集を元に戻しました。".into()
                };
            }
            ClearNumbers => {
                d.begin_bone_numbers(false);
                d.sets.pose = Default::default();
            }
            ApplyNumbers => {
                ensure!(!picked.is_empty(), "対象のボーンを選択してください");
                let count = d.apply_pose_numbers(&picked)?;
                let mode = if d.draft.manual {
                    "未登録"
                } else {
                    "登録済み"
                };
                message = if count == 0 {
                    "値の変更はありません".into()
                } else {
                    format!("{} F   {} 本のボーンを変更   {mode}", d.frame, count)
                };
                return Ok(message);
            }
            Zero(mask) => {
                let picked: BTreeSet<_> = d.pose_selection().into_iter().collect();
                ensure!(
                    !picked.is_empty(),
                    "{}",
                    if d.english_ui {
                        "Select the bones to reset."
                    } else {
                        "初期化するボーンを選択してください。"
                    }
                );
                let mut values = [None; 6];
                for (axis, v) in values.iter_mut().enumerate() {
                    if mask & (1 << axis) != 0 {
                        *v = Some(0.);
                    }
                }
                let count = d.apply_bone_values(&picked, values);
                let f = d.frame;
                message = match (d.english_ui, count, d.draft.manual) {
                    (true, 0, _) => "The selected axes are already zero.".into(),
                    (false, 0, _) => "選択した軸の値はすでにすべて 0 です。".into(),
                    (true, _, true) => {
                        format!("Reset {count} {} at frame {f}. Press Enter to record the changes.", if count == 1 { "bone" } else { "bones" })
                    }
                    (false, _, true) => format!("{f} F で {count} 本のボーンを初期化しました。Enter でキーを登録できます。"),
                    (true, _, false) => format!("Reset {count} {} at frame {f}.", if count == 1 { "bone" } else { "bones" }),
                    (false, _, false) => format!("{f} F で {count} 本のボーンを初期化しました。"),
                };
                return Ok(message);
            }
            New | Rename(_) => {
                let label = d.set_name_text().trim().to_owned();
                ensure!(!label.is_empty(), "セット名を入力してください");
                let lower = label.to_lowercase();
                ensure!(
                    !d.sets.sets.iter().enumerate().any(|(i, s)| s.model == model
                        && s.actor == actor
                        && s.label.to_lowercase() == lower
                        && Some(i) != at),
                    "同名のセットがあります"
                );
                if let Rename(i) = action {
                    if d.sets.sets[i].label != label {
                        d.sets.remember(actor, &model);
                    }
                    d.sets.sets[i].label = label;
                    d.sets.select(i);
                } else {
                    ensure!(!picked.is_empty(), "先にボーンを選択してください");
                    let ordered = d.ordered_bones(&picked)?;
                    d.sets.remember(actor, &model);
                    d.sets.sets.push(Set {
                        actor,
                        model,
                        selected: false,
                        label,
                        members: Arc::new(ordered),
                    });
                    d.sets.select(d.sets.sets.len() - 1);
                }
            }
            Select(Target::Bone(i, name)) => {
                ensure!(i == actor, "同じモデルのボーンを選んでください");
                if !picked.remove(&name) {
                    picked.insert(name.clone());
                    d.choose(Target::Bone(i, name));
                }
                d.apply_rows(picked)
            }
            Select(_) => return Ok(message),
            Update(i, add) => {
                let members = &d.sets.sets[i].members;
                let updated = combine_members(members, &d.ordered_bones(&picked)?, add);
                ensure!(!updated.is_empty(), "セットには1つ以上のボーンが必要です");
                if updated.len() != members.len() {
                    d.sets.remember(actor, &model);
                    d.sets.sets[i].members = Arc::new(updated);
                }
                d.sets.select(i);
            }
            Use(i, op) => {
                let count = d.recall_bones(i, op, &picked)?;
                let focus = d.title();
                message = if d.english_ui {
                    format!("Selected {count} {}. The active bone is {focus}.", if count == 1 { "bone" } else { "bones" })
                } else {
                    format!("ボーンを {count} 本選択しました。基準は「{focus}」です。")
                };
            }
            Remove(i) => {
                d.sets.remember(actor, &model);
                if d.sets.sets.remove(i).selected {
                    let next = d
                        .sets
                        .sets
                        .iter()
                        .enumerate()
                        .filter(|(_, s)| s.actor == actor && s.model == model)
                        .map(|(j, _)| j)
                        .min_by_key(|&j| (j < i, j.abs_diff(i)));
                    if let Some(j) = next {
                        d.sets.select(j);
                    } else {
                        d.sets.name_owner = None;
                        d.sets.name.clear();
                    }
                }
            }
            Draft => {
                ensure!(d.has_drafts(), "このフレームに未登録のボーンがありません");
                let rows: BTreeSet<_> = d
                    .draft
                    .changes
                    .keys()
                    .filter(|(i, _)| *i == actor)
                    .map(|(_, n)| n.clone())
                    .collect();
                ensure!(!rows.is_empty(), "このモデルに未登録のボーンがありません");
                d.apply_rows(rows);
                d.sets.resume_draft_navigation = d.mmd_keys;
            }
        }
        Ok(message)
    }
}
#[cfg(test)]
mod tests {
    use super::{Action, Bank, Set, Target, combine_members};
    use crate::{edit::Document, model::Model, motion::Actor, scene};

    #[test]
    fn pose_number_fields_match_selection_preserve_drafts_and_do_not_cross_frames() -> anyhow::Result<()> {
        let mut d = Document::new(crate::test_scene::scene(), None);
        d.draft.manual = true;
        let names: Vec<_> = d.scene.actors[0].model.bones[..3].iter().map(|b| b.name.clone()).collect();
        let bone = |i: usize| Target::Bone(0, names[i].clone());
        d.choose(bone(0));
        d.timeline.selected_rows = [bone(0), bone(1)].into();
        let picked = d.picked_bones();
        d.draft.frame = d.frame;
        for (i, name) in names[..2].iter().enumerate() {
            d.draft.changes.insert((0, name.clone()), crate::motion::BoneKey {
                frame: d.frame,
                pos: glam::Vec3::new(i as f32, 2., 4.),
                rot: glam::Quat::from_rotation_z(0.2 * i as f32),
                ..Default::default()
            });
        }
        d.begin_bone_numbers(true);
        assert_eq!(d.bone_number_text(0), "");
        assert_eq!(d.bone_number_text(1), "2");
        assert_eq!(d.bone_number_text(5), "");
        d.sets.pose[4] = "13".into();
        d.sets.pose[5] = "NaN".into();
        assert!(d.apply_pose_numbers(&picked).is_err());
        assert_eq!(d.draft.changes[&(0, names[0].clone())].rot, glam::Quat::IDENTITY);
        d.sets.pose[5].clear();
        assert_eq!(d.apply_pose_numbers(&picked)?, 2);
        for (i, name) in names[..2].iter().enumerate() {
            let key = &d.draft.changes[&(0, name.clone())];
            assert_eq!(key.pos.x, i as f32);
            let r = scene::angles(key.rot);
            assert!((r.y.to_degrees() - 13.).abs() < 0.001);
            assert!((r.z - 0.2 * i as f32).abs() < 0.001);
        }
        d.sets.pose[4] = "25".into();
        d.choose(bone(2));
        assert_eq!(d.bone_number_text(4), "");
        assert!(d.apply_pose_numbers(&d.picked_bones()).is_err());
        d.choose(bone(0));
        d.frame += 1;
        assert!(d.apply_pose_numbers(&picked).is_err());
        Ok(())
    }

    #[test]
    fn bone_set_preview_preserves_saved_order_and_model_language() {
        let mut model = Model::default();
        model.bones = vec![
            crate::model::Bone {
                name: "右ひじ".into(),
                ..Default::default()
            },
            crate::model::Bone {
                name: "右腕".into(),
                english_name: "Right arm".into(),
                ..Default::default()
            },
        ];
        let names = ["右腕", "右ひじ", "手首", "1", "2", "3", "4", "5", "6"].map(str::to_owned);
        let labels = |members: &[String], english| {
            super::preview_labels(&model, members, english).map(str::to_owned).collect::<Vec<_>>()
        };
        assert_eq!(labels(&names[..1], false), ["右腕"]);
        assert_eq!(labels(&names[..2], true), ["Right arm", "右ひじ"]);
        assert_eq!(labels(&names, false), names[..8]);
    }

    #[test]
    fn bone_set_recall_restores_focus_and_keeps_order_on_edits() -> anyhow::Result<()> {
        let mut d = Document::new(crate::test_scene::scene(), None);
        let names: Vec<_> = d.scene.actors[0].model.bones[..3]
            .iter()
            .map(|b| b.name.clone())
            .collect();
        let bone = |i: usize| Target::Bone(0, names[i].clone());
        d.choose(bone(1));
        let pair = [names[0].clone(), names[1].clone()].into();
        let members = d.ordered_bones(&pair)?;
        assert_eq!(members, [names[1].clone(), names[0].clone()]);
        d.sets.sets.push(Set {
            actor: 0,
            model: d.scene.actors[0].model.path.clone(),
            selected: false,
            label: "腕".into(),
            members: std::sync::Arc::new(members.clone()),
        });
        let saved = serde_json::to_vec(&d.sets.snapshot(&d.scene))?;
        d.sets = Bank::default();
        assert_eq!(d.sets.restore(&d.scene, serde_json::from_slice(&saved)?), 0);
        d.choose(bone(0));
        assert_eq!(d.recall_bones(0, 0, &pair)?, 2);
        assert_eq!(d.target, bone(1));
        assert!(d.recall_bones(0, -1, &pair).is_err());
        assert_eq!(d.target, bone(1));
        d.show_display_group(3)?;
        d.apply_rows(pair.clone());
        assert_eq!(d.group, 0);
        assert_eq!(d.picked_bones(), pair);
        d.choose(bone(2));
        let third = [names[2].clone()].into();
        assert_eq!(d.recall_bones(0, 1, &third)?, 3);
        assert_eq!(d.target, bone(2));
        d.choose(bone(1));
        assert_eq!(d.recall_bones(0, -1, &d.picked_bones())?, 1);
        assert_eq!(d.target, bone(2));
        let added = combine_members(&members, &names, true);
        assert_eq!(added[0], names[1]);
        assert_eq!(combine_members(&added, &names[1..2], false)[0], names[0]);
        Ok(())
    }

    #[test]
    fn bone_set_undo_restores_members_and_focus_per_actor() {
        let mut bank = Bank::default();
        let path = std::path::Path::new("same.pmx");
        for (actor, label) in [(0, "腕"), (1, "顔"), (0, "足")] {
            bank.sets.push(Set {
                actor,
                model: path.to_owned(),
                selected: false,
                label: label.into(),
                members: std::sync::Arc::new([label.to_owned()].into()),
            });
            bank.select(bank.sets.len() - 1);
        }
        bank.remember(0, path);
        std::sync::Arc::make_mut(&mut bank.sets[2].members).push("ひざ".into());
        bank.remember(0, path);
        bank.sets.remove(2);
        bank.select(0);
        bank.remember(1, path);
        bank.sets[1].label = "表情".into();
        assert!(bank.undo_edit(0, path));
        assert_eq!(bank.name, "足");
        assert!(bank.sets[2].selected && bank.sets[2].members.iter().any(|n| n == "ひざ"));
        assert_eq!(bank.sets[0].label, "表情");
        assert!(bank.undo_edit(0, path));
        assert_eq!(bank.sets[2].members.len(), 1);
        assert!(!bank.undo_edit(0, path));
        bank.detach_actor(0);
        assert!(bank.undo_edit(0, path));
        assert_eq!(bank.name, "顔");
        assert_eq!(bank.sets[0].actor, 0);
    }

    #[test]
    fn bone_set_name_enter_uses_the_selected_model_and_control_creates() {
        let mut s = scene::blank();
        for _ in 0..2 {
            s.actors.push(Actor {
                model: Model::default(),
                motion: Default::default(),
                accessory: vec![],
            });
        }
        let mut d = Document::new(s, None);
        d.actor = 0;
        assert_eq!(d.set_name_action(false), Action::New);
        for (actor, label) in [(0, "左手"), (1, "足"), (0, "右手")] {
            d.sets.sets.push(Set {
                actor,
                label: label.into(),
                model: d.scene.actors[actor].model.path.clone(),
                selected: false,
                members: Default::default(),
            });
            d.sets.select(d.sets.sets.len() - 1);
        }
        assert_eq!(d.set_name_text(), "右手");
        assert_eq!(d.set_name_action(false), Action::Rename(2));
        assert_eq!(d.set_name_action(true), Action::New);
        d.actor = 1;
        d.begin_set_name();
        assert_eq!(d.set_name_text(), "足");
        assert_eq!(d.set_name_action(false), Action::Rename(1));
    }
}
