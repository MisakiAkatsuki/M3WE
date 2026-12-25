//! The set of optional tracks is local to this export. Assignment and the
//! source scene never change when a track is omitted from the output.
use super::{Kind, Unassigned, pending_channels};
use crate::{edit::Document, motion::{Motion, VmdNames}};
use anyhow::{Context as _, Result, ensure};
use std::collections::BTreeSet;

pub(crate) const PAGE: usize = 10;

#[derive(Clone, Copy)]
pub(crate) enum Choice {
    Toggle(usize),
    All(bool),
    Page(bool),
}

pub(crate) struct Item {
    track: Unassigned,
    search: String,
    pub problem: Option<&'static str>,
    pub selected: bool,
}
impl Item {
    pub fn name(&self) -> &str { &self.track.name }
    pub fn kind(&self, en: bool) -> &'static str { self.track.label(en) }
    pub fn count(&self, en: bool) -> String { self.track.count_label(en) }
    pub fn detail(&self) -> String {
        self.problem.map(str::to_owned).unwrap_or_else(|| self.track.span())
    }
}

pub(crate) struct Review {
    version: u64,
    actor: usize,
    has_layers: bool,
    pub rows: Vec<Item>,
    pub filtered: Vec<usize>,
    pub query: String,
    pub page: usize,
    pub assigned: usize,
    pub extra: usize,
    pub flags: usize,
    pub skipped: usize,
}
#[derive(serde::Deserialize)]
pub(crate) struct Selection {
    actor: usize,
    version: String,
    selected: Vec<bool>,
}

impl Review {
    pub fn describe(&self, d: &Document) -> serde_json::Value {
        use serde_json::json;
        let rows = self.rows.iter().map(|item| json!({
            "name":item.name(), "kind":item.kind(d.english_ui),
            "detail":item.detail(), "count":item.count(d.english_ui),
            "amount":item.track.count, "switch":item.track.kind == Kind::Ik,
            "eligible":item.problem.is_none()
        })).collect::<Vec<_>>();
        json!({"tab":d.mcp_id.to_string(),"actor":self.actor,"version":self.version.to_string(),
            "name":d.scene.actors[self.actor].model.name,"rows":rows,
            "assigned":self.assigned,"layers":self.has_layers})
    }

    pub fn accept(&mut self, selection: Selection) -> Result<()> {
        ensure!(selection.actor == self.actor && selection.version == self.version.to_string()
            && selection.selected.len() == self.rows.len(),
            "対象モデルまたはキーが変わりました。書き出すトラックを選び直してください");
        for (row, selected) in self.rows.iter_mut().zip(selection.selected) {
            ensure!(!selected || row.problem.is_none(),"VMDに書き出せない名前が含まれています");
            row.selected = selected;
        }
        self.recount();
        Ok(())
    }
}

