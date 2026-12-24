//! Measure the solved ankle, including motion inherited from other bones.
//! Preview and verify a replacement IK lane on an animation-only scene.
use super::{Document, Paths, Target, layered, protected};
use crate::{
    motion::{BoneKey, Scene},
    physics::Cache,
    track::Insertion,
};
use glam::Vec3;
use std::sync::{Arc, OnceLock};

const EPS: f32 = 0.0001;

#[derive(Clone, PartialEq)]
struct Scope {
    owner: u64,
    version: u64,
    actor: usize,
    name: String,
    controller: usize,
    ankle: usize,
    start: u32,
    last: u32,
}

fn foot_name(name: &str) -> bool {
    let name = crate::model::scene_query(name).replace([' ', '_', '-', '.'], "");
    matches!(
        name.as_str(),
        "左足ik"
            | "右足ik"
            | "足ik"
            | "leftlegik"
            | "rightlegik"
            | "leftfootik"
            | "rightfootik"
            | "legikl"
            | "legikr"
            | "footikl"
            | "footikr"
    )
}

impl Scope {
    fn read(d: &Document) -> Option<Self> {
        let Target::Bone(slot, name) = &d.target else {
            return None;
        };
        let actor = d.scene.actors.get(*slot)?;
        if *slot != d.actor || !actor.accessory.is_empty() {
            return None;
        }
        let model = &actor.model;
        let controller = model.bones.iter().position(|b| b.name == *name)?;
        let bone = &model.bones[controller];
        let chain = model.iks.get(bone.ik?)?;
        if !bone.movable
            || (model.pmx && bone.axis.is_some())
            || chain.target != controller
            || chain.effector >= model.bones.len()
            || chain.effector == controller
            || chain.links.is_empty()
            || chain.links.iter().any(|&i| i >= model.bones.len())
            || !(foot_name(model.bone_source(controller)) || foot_name(&bone.english_name))
        {
            return None;
        }
        Some(Self {
            owner: d.mcp_id,
            version: d.version,
            actor: *slot,
            name: name.clone(),
            controller,
            ankle: chain.effector,
            start: d.start,
            last: d.last,
        })
    }
    fn matches(&self, d: &Document) -> bool {
        self.owner == d.mcp_id
            && self.version == d.version
            && self.actor == d.actor
            && (self.start, self.last) == (d.start, d.last)
            && matches!(&d.target, Target::Bone(i, name) if *i == self.actor && *name == self.name)
    }
}

struct Report {
    // Maximum distance from the first solved position, in model units.
    distances: Vec<f32>,
    peak: (u32, f32),
    proposal: Option<(Vec<BoneKey>, f32, usize)>,
}

type Outcome = std::result::Result<Report, &'static str>;

pub(super) struct Check {
    scope: Scope,
    result: Arc<OnceLock<Outcome>>,
}

