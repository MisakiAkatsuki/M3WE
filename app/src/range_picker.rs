//! The range picker owns its selection until Apply. Filter and preview operate
//! on sorted source tracks. Only Apply materializes the selected frame numbers.
use super::*;
use crate::sheet::control::{Lane, Pick};

impl Document {
    pub(super) fn range_owner(&self) -> Option<usize> {
        match self.target {
            Target::Bone(i, _) | Target::Face(i, _) | Target::Accessory(i) => Some(i),
            Target::Camera | Target::Light | Target::Wind => None,
        }
    }
}

enum Track {
    Motion(Target),
    Control(Lane),
}

struct Entry {
    track: Track,
    category: &'static str,
    name: String,
    search: String,
    total: usize,
    selected: bool,
}

pub(super) struct Tracks {
    entries: Vec<Entry>,
    visible: Vec<usize>,
    pub(super) first: usize,
}

impl Tracks {
    pub(super) fn initial(d: &Document) -> (Scope, Self) {
        let timeline = &d.timeline;
        if let Some(&scope) = timeline.range_scopes.get(&d.range_owner())
            && (scope != Scope::ModelAndScene || d.scene.actors.get(d.actor).is_some())
        {
            let tracks = Self::new(d, scope);
            if scope == Scope::Visible || !tracks.entries.is_empty() {
                return (scope, tracks);
            }
        }
        // The current sheet can change after a row toggle, even while the
        // selected bones themselves stay the same (filter, mode, event row).
        let scope = if timeline.mode == Mode::Controls {
            Scope::Controls
        } else if timeline.mode == Mode::Overview
            && timeline.controls.focus.is_none()
            && d.selected_bone_count() > 1
            && timeline.rows.as_ref().filter(|rows| rows.matches(d)).map_or_else(
                || d.row_targets().contains(&d.target),
                |rows| rows.targets.contains(&d.target),
            )
        {
            Scope::SelectedBones
        } else {
            Scope::Visible
        };
        (scope, Self::new(d, scope))
    }
    pub(super) fn new(d: &Document, scope: Scope) -> Self {
        let mut entries = Vec::new();
        let en = d.english_ui;
        let mut seen = std::collections::BTreeSet::new();
        let rows = scope.rows(d);
        for target in &rows {
            let total = target.count_in(&d.scene, 0, d.scene.end);
            if total == 0 || !seen.insert(target) {
                continue;
            }
            let (ja, english) = match target {
                Target::Camera | Target::Light => ("カメラ・ライト", "Camera / light"),
                Target::Wind => ("風", "Wind"),
                Target::Bone(..) => ("ボーン", "Bone"),
                Target::Face(..) => ("表情", "Morph"),
                Target::Accessory(_) => ("アクセサリ", "Accessory"),
            };
            let mut name = d.display_target(target);
            let raw = target.caption(&d.scene);
            let alias = match target {
                Target::Bone(i, n) => d.scene.actors[*i].model.bone_label(n, true),
                Target::Face(i, n) => d.scene.actors[*i].model.face_label(n, true),
                Target::Accessory(i) => {
                    let actor = &d.scene.actors[*i];
                    let instance = actor.motion.name.trim();
                    if !instance.is_empty() && instance != name {
                        name = format!("{instance} · {name}");
                    }
                    name = format!("#{}  {name}", i + 1);
                    actor.model.label(true)
                }
                Target::Camera => "Camera",
                Target::Light => "Light",
                Target::Wind => "Wind",
            };
            let search = format!("{name}|{raw}|{alias}").to_lowercase();
            entries.push(Entry {
                track: Track::Motion(target.clone()),
                category: if en { english } else { ja },
                name, search, total, selected: true,
            });
        }
        for lane in scope.lanes(d) {
            let total = lane.count_in(d, 0, d.scene.end);
            if total == 0 {
                continue;
            }
            entries.push(Entry {
                track: Track::Control(lane),
                category: if en { "Control" } else { "制御" },
                name: lane.label(en).to_owned(),
                search: format!("{}|{}", lane.label(false), lane.label(true)).to_lowercase(),
                total,
                selected: true,
            });
        }
        Self { visible: (0..entries.len()).collect(), entries, first: 0 }
    }
    pub(super) fn toggle(&mut self, index: usize) {
        if let Some(entry) = self.entries.get_mut(index) {
            entry.selected ^= true;
        }
    }
    pub(super) fn select_all(&mut self, selected: bool) {
        for &i in &self.visible {
            self.entries[i].selected = selected;
        }
    }
    fn selected(&self) -> impl Iterator<Item = &Entry> {
        self.visible.iter().map(|i| &self.entries[*i]).filter(|e| e.selected)
    }
    pub(super) fn picked(&self, d: &Document, lo: u32, hi: u32) -> (Group, Pick, Option<Target>) {
        let mut group = Group::new();
        let mut events = Pick::new();
        let mut first = None;
        for e in self.selected() {
            match &e.track {
                Track::Motion(t) => {
                    let frames = t.select_frames(&d.scene, lo, hi, None);
                    if !frames.is_empty() {
                        first.get_or_insert_with(|| t.clone());
                        group.insert(t.clone(), frames);
                    }
                }
                Track::Control(lane) => {
                    let frames = lane.times_in(d, lo, hi).1;
                    if !frames.is_empty() {
                        events.insert(*lane, frames.into_iter().collect());
                    }
                }
            }
        }
        (group, events, first)
    }
}