impl Review {
    pub fn open(d: &Document) -> Result<Option<Self>> {
        let a = d.scene.actors.get(d.actor).context("対象モデルを選択してください")?;
        if !a.accessory.is_empty() { return Ok(None); }
        let pending = pending_channels(a, true);
        if pending.is_empty() { return Ok(None); }
        let names = VmdNames::new(&a.model);
        let en = d.english_ui;
        let mut assigned = a.motion.bones.values().map(Vec::len).sum::<usize>()
            + a.motion.faces.values().map(Vec::len).sum::<usize>()
            + a.motion.switches.iter().filter(|s| !s.parent_only).count();
        let mut rows = Vec::with_capacity(pending.len());
        for track in pending {
            let problem = if track.kind == Kind::Ik {
                (!names.can_export_extra_ik(&track.name)).then_some(if en {
                    "Ambiguous or invalid IK name"
                } else { "IK 名が重複または VMD に保存できません" })
            } else {
                assigned -= track.count;
                names.extra_channel_issue(track.kind == Kind::Face, &track.name, en)
            };
            rows.push(Item { search: track.name.to_lowercase(), track, problem, selected: problem.is_none() });
        }
        let mut review = Self {
            has_layers: crate::gaze::vmd::active(&d.scene, d.actor)
                || !a.motion.phrases.is_empty() || !a.motion.overlays.is_empty()
                || a.motion.corrections.iter().any(|c| c.enabled && c.gain > 0),
            version: d.version, actor: d.actor, filtered: (0..rows.len()).collect(), rows,
            query: String::new(), page: 0, assigned, extra: 0, flags: 0, skipped: 0,
        };
        review.recount();
        Ok(Some(review))
    }
    pub fn pages(&self) -> usize { self.filtered.len().div_ceil(PAGE).max(1) }
    pub fn filter(&mut self, query: String) {
        let find = query.trim().to_lowercase();
        self.filtered.clear();
        self.filtered.extend(self.rows.iter().enumerate().filter_map(|(i, row)|
            row.search.contains(&find).then_some(i)));
        self.page = 0;
        self.query = query;
    }
    fn recount(&mut self) {
        self.extra = 0;
        self.flags = 0;
        self.skipped = 0;
        for item in &self.rows {
            if !item.selected { self.skipped += 1; }
            else if item.track.kind == Kind::Ik { self.flags += item.track.count; }
            else { self.extra += item.track.count; }
        }
    }
    pub fn choose(&mut self, choice: Choice) {
        match choice {
            Choice::Toggle(i) => {
                if let Some(row) = self.rows.get_mut(i) && row.problem.is_none() {
                    row.selected = !row.selected;
                }
            }
            Choice::All(on) => {
                for row in &mut self.rows { row.selected = on && row.problem.is_none(); }
            }
            Choice::Page(forward) => {
                self.page = if forward { (self.page + 1).min(self.pages() - 1) } else { self.page.saturating_sub(1) };
                return;
            }
        }
        self.recount();
    }
    pub fn keys(&self) -> usize { self.assigned + self.extra }
    pub fn validate(&self, d: &Document) -> Result<()> {
        ensure!(self.version == d.version && self.actor == d.actor, "対象モデルまたはキーが変わりました。VMD の保存をやり直してください");
        ensure!(self.keys() > 0 || self.has_layers, "保存するキーを選択してください");
        Ok(())
    }
    pub fn snapshot(&self, d: &Document) -> Result<Motion> {
        self.validate(d)?;
        let a = &d.scene.actors[self.actor];
        let m = &a.motion;
        let mut bones = BTreeSet::new();
        let mut faces = BTreeSet::new();
        let mut ik = BTreeSet::new();
        for item in self.rows.iter().filter(|r| !r.selected) {
            match item.track.kind {
                Kind::Bone => &mut bones,
                Kind::Face => &mut faces,
                Kind::Ik => &mut ik,
            }.insert(item.name());
        }
        // TrackMap shares immutable key arrays. Keep the runtime layers so
        // the same background job as a normal VMD export can sample them.
        let mut data = m.clone();
        data.camera.clear();
        data.lights.clear();
        data.shadows.clear();
        data.switches.retain(|key| !key.parent_only);
        data.bones.retain(|name, keys| !bones.contains(name.as_str()) && !keys.is_empty());
        data.faces.retain(|name, keys| !faces.contains(name.as_str()) && !keys.is_empty());
        data.physics_off.retain(|name, _| data.bones.contains_key(name));
        for key in &mut data.switches {
            key.parents = None;
            key.ik.retain(|name, _| !ik.contains(name.as_str()));
        }
        for layer in &mut data.corrections {
            if !bones.is_empty() {
                std::sync::Arc::make_mut(&mut layer.bones).retain(|n,_| !bones.contains(n.as_str()));
            }
            if !faces.is_empty() {
                std::sync::Arc::make_mut(&mut layer.faces).retain(|n,_| !faces.contains(n.as_str()));
            }
        }
        crate::motion::validate_vmd_channels(&a.model, &data)?;
        Ok(data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{model::{Bone, Model}, motion::{self, Actor, BoneKey, FaceKey, SwitchKey}};

    #[test]
    fn model_vmd_review_filters_only_exported_tracks() -> Result<()> {
        let mut scene = crate::scene::blank();
        let mut model = Model::default();
        model.bones.push(Bone { name: "腕".into(), ..Default::default() });
        let mut m = Motion { name: "テスト".into(), ..Default::default() };
        for name in ["腕", "補助腕"] {
            m.bones.insert(name.into(), vec![BoneKey { frame: 13, rot: glam::Quat::IDENTITY, ..Default::default() }]);
            m.physics_off.insert(name.into(), vec![13]);
        }
        for i in 0..11 {
            m.faces.insert(format!("test{i}"), vec![FaceKey { frame: 22, value: 0.42 }]);
        }
        m.faces.insert("1234567890123456".into(), vec![FaceKey { frame: 24, value: 0.12 }]);
        m.switches.push(SwitchKey {
            frame: 0, parent_only: true, ik: [("外部親のみ".into(), false)].into(), ..Default::default()
        });
        m.switches.push(SwitchKey {
            frame: 7, visible: true, ik: [("補助IK".into(), false), ("😀".into(), true)].into(), ..Default::default()
        });
        scene.actors.push(Actor { model, motion: m, accessory: vec![] });
        let mut d = Document::new(scene, None);
        let mut review = Review::open(&d)?.unwrap();
        assert_eq!((review.assigned, review.extra, review.skipped, review.flags), (2, 12, 2, 1));
        review.choose(Choice::Page(true));
        assert_eq!(review.page, 1);
        review.filter(" TEST10 ".into());
        assert_eq!((review.page, review.filtered.len()), (0, 1));
        review.choose(Choice::Toggle(review.filtered[0]));
        // Cancel the file picker, then choose a path again. Do not recreate
        // the review from the project, which would select test10 again.
        d.show_model_review(review)?;
        let returned = d.timeline.take_model_review().unwrap();
        d.show_model_review(returned)?;
        let mut review = d.timeline.take_model_review().unwrap();
        assert_eq!(review.filtered.len(), 1);
        assert!(!review.rows[review.filtered[0]].selected);
        let out = review.snapshot(&d)?;
        assert!(!out.faces.contains_key("test10"));
        assert_eq!(out.faces.len(), 10);
        assert_eq!(out.switches[0].ik, [("補助IK".into(), false)].into());
        assert_eq!(out.physics_off["補助腕"], [13]);
        let dir = std::env::temp_dir().join(format!("M3WE-ModelReview-{}", std::process::id()));
        std::fs::create_dir(&dir)?;
        let path = dir.join("filtered.vmd");
        motion::save_vmd(&path, &out)?;
        let loaded = motion::load_vmd(&path)?;
        std::fs::remove_file(&path)?;
        std::fs::remove_dir(dir)?;
        assert_eq!(loaded.faces, out.faces);
        assert_eq!(loaded.switches[0].ik, out.switches[0].ik);
        review.choose(Choice::All(false));
        let assigned = review.snapshot(&d)?;
        assert_eq!(assigned.bones.len(), 1);
        assert_eq!(assigned.physics_off.len(), 1);
        assert!(assigned.switches[0].ik.is_empty() && assigned.faces.is_empty());
        assert_eq!(d.scene.actors[0].motion.faces.len(), 12);
        review.choose(Choice::All(true));
        assert_eq!(review.skipped, 2);
        d.version += 1;
        assert!(review.snapshot(&d).is_err());
        Ok(())
    }
}