// Anchor both edges using the original interpolation before changing any
// positions. Add interior keys only if the existing curves miss the contact.
fn fit_contact(s: &mut Scene, scope: &Scope, desired: &[Vec3]) -> Option<()> {
    let (a, b) = (scope.start, scope.last);
    let target = Target::Bone(scope.actor, scope.name.clone());
    let original = s.actors[scope.actor].motion.bones.clone();
    let source = original
        .get(&scope.name)
        .map(Vec::as_slice)
        .unwrap_or_default();
    let sample = |s: &Scene, f: u32| {
        crate::parenting::bone_sample(&s.actors[scope.actor], scope.controller, source, f as f32)
    };
    let insert = |s: &mut Scene, f: u32, position: Option<Vec3>| -> Option<()> {
        if target.has_key(s, f) {
            return Some(());
        }
        let (pos, rot) = sample(s, f);
        let value = position.unwrap_or(pos);
        target.insert_key(s, f, 0, value.x, Insertion::Split)?;
        let keys = s.actors[scope.actor].motion.bones.get_mut(&scope.name)?;
        let index = keys.binary_search_by_key(&f, |k| k.frame).ok()?;
        let key = &mut keys[index];
        key.pos = value;
        key.rot = rot;
        Some(())
    };
    insert(s, a, None)?;
    insert(s, b, None)?;
    if b < s.end {
        insert(s, b + 1, None)?;
    }
    let keys = s.actors[scope.actor].motion.bones.get_mut(&scope.name)?;
    let mut spans = Vec::new();
    let mut left = a;
    for key in keys.iter_mut().filter(|k| k.frame > a && k.frame <= b) {
        key.pos = desired[(key.frame - a) as usize];
        spans.push((left, key.frame));
        left = key.frame;
    }
    while let Some((lo, hi)) = spans.pop() {
        if lo + 1 >= hi {
            continue;
        }
        let actor = &s.actors[scope.actor];
        let keys = actor.motion.bones.get(&scope.name)?;
        let misses = (lo + 1..hi).any(|f| {
            let at = crate::parenting::bone_sample(actor, scope.controller, keys, f as f32).0;
            at.distance_squared(desired[(f - a) as usize]) > EPS * EPS
        });
        if misses {
            let mid = lo + (hi - lo) / 2;
            insert(s, mid, Some(desired[(mid - a) as usize]))?;
            spans.extend([(lo, mid), (mid, hi)]);
        }
    }
    Some(())
}

fn measure(
    mut scene: Scene,
    cache: Cache,
    scope: &Scope,
    en: bool,
    cancelled: impl Fn() -> bool,
) -> Outcome {
    let invalid = if en {
        "Cannot evaluate the selected foot IK."
    } else {
        "足IKの位置を計算できませんでした。"
    };
    if scope.start >= scope.last || scope.last > scene.end {
        return Err(invalid);
    }
    let actor = &scene.actors[scope.actor];
    let keys = actor
        .motion
        .bones
        .get(&scope.name)
        .map(Vec::as_slice)
        .unwrap_or_default();
    let previous = keys.len();
    let mut desired = Vec::new();
    let mut distances = Vec::new();
    let mut anchor = Vec3::ZERO;
    let mut peak = (scope.start, 0.);
    for f in scope.start..=scope.last {
        if cancelled() {
            return Err(invalid);
        }
        let switches = &actor.motion.switches;
        let end = switches.partition_point(|s| s.frame <= f);
        if switches[..end]
            .iter()
            .rev()
            .find_map(|s| s.ik.get(&scope.name))
            == Some(&false)
        {
            return Err(if en {
                "IK is off during this range."
            } else {
                "再生範囲に足IKがオフの区間があります。"
            });
        }
        if cache.pinned_at(scope.actor, scope.controller, f)
            || cache.pinned_at(scope.actor, scope.ankle, f)
        {
            return Err(if en {
                "Baked physics controls this foot."
            } else {
                "この足は固定済みの物理演算で動いています。"
            });
        }
        let rig = cache.guide(&scene, scope.actor, f);
        let at = rig.get(scope.ankle).ok_or(invalid)?.p;
        if f == scope.start {
            anchor = at;
        }
        let slip = at.distance(anchor);
        let inverse = rig
            .key_space_rotation(scope.controller, &actor.model)
            .conjugate();
        let (pos, _) = crate::parenting::bone_sample(actor, scope.controller, keys, f as f32);
        let next = pos + inverse * (anchor - rig[scope.controller].p);
        if !slip.is_finite() || !next.is_finite() {
            return Err(invalid);
        }
        if slip > peak.1 {
            peak = (f, slip);
        }
        distances.push(slip);
        desired.push(next);
    }
    let mut report = Report {
        distances,
        peak,
        proposal: None,
    };
    if peak.1 <= EPS {
        return Ok(report);
    }
    fit_contact(&mut scene, scope, &desired).ok_or(invalid)?;
    // A constrained or unreachable goal can still leave the ankle moving.
    // Report the actual result and never offer an edit that worsens the slip.
    let mut after = 0f32;
    let mut total = 0f64;
    for f in scope.start..=scope.last {
        if cancelled() {
            return Err(invalid);
        }
        let rig = cache.guide(&scene, scope.actor, f);
        let slip = rig.get(scope.ankle).ok_or(invalid)?.p.distance(anchor);
        if !slip.is_finite() {
            return Err(invalid);
        }
        total += f64::from(slip);
        after = after.max(slip);
    }
    if after + EPS < peak.1 && total <= report.distances.iter().map(|&x| f64::from(x)).sum::<f64>()
    {
        let keys = scene.actors[scope.actor]
            .motion
            .bones
            .remove(&scope.name)
            .ok_or(invalid)?;
        let added = keys.len().saturating_sub(previous);
        report.proposal = Some((Arc::unwrap_or_clone(keys), after, added));
    }
    Ok(report)
}