impl Form {
    pub(super) fn range_interval(&self, d: &Document) -> Result<(u32, u32)> {
        let first = self.frame(0)?;
        let last = if self.fields[1].1 == "-1" { d.scene.end } else { self.frame(1)? };
        ensure!(first <= last && last <= d.scene.end, "開始・終了フレームを確認してください");
        Ok((first, last))
    }
}

#[cfg(test)]
mod tests {
    use super::{Dialog, Document, Form, Lane, Mode, Scope, Target, Tracks, marker_preset};

    #[test]
    fn range_counts_only_distinct_rows_and_matches_inclusive_selection() {
        use crate::motion::{FaceKey, ShadowKey};
        let mut scene = crate::test_scene::scene();
        let actor = &mut scene.actors[0];
        let duplicate = actor.model.morphs[0].clone();
        let name = duplicate.name.clone();
        actor.model.morphs.push(duplicate);
        actor.motion.faces.clear();
        actor.motion.faces.insert(name.clone(), [8, 12, 15, 25].map(|frame| FaceKey {
            frame, value: 0.5,
        }).into());
        scene.shadows = [5, 12, 14, 15, 30].map(|frame| ShadowKey {
            frame, ..Default::default()
        }).into();
        let d = Document::new(scene, None);
        let list = Tracks::new(&d, Scope::Faces);
        assert_eq!(list.entries.len(), 1);
        let row = &list.entries[0];
        assert_eq!((row.total, row.count(&d, 12, 15), row.count(&d, 16, 24)), (4, 2, 0));
        let (keys, _, _) = list.picked(&d, 12, 15);
        assert_eq!(keys[&Target::Face(0, name)], [12, 15].into());
        let list = Tracks::new(&d, Scope::Scene);
        let (_, events, _) = list.picked(&d, 12, 15);
        assert_eq!(Lane::Shadow.count_in(&d, 12, 15), 3);
        assert_eq!(events[&Lane::Shadow], [12, 14, 15].into());
    }

    #[test]
    fn range_initial_reuses_only_available_scopes() -> anyhow::Result<()> {
        let mut scene = crate::scene::blank();
        scene.end = 60;
        scene.camera = vec![crate::motion::CameraKey { frame: 7, ..Default::default() }];
        let mut d = Document::new(scene, None);
        d.choose(Target::Camera);
        d.timeline.mode = Mode::Graph;
        for previous in [Scope::SelectedBones, Scope::Faces, Scope::ModelAndScene] {
            d.timeline.range_scopes.insert(None, previous);
            let form = Form::open(&d, Dialog::Range)?;
            assert!(form.scope == Scope::Visible);
            let (picked, _, _) = form.range.unwrap().picked(&d, 0, 60);
            assert_eq!(picked[&Target::Camera], crate::edit::Selection::from([7]));
            assert!(d.timeline.range_scopes.get(&None) == Some(&previous));
        }
        d.timeline.range_scopes.insert(None, Scope::Scene);
        assert!(Tracks::initial(&d).0 == Scope::Scene);
        assert!(d.undo.is_empty());
        Ok(())
    }