impl Check {
    fn apply(&self, d: &mut Document) -> Option<(f32, f32)> {
        if !self.scope.matches(d) || protected(d) || layered(d) {
            return None;
        }
        let report = self.result.get()?.as_ref().ok()?;
        let (lane, after, _) = report.proposal.as_ref()?;
        let before = d.snapshot();
        d.scene.actors[self.scope.actor]
            .motion
            .bones
            .insert(self.scope.name.clone(), lane.clone());
        d.commit(before);
        Some((report.peak.1, *after))
    }
}

impl Paths {
    pub(crate) fn check_info(&self,d:&Document)->serde_json::Value{
        use serde_json::json;
        let current=Scope::read(d);
        let ready=current.is_some()&&!protected(d)&&!layered(d)&&d.start<d.last;
        let Some(check)=self.contact.as_ref().filter(|c|c.scope.matches(d)) else{return json!({"ready":ready})};
        match check.result.get(){
            None=>json!({"ready":ready,"busy":true}),
            Some(Err(why))=>json!({"ready":ready,"error":why}),
            Some(Ok(r))=>{
                let stride=r.distances.len().div_ceil(220).max(1);
                let line=r.distances.chunks(stride).map(|chunk|chunk.iter().copied().fold(0_f32,f32::max)).collect::<Vec<_>>();
                json!({"ready":ready,"peak":r.peak,"line":line,"proposal":r.proposal.as_ref().map(|(_,slip,add)|(*slip,*add))})
            }
        }
    }
    pub(crate) fn start_check(&mut self,d:&Document,done:impl FnOnce()+Send+'static)->anyhow::Result<()>{
        let Some(scope)=Scope::read(d)else{anyhow::bail!("足IKを選択してください")};
        anyhow::ensure!(!protected(d)&&!layered(d)&&d.start<d.last,"未登録の編集、修正レイヤー、接地区間を確認してください");
        let scene=crate::ui::dynamics_panel::freeze_task::animation(&d.scene);
        let cache=d.cache.clone();
        let en=d.english_ui;
        let result=Arc::new(OnceLock::new());
        let next=Check{scope:scope.clone(),result:result.clone()};
        std::thread::Builder::new().name("M3WE foot IK".into()).spawn(move||{
            let outcome=measure(scene,cache,&scope,en,||Arc::strong_count(&result)==1);
            let _=result.set(outcome);
            done();
        })?;
        self.contact=Some(next);
        Ok(())
    }
    pub(crate) fn stop_check(&mut self){self.contact=None;}
    pub(crate) fn correct_checked(&mut self,d:&mut Document)->anyhow::Result<()>{
        anyhow::ensure!(self.contact.as_ref().and_then(|check|check.apply(d)).is_some(),"モデルと再生範囲を確認してから再計算してください");
        self.contact=None;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        model::{Bone, Ik, Model},
        motion::{Actor, Motion, SwitchKey},
        scene,
    };

    fn foot() -> Document {
        let mut s = scene::blank();
        s.end = 20;
        let model = Model {
            hierarchy: vec![0, 1, 2, 3],
            deform_order: vec![3],
            bones: vec![
                Bone {
                    name: "ひざ".into(),
                    ..Default::default()
                },
                Bone {
                    name: "足首".into(),
                    pos: Vec3::NEG_Y,
                    parent: Some(0),
                    ..Default::default()
                },
                Bone {
                    name: "足IK親".into(),
                    movable: true,
                    ..Default::default()
                },
                Bone {
                    name: "左足ＩＫ".into(),
                    movable: true,
                    parent: Some(2),
                    pos: Vec3::NEG_Y,
                    ik: Some(0),
                    ..Default::default()
                },
            ],
            iks: vec![Ik {
                target: 3,
                effector: 1,
                links: vec![0],
                limits: vec![None],
                angle: 2.,
                iterations: 8,
            }],
            ..Default::default()
        };
        let mut motion = Motion::default();
        let key = |frame, pos| BoneKey {
            frame,
            pos,
            rot: glam::Quat::IDENTITY,
            curves: [scene::LINE; 4],
            ..Default::default()
        };
        motion.bones.insert(
            "足IK親".into(),
            vec![key(0, Vec3::ZERO), key(10, Vec3::X + Vec3::Y)],
        );
        motion.bones.insert(
            "左足ＩＫ".into(),
            vec![key(0, Vec3::ZERO), key(10, Vec3::ZERO), key(20, Vec3::ZERO)],
        );
        s.actors.push(Actor {
            model,
            motion,
            accessory: Vec::new(),
        });
        let mut d = Document::new(s, None);
        d.choose(Target::Bone(0, "左足ＩＫ".into()));
        (d.start, d.last, d.frame) = (0, 10, 12);
        d
    }

    #[::core::prelude::v1::test]
    fn foot_contact_measures_ankle_solved_in_world_space_and_undo() {
        let mut d = foot();
        let original = d.scene.actors[0].motion.bones.clone();
        let scope = Scope::read(&d).unwrap();
        let report = measure(d.scene.clone(), d.cache.clone(), &scope, false, || false).unwrap();
        // The controller itself has identical key values. Its moving parent
        // moves the ankle along an arc, not along the controller's chord.
        assert_eq!(report.peak.0, 10);
        assert!(report.distances[5] > 0.75 && report.distances[5] < 0.78);
        assert_eq!(d.scene.actors[0].motion.bones, original);
        let check = Check {
            scope,
            result: Arc::new(OnceLock::from(Ok(report))),
        };
        let (before, after) = check.apply(&mut d).unwrap();
        assert!(before > 1.4 && after < EPS);
        for f in 0..=10 {
            assert!(d.cache.guide(&d.scene, 0, f)[1].p.distance(Vec3::NEG_Y) < EPS);
        }
        assert!(d.cache.guide(&d.scene, 0, 11)[1].p.distance(Vec3::X) < EPS);
        assert_eq!(d.scene.actors[0].motion.bones["足IK親"], original["足IK親"]);
        assert_eq!((d.frame, d.undo.len()), (12, 1));
        assert!(check.apply(&mut d).is_none());
        d.history(false);
        assert_eq!(d.scene.actors[0].motion.bones, original);
    }

    #[::core::prelude::v1::test]
    fn foot_contact_rejects_stale_range_drafts_and_ik_off() {
        let mut d = foot();
        let scope = Scope::read(&d).unwrap();
        let report = measure(d.scene.clone(), d.cache.clone(), &scope, false, || false).unwrap();
        let check = Check {
            scope,
            result: Arc::new(OnceLock::from(Ok(report))),
        };
        d.last -= 1;
        assert!(check.apply(&mut d).is_none());
        d.last += 1;
        d.draft
            .changes
            .insert((0, "足IK親".into()), BoneKey::default());
        assert!(check.apply(&mut d).is_none());
        assert_eq!(d.draft_count(), 1);
        assert!(d.undo.is_empty());
        d.scene.actors[0].motion.switches.push(SwitchKey {
            frame: 5,
            ik: [("左足ＩＫ".into(), false)].into(),
            ..Default::default()
        });
        assert!(
            measure(
                d.scene.clone(),
                d.cache.clone(),
                &check.scope,
                false,
                || false
            )
            .is_err()
        );
        d.choose(Target::Bone(0, "足IK親".into()));
        assert!(Scope::read(&d).is_none());
    }
}