    #[test]
    fn range_scope_follows_each_model_and_only_changes_on_apply() -> anyhow::Result<()> {
        use crate::sheet::Action;
        let mut scene = crate::test_scene::scene();
        scene.actors.push(scene.actors[0].clone());
        let mut d = Document::new(scene, None);
        let select = |d: &mut Document, i| {
            d.choose_scene_row(Target::Bone(i, "右腕".into()));
            d.sync_timeline_actor();
        };
        for (i, scope) in [(0, Scope::Bones), (1, Scope::Faces)] {
            select(&mut d, i);
            let mut form = Form::open(&d, Dialog::Range)?;
            assert!(form.scope == Scope::Visible);
            form.perform(&mut d, &Action::RangeScope(scope))?;
            assert!(form.perform(&mut d, &Action::ApplyForm)?);
        }
        select(&mut d, 0);
        let mut form = Form::open(&d, Dialog::Range)?;
        assert!(form.scope == Scope::Bones);
        form.perform(&mut d, &Action::RangeScope(Scope::Faces))?;
        form.perform(&mut d, &Action::RangeAll(false))?;
        assert!(form.perform(&mut d, &Action::ApplyForm).is_err());
        assert!(Form::open(&d, Dialog::Range)?.scope == Scope::Bones);
        select(&mut d, 1);
        let form = Form::open(&d, Dialog::Range)?;
        assert!(form.scope == Scope::Faces);
        let (picked, _, _) = form.range.unwrap().picked(&d, 0, d.scene.end);
        assert!(picked.contains_key(&Target::Face(1, "あ".into())));
        assert!(picked.keys().all(|t| matches!(t, Target::Face(1, _))));
        assert!(d.undo.is_empty());
        d.edit_orders(vec![(false, vec![1, 0])]);
        select(&mut d, 0);
        assert!(Tracks::initial(&d).0 == Scope::Bones);
        d.history(false);
        assert!(Tracks::initial(&d).0 == Scope::Faces);
        Ok(())
    }

    #[test]
    fn range_initial_uses_explicit_bones_only_on_their_visible_sheet() -> anyhow::Result<()> {
        let mut d = Document::new(crate::test_scene::scene(), None);
        d.timeline.mode = Mode::Overview;
        d.timeline.range_scopes.insert(Some(0), Scope::Scene);
        d.show_display_group(3)?;
        assert!(d.pick_display_bones()? > 1);
        d.cache_rows();
        assert!(Tracks::initial(&d).0 == Scope::SelectedBones);
        d.timeline.controls.focus = Some(Lane::Gravity);
        assert!(Tracks::initial(&d).0 == Scope::Visible);
        d.timeline.controls.focus = None;
        d.timeline.filter = crate::sheet::Filter::Scene;
        assert!(Tracks::initial(&d).0 == Scope::Visible);
        d.timeline.mode = Mode::Graph;
        assert!(Tracks::initial(&d).0 == Scope::Visible);
        d.timeline.mode = Mode::Controls;
        assert!(Tracks::initial(&d).0 == Scope::Controls);
        assert!(d.undo.is_empty());
        Ok(())
    }

    #[test]
    fn range_marker_preset_requires_a_marker_and_respects_boundary() {
        let mut scene = crate::scene::blank();
        scene.end = 90;
        let mut d = Document::new(scene, None);
        d.seek(20);
        assert_eq!(marker_preset(&d), None);
        d.markers.insert(40, "B".into());
        assert_eq!(marker_preset(&d), Some((0, 40)));
        d.markers.insert(20, "A".into());
        assert_eq!(marker_preset(&d), Some((20, 40)));
        d.seek(40);
        assert_eq!(marker_preset(&d), Some((40, 90)));
    }
}

fn marker_preset(d: &Document) -> Option<(u32, u32)> {
    (!d.markers.is_empty()).then(|| marker_interval(d))
}
impl Entry {
    fn count(&self, d: &Document, lo: u32, hi: u32) -> usize {
        if lo == 0 && hi == d.scene.end {
            return self.total;
        }
        match &self.track {
            Track::Motion(target) => target.count_in(&d.scene, lo, hi),
            Track::Control(lane) => lane.count_in(d, lo, hi),
        }
    }
}
