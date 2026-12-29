//! Evaluate external-parent assignments in dependency order at the exact
//! sampled time. File-local model IDs are already resolved by the PMM reader.
use crate::{
    edit::Document,
    motion::{Actor, BoneKey, CameraKey, CameraMount, ParentLink, Scene, SwitchKey},
    scene::{self, Joint, Skeleton},
};
use anyhow::{Context, Result, bail, ensure};
use glam::{Quat, Vec3};
use std::collections::{BTreeMap, BTreeSet};
pub type Links = BTreeMap<i32, ParentLink>;
#[derive(Clone, Debug)]
pub struct EditorState {
    pub parent: Option<(usize, usize)>,
    pub root: bool,
    pub keep: bool,
    pub orient: bool,
    pub expanded: bool,
    pub choosing: bool,
    pub page: usize,
    pub(crate) accessory_edit: Option<(usize, u32, u64)>,
    history: BTreeMap<u64, (usize, Vec<SwitchKey>, Vec<SwitchKey>)>,
}
impl Default for EditorState {
    fn default() -> Self {
        Self {
            parent: None,
            root: false,
            keep: true,
            orient: true,
            expanded: false,
            choosing: false,
            page: 0,
            accessory_edit: None,
            history: BTreeMap::new(),
        }
    }
}
pub fn restore(d: &mut Document, id: u64, redo: bool) {
    if let Some((i, from, to)) = d.parenting.history.get(&id)
        && let Some(a) = d.scene.actors.get_mut(*i)
    {
        a.motion.switches = if redo { to.clone() } else { from.clone() };
    }
}
impl Joint {
    /// A small roundoff at a parent switch can make a coplanar stage
    /// flicker. Compare the rotation's vector part so q and -q agree.
    pub(crate) fn same_placement(self, other: Self) -> bool {
        let delta = self.q * other.q.conjugate();
        self.p.distance_squared(other.p) <= 1e-10
            && Vec3::new(delta.x, delta.y, delta.z).length_squared() <= 1e-12
    }
    pub(crate) fn then(self, b: Self) -> Self {
        Self {
            p: self.p + self.q * b.p,
            q: (self.q * b.q).normalize(),
        }
    }
    pub(crate) fn inverse(self) -> Self {
        let q = self.q.conjugate();
        Self {
            p: q * (-self.p),
            q,
        }
    }
}
pub(crate) fn links(a: &Actor, f: f32) -> Option<&Links> {
    let keys = &a.motion.switches;
    let end = keys.partition_point(|k| k.frame as f32 <= f);
    keys[..end].iter().rev().find_map(|k| k.parents.as_ref())
}

pub(crate) fn bone_sample(a: &Actor, i: usize, keys: &[BoneKey], f: f32) -> (Vec3, Quat) {
    if keys.is_empty() || a.motion.switches.is_empty() {
        return scene::bone(keys, f);
    }
    let next = keys.partition_point(|k| (k.frame as f32) < f);
    if keys.get(next).is_some_and(|k| k.frame as f32 == f) {
        return scene::bone(keys, f);
    }
    let before = next.checked_sub(1).map_or(-1., |p| keys[p].frame as f32);
    let end = keys.get(next).map_or(f, |k| k.frame as f32);
    let switches = &a.motion.switches;
    let lo = switches.partition_point(|s| s.frame as f32 <= before);
    let hi = switches.partition_point(|s| s.frame as f32 <= end);
    if hi > lo {
        let assigned = |map: &Links| {
            map.get(&(i as i32)).and_then(|link| {
                (link.ground || link.parent.is_some()).then_some((link.ground, link.parent))
            })
        };
        let prior = links(a, before).and_then(assigned);
        for key in &switches[lo..hi] {
            if let Some(snapshot) = &key.parents
                && assigned(snapshot) != prior
            {
                let held = if f < key.frame as f32 {
                    next.checked_sub(1).and_then(|i| keys.get(i))
                } else {
                    keys.get(next)
                };
                return held.map_or((Vec3::ZERO, Quat::IDENTITY), |k| (k.pos, k.rot));
            }
        }
    }
    scene::bone(keys, f)
}

#[derive(Clone, Copy)]
pub(crate) struct Binding {
    pub transform: Joint,
    pub world_space: bool,
}
pub(crate) type Bindings = Vec<Option<Binding>>;
pub(crate) struct Plan<'a> {
    pub order: Vec<usize>,
    links: Vec<Option<&'a Links>>,
    rejected: Vec<bool>,
}

/// Explicit priorities first, then any missing actors in load order.
pub(crate) fn priority_order(n: usize, priority: &[usize]) -> Vec<usize> {
    if priority.is_empty() {
        return (0..n).collect();
    }
    let mut order = Vec::with_capacity(n);
    let mut seen = vec![false; n];
    for &i in priority {
        if i < n && !seen[i] {
            seen[i] = true;
            order.push(i);
        }
    }
    if order.len() < n {
        order.extend((0..n).filter(|&i| !seen[i]));
    }
    order
}

impl<'a> Plan<'a> {
    pub fn new(s: &'a Scene, f: f32, replacing: Option<(usize, &'a Links)>) -> Self {
        Self::with_order(s, f, replacing, &s.calculation_order)
    }
    pub(crate) fn with_order(
        s: &'a Scene,
        f: f32,
        replacing: Option<(usize, &'a Links)>,
        priority: &[usize],
    ) -> Self {
        let n = s.actors.len();
        let assignments: Vec<_> = s
            .actors
            .iter()
            .enumerate()
            .map(|(slot, a)| {
                replacing
                    .filter(|t| t.0 == slot)
                    .map(|t| t.1)
                    .or_else(|| links(a, f))
            })
            .collect();
        if assignments.iter().all(|m| m.is_none_or(BTreeMap::is_empty)) {
            return Self {
                order: priority_order(n, priority),
                links: assignments,
                rejected: vec![],
            };
        }
        Self::resolve(assignments, priority)
    }

    /// The panel already has the preferred model order. Only allocate a
    /// rank table when an active external parent actually changes that order.
    pub(crate) fn adjusted_model_ranks(
        scene: &'a Scene, frame: f32, priority: &[usize], models: &[usize],
    ) -> Vec<usize> {
        let mut assignments = Vec::new();
        for (index, actor) in scene.actors.iter().enumerate() {
            if let Some(map) = links(actor, frame)
                && map.values().any(|link| link.parent.is_some())
            {
                assignments.resize(index, None);
                assignments.push(Some(map));
            }
        }
        if assignments.is_empty() {
            return Vec::new();
        }
        assignments.resize(scene.actors.len(), None);
        let plan = Self::resolve(assignments, priority);
        let actual = plan.order.iter().copied().filter(|&i| scene.actors[i].accessory.is_empty());
        if actual.clone().eq(models.iter().copied()) {
            return Vec::new();
        }
        let mut ranks = vec![0; scene.actors.len()];
        for (rank, actor) in actual.enumerate() {
            ranks[actor] = rank;
        }
        ranks
    }

    fn resolve(assignments: Vec<Option<&'a Links>>, priority: &[usize]) -> Self {
        let n = assignments.len();
        // WPF visits a priority entry's parents immediately before that
        // entry, without advancing unrelated lower-priority models. Walk
        // iteratively so a chain from a file cannot exhaust the call stack.
        let mut seen = vec![false; n];
        let mut ready = vec![false; n];
        let mut stack = Vec::new();
        let mut order = Vec::with_capacity(n);
        for start in priority.iter().copied().chain(0..n) {
            if start >= n || seen[start] {
                continue;
            }
            stack.push((start, false));
            while let Some((i, finishing)) = stack.pop() {
                if finishing {
                    ready[i] = assignments[i].is_none_or(|map| {
                        map.values()
                            .all(|link| link.parent.is_none_or(|(p, _)| p >= n || ready[p]))
                    });
                    order.push(i);
                } else if !seen[i] {
                    seen[i] = true;
                    stack.push((i, true));
                    if let Some(map) = assignments[i] {
                        for link in map.values().rev() {
                            if let Some((p, _)) = link.parent
                                && p < n
                                && !seen[p]
                            {
                                stack.push((p, false));
                            }
                        }
                    }
                }
            }
        }
        let rejected = ready.into_iter().map(|ok| !ok).collect();
        Self {
            order,
            links: assignments,
            rejected,
        }
    }
    pub(crate) fn dependencies(&self, actors: &[usize]) -> Vec<bool> {
        let mut needed = vec![false; self.order.len()];
        for &actor in actors {
            if let Some(slot) = needed.get_mut(actor) {
                *slot = true;
            }
        }
        // Parents are ordered before their children. One reverse traversal
        // covers shared ancestors and parent switches for the whole scene.
        for &i in self.order.iter().rev() {
            if !needed[i] || self.rejected.get(i) == Some(&true) {
                continue;
            }
            if let Some(links) = self.links[i] {
                for link in links.values() {
                    if let Some((owner, _)) = link.parent
                        && let Some(slot) = needed.get_mut(owner)
                    {
                        *slot = true
                    }
                }
            }
        }
        needed
    }
    pub fn bindings(&self, i: usize, a: &Actor, rigs: &[Skeleton]) -> Bindings {
        let Some(links) = self.links[i].filter(|m| !m.is_empty()) else {
            return vec![];
        };
        if self.rejected[i] {
            return vec![];
        }
        let mut slots = vec![None; a.model.bones.len()];
        for (&index, link) in links {
            let basis = if let Some((p, b)) = link.parent {
                let Some(&joint) = rigs.get(p).and_then(|r| r.get(b)) else {
                    continue;
                };
                joint
            } else {
                Joint::default()
            };
            let binding = Some(Binding {
                transform: basis.then(Joint {
                    p: link.offset,
                    q: link.basis,
                }),
                world_space: link.ground && index >= 0,
            });
            if index == -1 {
                for (b, dest) in a.model.bones.iter().zip(&mut slots) {
                    if b.parent.is_none() {
                        *dest = binding
                    }
                }
            } else if let Some(dest) = slots.get_mut(index as usize) {
                *dest = binding
            }
        }
        slots
    }
}

pub fn validate(s: &Scene) -> Result<()> {
    crate::gaze::validate(s)?;
    crate::target_camera::validate(s)?;
    crate::camera_rig::validate(s)?;
    let valid = |target: Option<(usize, usize)>| {
        target.is_none_or(|(i, b)| {
            s.actors
                .get(i)
                .is_some_and(|a| a.accessory.is_empty() && b < a.model.bones.len())
        })
    };
    let transform = |p: Vec3, q: Quat| {
        p.length_squared().is_finite() && (0.999..1.001).contains(&q.length_squared())
    };
    for key in s.camera.iter().chain(s.rig.cameras.iter().flatten()) {
        ensure!(
            valid(key.parent) && transform(key.mount.offset, key.mount.basis),
            "{} F のカメラの追従設定が不正です",
            key.frame
        )
    }
    let mut total = 0;
    for (i, a) in s.actors.iter().enumerate() {
        for map in a.motion.switches.iter().filter_map(|k| k.parents.as_ref()) {
            total += map.len();
            ensure!(
                map.len() <= 4096 && total <= 1_000_000,
                "外部親が多すぎます"
            );
            for (&child, p) in map {
                ensure!(
                    (child == -1 || (child as usize) < a.model.bones.len())
                        && valid(p.parent)
                        && p.parent.is_none_or(|(id, _)| id != i && !p.ground)
                        && transform(p.offset, p.basis),
                    "外部親のボーンまたは補正値が不正です"
                )
            }
        }
    }
    Ok(())
}
pub(crate) fn mount(
    s: &Scene,
    f: f32,
    get: impl FnMut(usize, usize) -> Option<Joint>,
) -> Joint {
    track_mount(&s.camera, f, get)
}
pub(crate) fn track_mount(
    track: &[CameraKey], f: f32, mut get: impl FnMut(usize, usize) -> Option<Joint>,
) -> Joint {
    let Some((key, _, _)) = scene::between(track, f, |k| k.frame) else {
        return Joint::default();
    };
    let mut base = key.parent.and_then(|(i, b)| get(i, b)).unwrap_or_default();
    if !key.mount.orient {
        base.q = Quat::IDENTITY
    }
    base.then(Joint {
        p: key.mount.offset,
        q: key.mount.basis,
    })
}
pub(crate) fn transform(mut c: scene::Camera, basis: Joint) -> scene::Camera {
    c.target = basis.p + basis.q * c.target;
    if basis.q != Quat::IDENTITY {
        c.rotation = scene::angles((basis.q * scene::rotate(c.rotation)).normalize())
    }
    c
}
pub(crate) fn camera_key(s: &Scene, f: u32) -> CameraKey {
    if let Ok(i) = s.camera.binary_search_by_key(&f, |k| k.frame) {
        return s.camera[i].clone();
    }
    let c = scene::local_view(s, f as f32);
    let mut key = CameraKey {
        frame: f,
        target: c.target,
        rotation: c.rotation,
        distance: c.distance,
        fov: c.fov,
        perspective: c.perspective,
        mmd_ortho: c.mmd_ortho,
        curves: [scene::LINE; 6],
        ..Default::default()
    };
    if let Some((prior, _, _)) = scene::between(&s.camera, f as f32, |k| k.frame) {
        key.mount = prior.mount;
        key.parent = prior.parent;
    }
    key
}
fn upsert(keys: &mut Vec<CameraKey>, item: CameraKey) {
    match keys.binary_search_by_key(&item.frame, |k| k.frame) {
        Ok(i) => keys[i] = item,
        Err(i) => keys.insert(i, item),
    }
}
fn record_camera(d: &mut Document, update: impl FnOnce(&mut Vec<CameraKey>)) {
    let mut before = d.snapshot();
    if d.target != crate::track::Target::Camera {
        before.channels.push((
            crate::track::Target::Camera,
            crate::track::Keys::Camera(d.scene.camera.clone()),
        ));
    }
    update(&mut d.scene.camera);
    d.leave_work_orbit();
    d.commit(before);
}
pub(crate) fn hooked(k: &CameraKey) -> bool {
    k.parent.is_some() || k.mount.offset != Vec3::ZERO || k.mount.basis != Quat::IDENTITY
}
pub fn camera_motion(d: &Document) -> Result<crate::motion::Motion> {
    if !d.scene.lights.is_empty() { d.scene.require_vmd_light()?; }
    let s = &d.scene;
    ensure!(
        crate::target_camera::active(s,s.rig.camera) || !s.camera.is_empty() || !s.lights.is_empty() || !s.shadows.is_empty(),
        "カメラ、ライトまたはセルフ影のキーを登録してください"
    );
    let camera = if crate::target_camera::active(s,s.rig.camera) || s.camera.iter().any(hooked) {
        bake_camera(d, 0, s.end)?
    } else {
        s.camera.clone()
    };
    Ok(crate::motion::Motion {
        name: "カメラ・照明".into(),
        camera,
        lights: s.lights.clone(),
        shadows: s.shadows.clone(),
        ..Default::default()
    })
}
fn bake_camera(d: &Document, from: u32, to: u32) -> Result<Vec<CameraKey>> {
    sample_camera(
        &d.scene,
        d.cache.clone(),
        d.version,
        &d.physics,
        from..=to,
        CameraSamples::Edited(None),
        |_| true,
    )
}
// Include parents that become active later in the shot. Their dynamics must
// run from zero even if the camera first attaches near the end of the shot.
fn camera_actors(s: &Scene, to: u32) -> Vec<usize> {
    sampling_actors(s, to, &[], [s.rig.camera])
}

// Simulate all parents from frame zero, including ones that affect only a later shot.
fn output_actors(s: &Scene, to: u32) -> Vec<usize> {
    let mut cameras = BTreeSet::from([s.rig.output_at(0)]);
    cameras.extend(s.rig.cuts.range(..=to).map(|(_, &id)| id));
    let mut actors = sampling_actors(s, to, &[], cameras);
    // Gaze targets are sampled before applying any gaze rotations.
    if !s.rig.gaze.is_empty() {
        let mut extra = Vec::new();
        for &id in &actors {
            if crate::gaze::vmd::active(s, id) {
                extra.extend(crate::gaze::vmd::dependencies(s, id));
            }
        }
        actors.extend(extra);
        actors.sort_unstable();
        actors.dedup();
    }
    actors
}

/// The output camera can change during gaze tracking. Include all of its
/// possible mounts and targets, and the external parents of every dependency.
pub(crate) fn sampling_actors(
    s: &Scene, to: u32, models: &[usize], cameras: impl IntoIterator<Item = usize>,
) -> Vec<usize> {
    let mut needed = vec![false; s.actors.len()];
    let mut pending = Vec::new();
    let add = |actor: usize, needed: &mut [bool], pending: &mut Vec<usize>| {
        if let Some(seen) = needed.get_mut(actor) && !*seen {
            *seen = true;
            pending.push(actor);
        }
    };
    for &id in models {
        add(id, &mut needed, &mut pending);
    }
    for camera in cameras {
        crate::target_camera::dependencies(s, camera, |id| add(id, &mut needed, &mut pending));
        for (index, key) in s.camera_track(camera).iter().enumerate() {
            if index > 0 && key.frame > to { break; }
            if let Some((owner, _)) = key.parent {
                add(owner, &mut needed, &mut pending);
            }
        }
    }
    while let Some(i) = pending.pop() {
        for key in &s.actors[i].motion.switches {
            if key.frame > to { break; }
            if let Some(links) = &key.parents {
                for link in links.values() {
                    if let Some((owner, _)) = link.parent {
                        add(owner, &mut needed, &mut pending);
                    }
                }
            }
        }
    }
    needed.iter().enumerate().filter_map(|(i, &keep)| keep.then_some(i)).collect()
}

pub(crate) enum CameraSamples<'a> {
    Edited(Option<&'a [CameraKey]>),
    Output,
}

/// Advance from frame zero for physics and rotation continuity. A sparse
/// export retains only authored keys so the memory cost of a short
/// selection does not grow with the duration between its endpoints.
pub(crate) fn sample_camera(
    s: &Scene,
    cache: crate::physics::Cache,
    version: u64,
    physics: &crate::physics::Options,
    range: std::ops::RangeInclusive<u32>,
    samples: CameraSamples<'_>,
    mut step: impl FnMut(u32) -> bool,
) -> Result<Vec<CameraKey>> {
    let (from, to) = range.into_inner();
    ensure!(
        from <= to && to <= s.end && to <= 180_000,
        "カメラの追従を変換できるのは180,000 Fまでです"
    );
    validate(s)?;
    let output = matches!(samples, CameraSamples::Output);
    let (selected, actors) = match samples {
        CameraSamples::Edited(selected) => (selected, camera_actors(s, to)),
        CameraSamples::Output => {
            s.rig.validate()?;
            (None, output_actors(s, to))
        }
    };
    let count = selected.map_or((to - from + 1) as usize, |keys| keys.len());
    let mut keys = Vec::with_capacity(count);
    let mut sample = cache.camera_frames(s, version, physics, &actors);
    let mut prior = Vec3::ZERO;
    let mut previous = None;
    for f in 0..=to {
        ensure!(step(f), "カメラの追従変換を中止しました");
        let at = f as f32;
        let mut rig = if actors.is_empty() { Vec::new() } else { sample(at) };
        if !rig.is_empty() { crate::gaze::apply(s, at, &mut rig); }
        let index = if output { s.rig.output_at(f) } else { s.rig.camera };
        if previous != Some(index) {
            prior = Vec3::ZERO;
            previous = Some(index);
        }
        let track = s.camera_track(index);
        let basis = track_mount(track, at, |i, b| rig.get(i)?.get(b).copied());
        let local = scene::sample_view(s, at, index);
        let mut c = crate::target_camera::evaluate(s, index, at, transform(local,basis),
            |i,b| rig.get(i)?.get(b).copied());
        if output && !c.perspective && !c.mmd_ortho {
            // VMD uses the visible width as distance. Older scenes used vertical FOV.
            c.distance *= 2. * c.half_height_ratio(c.aspect) * c.aspect;
            c.mmd_ortho = true;
        }
        let mut rotation = c.rotation;
        if crate::target_camera::active(s, index) || basis.q != Quat::IDENTITY || prior != Vec3::ZERO {
            if let Ok(i) = track.binary_search_by_key(&f, |k| k.frame)
                && i > 0
                && track[i - 1].frame + 1 == f
            {
                prior = Vec3::ZERO
            }
            let reference = local.rotation + prior;
            let tau = std::f32::consts::TAU;
            rotation += ((reference - rotation) / tau).round() * tau;
        }
        prior = rotation - local.rotation;
        if f >= from {
            let curves = if let Some(source) = selected {
                let Some(key) = source.get(keys.len()).filter(|k| k.frame == f) else {
                    continue;
                };
                key.curves
            } else {
                [scene::LINE; 6]
            };
            keys.push(CameraKey {
                frame: f,
                target: c.target,
                rotation,
                distance: c.distance,
                fov: c.fov,
                perspective: c.perspective,
                mmd_ortho: c.mmd_ortho,
                curves,
                ..Default::default()
            })
        }
    }
    ensure!(keys.len() == count, "選択したカメラの時刻が不正です");
    Ok(keys)
}
/// Camera workers need the parent hierarchy and simulation inputs, but no
/// vertex buffers, textures or material data. Keep the scene's frame space.
pub(crate) fn camera_snapshot(source: &Scene) -> Scene {
    let mut scene = crate::ui::dynamics_panel::freeze_task::animation(source);
    scene.camera.clone_from(&source.camera);
    scene.rig.clone_from(&source.rig);
    scene.width = source.width;
    scene.height = source.height;
    for (actor, original) in scene.actors.iter_mut().zip(&source.actors) {
        actor.motion.hidden_all = original.motion.hidden_all;
        actor.motion.overlays.clone_from(&original.motion.overlays);
        actor.motion.phrases.clone_from(&original.motion.phrases);
    }
    scene
}

/// Owned by the worker. Keep the editor and its live physics solver on
/// the UI thread, and only return a complete replacement camera track.
pub(crate) struct CameraBake {
    scene: Scene,
    cache: crate::physics::Cache,
    version: u64,
    physics: crate::physics::Options,
    start: u32,
    last: u32,
}
impl CameraBake {
    pub(crate) fn new(d: &Document) -> Result<Self> {
        ensure!(
            d.start <= d.last && d.last <= d.scene.end && d.last <= 180_000,
            "カメラの追従を変換できるのは180,000 Fまでです"
        );
        Ok(Self {
            scene: camera_snapshot(&d.scene),
            cache: d.cache.clone(),
            version: d.version,
            physics: d.physics.clone(),
            start: d.start,
            last: d.last,
        })
    }

    pub(crate) fn compute(mut self, step: impl FnMut(u32) -> bool) -> Result<Vec<CameraKey>> {
        let (a, b) = (self.start, self.last);
        // Bake only the external parent. The camera target stays editable.
        self.scene.rig.targets.clear();
        self.scene.rig.motion.clear();
        let s = &self.scene;
        ensure!(
            s.camera.iter().any(|k| k.frame >= a && k.frame <= b && hooked(k))
                || hooked(&camera_key(s, a)),
            "再生範囲に追従設定がありません"
        );
        let baked = sample_camera(s, self.cache, self.version, &self.physics, a..=b, CameraSamples::Edited(None), step)?;
        // Sample both neighbors from the original local camera before editing.
        let left = (a > 0).then(|| camera_key(s, a - 1));
        let right = (b < s.end).then(|| camera_key(s, b + 1));
        let mut keys = self.scene.camera;
        for key in [left, right].into_iter().flatten() {
            upsert(&mut keys, key);
        }
        let start = keys.partition_point(|k| k.frame < a);
        let end = keys.partition_point(|k| k.frame <= b);
        keys.splice(start..end, baked);
        Ok(keys)
    }
}

pub(crate) fn apply_camera_bake(d: &mut Document, keys: Vec<CameraKey>) {
    record_camera(d, |lane| *lane = keys);
}
pub fn assign_camera(d: &mut Document, target: Option<(usize, usize)>) -> Result<()> {
    if let Some((i, b)) = target {
        ensure!(d.scene.actors.get(i).is_some_and(|a|
            a.accessory.is_empty() && b < a.model.bones.len()), "追従先ボーンがありません");
    }
    let mut key = camera_key(&d.scene, d.frame);
    // Attaching in local coordinates does not need the current pose. When
    // both mounts are static, even a keep-world edit only needs the offset.
    let compensation = if d.parenting.keep && (target.is_some() || key.parent.is_some()) {
        let f = d.frame as f32;
        let rig = d.cache.rigs(&d.scene, f, d.version, &d.physics, false, true);
        let previous = mount(&d.scene, f, |i, b| rig.get(i)?.get(b).copied());
        let mut anchor = target.map_or(Joint::default(), |(i, b)| rig[i][b]);
        if !d.parenting.orient {
            anchor.q = Quat::IDENTITY;
        }
        anchor.inverse().then(previous)
    } else if d.parenting.keep {
        Joint { p: key.mount.offset, q: key.mount.basis }
    } else {
        Joint::default()
    };
    key.parent = target;
    key.mount = CameraMount {
        orient: d.parenting.orient || target.is_none(),
        offset: compensation.p,
        basis: compensation.q,
    };
    let mode = d.timeline.camera_insertion;
    record_camera(d, |keys| crate::track::put_camera_mount(keys, key, mode));
    if d.target == crate::track::Target::Camera {
        d.sel = [d.frame].into();
        d.timeline.group = [(d.target.clone(), d.sel.clone())].into();
    }
    Ok(())
}
pub fn child(d: &Document) -> Option<(usize, i32)> {
    match &d.target {
        crate::track::Target::Camera
        | crate::track::Target::Light
        | crate::track::Target::Accessory(_) => None,
        crate::track::Target::Bone(i, n) if !d.parenting.root => {
            let bone = d
                .scene
                .actors
                .get(*i)?
                .model
                .bones
                .iter()
                .position(|b| b.name == *n)?;
            Some((*i, bone as i32))
        }
        _ => d
            .scene
            .actors
            .get(d.actor)
            .filter(|a| a.accessory.is_empty())
            .map(|_| (d.actor, -1)),
    }
}

fn snapshot(switches: &mut Vec<SwitchKey>, frame: u32, assignments: Links) {
    let i = match switches.binary_search_by_key(&frame, |k| k.frame) {
        Ok(i) => i,
        Err(i) => {
            let mut key = SwitchKey {
                frame,
                visible: true,
                parent_only: true,
                ..Default::default()
            };
            if let Some(prev) = switches[..i].iter().rev().find(|k| !k.parent_only) {
                key.visible = prev.visible;
            }
            switches.insert(i, key);
            i
        }
    };
    switches[i].parents = Some(assignments);
}

fn changed(d: &mut Document, actor: usize, old: Vec<SwitchKey>, before: crate::edit::Edit) {
    d.commit(before);
    let next = d.scene.actors[actor].motion.switches.clone();
    let history = &mut d.parenting.history;
    history.insert(d.changed, (actor, old, next));
    while history.len() > crate::edit::HISTORY_LIMIT {
        history.pop_first();
    }
}
/// Transferring multiple tracks can introduce a cycle only when a new
/// dependency takes effect. Sample each such time with all simultaneous
/// changes already in place. Visibility-only keys are sparse in PMM.
pub(crate) fn validate_cycles(s: &Scene) -> Result<()> {
    let mut frames = BTreeSet::new();
    for actor in &s.actors {
        let mut prior = BTreeSet::new();
        for k in &actor.motion.switches {
            let Some(links) = &k.parents else { continue };
            let parents = links
                .values()
                .filter_map(|link| link.parent.map(|(i, _)| i))
                .collect::<BTreeSet<_>>();
            if !parents.is_subset(&prior) {
                frames.insert(k.frame);
            }
            prior = parents;
        }
    }
    for f in frames {
        let plan = Plan::new(s, f as f32, None);
        ensure!(
            !plan.rejected.iter().any(|&reject| reject),
            "{f} Fでモデル間の親参照が循環します"
        );
    }
    Ok(())
}
fn check_cycle(d: &Document, i: usize, proposed: &Links) -> Result<()> {
    let until = d.scene.actors[i]
        .motion
        .switches
        .iter()
        .find(|k| k.frame > d.frame && k.parents.is_some())
        .map_or(d.scene.end.saturating_add(1), |k| k.frame);
    let times = d
        .scene
        .actors
        .iter()
        .flat_map(|a| &a.motion.switches)
        .filter(|k| {
            k.frame > d.frame
                && k.frame < until
                && k.parents.as_ref().is_some_and(|m| !m.is_empty())
        })
        .map(|k| k.frame)
        .chain([d.frame])
        .collect::<BTreeSet<_>>();
    for f in times {
        let plan = Plan::new(&d.scene, f as f32, Some((i, proposed)));
        ensure!(
            plan.rejected.get(i) != Some(&true),
            "{f} Fでモデル間の親参照が循環します。別の親を選んでください"
        )
    }
    Ok(())
}

pub fn assign_external(
    d: &mut Document,
    target: Option<(usize, usize)>,
    ground: bool,
) -> Result<()> {
    assign_external_mode(d, target, ground, d.parenting.keep)
}

pub(crate) fn detach_external(d: &mut Document, keep: bool) -> Result<()> {
    assign_external_mode(d, None, false, keep)
}

fn assign_external_mode(
    d: &mut Document,
    target: Option<(usize, usize)>,
    ground: bool,
    keep: bool,
) -> Result<()> {
    let (i, slot) = child(d).context("対象ボーンを選択してください")?;
    let f = d.frame as f32;
    let mut map = links(&d.scene.actors[i], f).cloned().unwrap_or_default();
    let old = map.remove(&slot);
    if target.is_none() && !ground && old.is_none() {
        return Ok(());
    }
    let add = target.is_some() || ground || keep;
    if add {
        map.insert(
            slot,
            ParentLink {
                parent: target,
                ground,
                ..Default::default()
            },
        );
    }
    ensure!(map.len() <= 4096, "外部親は同時に4,096本までです");
    if let Some((p, b)) = target {
        ensure!(
            p != i
                && d.scene
                    .actors
                    .get(p)
                    .is_some_and(|a| a.accessory.is_empty() && b < a.model.bones.len()),
            "別モデルのボーンを選択してください"
        );
        check_cycle(d, i, &map)?;
    }
    let before = d.snapshot();
    let saved = d.scene.actors[i].motion.switches.clone();
    if add {
        let desired = if keep {
            let rigs = d.cache.rigs(&d.scene, f, d.version, &d.physics, false, true);
            let anchor = target.map_or(Joint::default(), |(p, b)| rigs[p][b]);
            let world = if slot < 0 {
                old.as_ref().map(|link| {
                    link.parent.and_then(|(p, b)| rigs.get(p)?.get(b).copied())
                        .unwrap_or_default()
                        .then(Joint { p: link.offset, q: link.basis })
                }).unwrap_or_default()
            } else {
                rigs[i][slot as usize]
            };
            anchor.inverse().then(world)
        } else {
            Joint::default()
        };
        let local = if slot < 0 {
            Joint::default()
        } else {
            // The new cut may change which local key is held on this frame.
            // Evaluate an identity parent in the proposed space before
            // computing the adjustment that keeps the old world pose.
            let mut preview = map.clone();
            preview.insert(
                slot,
                ParentLink {
                    ground,
                    ..Default::default()
                },
            );
            // bone_sample must see the actual new switch. Neutralize only the
            // spatial binding in the plan, not the key used for sampling.
            snapshot(&mut d.scene.actors[i].motion.switches, d.frame, map.clone());
            let plan = Plan::new(&d.scene, f, Some((i, &preview)));
            scene::walk_with_plan(&d.scene, f, Some(&[i]), None, plan, |_, _, _| {})[i][slot as usize]
        };
        let adjust = desired.then(local.inverse());
        if let Some(link) = map.get_mut(&slot) {
            link.offset = if adjust.p.length_squared() < 1e-12 {
                Vec3::ZERO
            } else {
                adjust.p
            };
            link.basis = if adjust.q.xyz().length_squared() < 1e-12 {
                Quat::IDENTITY
            } else {
                adjust.q
            };
        }
    }
    snapshot(&mut d.scene.actors[i].motion.switches, d.frame, map);
    changed(d, i, saved, before);
    Ok(())
}
pub fn assign_accessory(d: &mut Document, target: Option<(usize, usize)>) -> Result<()> {
    let crate::track::Target::Accessory(i) = d.target else {
        bail!("アクセサリを選択してください")
    };
    let f = d.frame;
    let source = &d.scene.actors.get(i).context("アクセサリが見つかりません")?.accessory;
    ensure!(!source.is_empty(), "アクセサリのキーがありません");
    let mut key = if let Some(draft) = d.pending_accessory(i) {
        d.validate_accessory_draft(i, draft)?;
        draft.clone()
    } else {
        crate::track::accessory_at(source, f)
    };
    if let Some((p, b)) = target {
        ensure!(p != i && d.scene.actors.get(p).is_some_and(|actor|
            actor.accessory.is_empty() && b < actor.model.bones.len()), "親ボーンがありません");
    }
    if key.parent != target && d.parenting.keep {
        // Preserve the endpoint in the outgoing parent's coordinates. In
        // particular, no new visible key is needed just before the cut.
        let previous = source.partition_point(|k| k.frame < f).checked_sub(1).map(|i| &source[i]);
        let before = previous.and_then(|a| {
            if a.parent == key.parent { Some((key.pos, key.rotation)) } else { key.incoming }
        });
        let back = previous.is_some_and(|a| a.parent == target);
        let rigs = d.work_rigs();
        let frame = |slot: Option<(usize, usize)>| {
            slot.and_then(|(i, b)| rigs.get(i)?.get(b).copied()).unwrap_or_default()
        };
        let world = frame(key.parent).then(Joint { p: key.pos, q: scene::rotate(key.rotation) });
        let base = frame(target);
        let t = base.inverse().then(world);
        let reference = before.filter(|_| back).map_or(key.rotation, |v| v.1);
        let principal = scene::angles(t.q);
        let turn = std::f32::consts::TAU;
        let wrap = |e: Vec3| e + ((reference - e) / turn).round() * turn;
        // YXZ has two equivalent triples. Prefer the one nearest the
        // authored angles, especially when switching close to +/-90 degrees.
        let pi = std::f32::consts::PI;
        let a = wrap(principal);
        let b = wrap(Vec3::new(pi - principal.x, principal.y + pi, principal.z + pi));
        key.rotation = if b.distance_squared(reference) < a.distance_squared(reference) { b } else { a };
        key.pos = t.p;
        if let Some((p, r)) = before.filter(|_| back) {
            // Avoid accumulating roundoff or whole turns when relinking to
            // the previous parent. Never discard a deliberate pose change.
            let original = base.then(Joint { p, q: scene::rotate(r) });
            if original.same_placement(world) {
                key.pos = p;
                key.rotation = r;
            }
        }
        key.incoming = before.filter(|_| !back);
    } else if key.parent != target {
        key.incoming = None;
    }
    key.parent = target;
    let before = d.snapshot();
    crate::track::put_accessory_frame(&mut d.scene.actors[i].accessory, key);
    d.draft.accessories.remove(&i);
    d.select_pose_keys([d.target.clone()].into());
    d.commit(before);
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        model::{Bone, Model},
        track::Target,
    };

    fn two_models() -> Document {
        let mut scene = scene::blank();
        scene.end = 3;
        for pos in [Vec3::Y, 2.0 * Vec3::X] {
            scene.actors.push(Actor {
                model: Model {
                    bones: vec![Bone {
                        name: "対象".into(),
                        pos,
                        ..Default::default()
                    }],
                    hierarchy: vec![0],
                    ..Default::default()
                },
                motion: Default::default(),
                accessory: vec![],
            });
        }
        scene.camera.push(CameraKey {
            target: Vec3::ZERO,
            distance: -42.,
            fov: 32.,
            perspective: true,
            curves: [scene::LINE; 6],
            ..Default::default()
        });
        Document::new(scene, None)
    }

    #[test]
    fn accessory_keeps_prior_motion_when_parent_changes_and_round_trips() -> Result<()> {
        use crate::motion::AccessoryKey;
        let mut d = two_models();
        d.scene.end = 70;
        let start = AccessoryKey { scale: 1., opacity: 1., ..Default::default() };
        d.scene.actors.push(Actor {
            model: Model::default(), motion: Default::default(), accessory: vec![start.clone()],
        });
        d.seek(50);
        d.choose(Target::Accessory(2));
        d.parenting.keep = true;
        assign_accessory(&mut d, Some((1, 0)))?;
        let keys = &d.scene.actors[2].accessory;
        assert_eq!(keys.len(), 2);
        assert_eq!(keys[1].incoming, Some((start.pos, start.rotation)));
        assert!(keys[1].pos.length() > 1.);
        for frame in [1., 25., 49., 49.5, 50.] {
            let (p, q, _) = d.evaluated(frame, false)[2].x_transform.unwrap();
            assert!(p.length() < 1e-6 && q.w.abs() > 0.999999);
        }
        let loaded: AccessoryKey = serde_json::from_value(serde_json::to_value(&d.scene.actors[2].accessory[1])?)?;
        assert_eq!(loaded.incoming, Some((start.pos, start.rotation)));
        assign_accessory(&mut d, None)?;
        let unbound = &d.scene.actors[2].accessory[1];
        assert_eq!((unbound.pos, unbound.rotation, unbound.incoming), (start.pos, start.rotation, None));
        d.history(false);
        assert_eq!(d.scene.actors[2].accessory[1], loaded);
        Ok(())
    }

    #[test]
    fn accessory_parent_keeps_displayed_drafts_turns_and_split_timing() -> Result<()> {
        use crate::{motion::AccessoryKey, track::split_bezier};
        let mut d = two_models();
        d.scene.end = 20;
        let curves = [[53, 0, 74, 127], [23, 13, 89, 123], [5, 42, 40, 84], [32, 2, 91, 118]];
        let start = AccessoryKey {
            parent: Some((0, 0)), scale: 1., opacity: 1., shadow: true,
            rotation: Vec3::Y * std::f32::consts::TAU, ..Default::default()
        };
        let end = AccessoryKey {
            frame: 20, pos: Vec3::Z, rotation: start.rotation + Vec3::Y * 0.4,
            curves, scale: 3., opacity: 0.5, ..start.clone()
        };
        let before = vec![start, end];
        d.scene.actors.push(Actor {
            model: Model::default(), motion: Default::default(), accessory: before.clone(),
        });
        d.seek(10);
        d.draft.manual = true;
        d.draft.frame = 10;
        d.draft.changes.insert((1, "対象".into()), BoneKey {
            frame: 10, pos: Vec3::Y * 4., rot: Quat::from_rotation_y(0.5),
            ..Default::default()
        });
        d.choose(Target::Accessory(2));
        d.modify_value(0, 3.5);
        let (pos, rot, scale) = d.evaluated(10., false)[2].x_transform.unwrap();
        assert!(assign_accessory(&mut d, Some((1, 99))).is_err());
        assert_eq!(d.draft_count(), 2);
        assert_eq!(d.scene.actors[2].accessory, before);
        d.parenting.keep = true;
        assign_accessory(&mut d, Some((1, 0)))?;
        assert_eq!(d.sel, BTreeSet::from([10]));
        assert_eq!(d.draft_count(), 1);
        assert!(d.pending_accessory(2).is_none());
        let poses = d.evaluated(10., false);
        let (next, q, size) = poses[2].x_transform.unwrap();
        assert!(next.distance(pos) < 1e-5 && rot.dot(q).abs() > 0.99999);
        assert_eq!(size, scale);
        assert_eq!(poses[2].opacity, 0.75);
        assert!(poses[2].cast);
        let lane = &d.scene.actors[2].accessory;
        assert_eq!(lane[1].parent, Some((1, 0)));
        assert!(lane[1].rotation.y > 5.);
        for (i, curve) in curves.into_iter().enumerate() {
            assert_eq!((lane[1].curves[i], lane[2].curves[i]), split_bezier(curve, 0.5));
        }
        d.history(false);
        assert_eq!(d.scene.actors[2].accessory, before);
        Ok(())
    }

    #[test]
    fn camera_export_keeps_late_dynamic_parents_and_skips_unrelated_actors() -> Result<()> {
        let mut d = two_models();
        let s = &mut d.scene;
        s.end = 20;
        for _ in 0..2 {
            s.actors.push(s.actors[1].clone());
        }
        // 0 follows 1, whose parent changes to 2 at frame 8. Model 3 has
        // its own simulation but no path to the camera in the exported span.
        for i in [2, 3] {
            let a = &mut s.actors[i];
            a.model.bones[0].pos = Vec3::Y * 14.;
            a.model.bodies.push(crate::model::Body {
                bone: Some(0), position: a.model.bones[0].pos,
                size: Vec3::splat(0.2), mass: 1., mode: 1, ..Default::default()
            });
        }
        let follow = |owner: usize, frame| SwitchKey {
            frame, visible: true,
            parents: Some([(0, ParentLink {
                parent: Some((owner, 0)), basis: Quat::IDENTITY, ..Default::default()
            })].into()),
            ..Default::default()
        };
        s.actors[0].motion.switches = vec![follow(1, 0)];
        s.actors[1].motion.switches = vec![follow(2, 8)];
        let start = s.camera[0].clone();
        s.camera.push(CameraKey { frame: 4, parent: Some((0, 0)), ..start.clone() });
        s.camera.push(CameraKey { frame: 18, parent: Some((3, 0)), ..start });
        assert!(camera_actors(s, 3).is_empty());
        assert_eq!(camera_actors(s, 6), [0, 1]);
        let ids = camera_actors(s, 16);
        assert_eq!(ids, [0, 1, 2]);
        for frozen in [false, true] {
            let mut cache = crate::physics::Cache::default();
            if frozen {
                cache.freeze(s, 5, 11, 0, &d.physics)?;
            }
            let exported = sample_camera(s, cache.clone(), 0, &d.physics, 0..=16, CameraSamples::Edited(None), |_| true)?;
            let mut reduced = cache.clone().camera_frames(s, 0, &d.physics, &ids);
            for f in 0..=16 {
                let at = f as f32;
                let full = cache.rigs(s, at, 0, &d.physics, false, true);
                let part = reduced(at);
                assert!(part[3].is_empty());
                for &id in &ids {
                    assert_eq!(part[id][0].p, full[id][0].p);
                    assert_eq!(part[id][0].q, full[id][0].q);
                }
                let reference = transform(scene::local_view(s, at), mount(s, at, |i, j| Some(full[i][j])));
                assert_eq!(exported[f].target, reference.target);
                assert_eq!(exported[f].rotation, reference.rotation);
            }
            assert_ne!(exported[7].target, exported[8].target);
        }
        Ok(())
    }

    #[test]
    fn camera_snapshot_omits_geometry_and_preserves_mounted_motion() -> Result<()> {
        let mut d = two_models();
        d.scene.actors[0].model.vertices.push(Default::default());
        d.scene.actors[1].motion.hidden_all = true;
        d.scene.camera[0].parent = Some((0, 0));
        d.scene.camera[0].mount.offset = Vec3::X;
        d.scene.actors[0].motion.bones.insert(
            "対象".into(),
            vec![
                crate::motion::BoneKey { curves: [scene::LINE; 4], ..Default::default() },
                crate::motion::BoneKey {
                    frame: 3,
                    pos: Vec3::Y,
                    curves: [scene::LINE; 4],
                    ..Default::default()
                },
            ],
        );
        let snapshot = camera_snapshot(&d.scene);
        assert!(snapshot.actors[0].model.vertices.is_empty());
        assert!(snapshot.actors[1].motion.hidden_all);
        let keys = sample_camera(
            &snapshot, d.cache.clone(), d.version, &d.physics, 0..=3, CameraSamples::Edited(None), |_| true,
        )?;
        assert_ne!(keys[0].target, keys[3].target);
        assert_eq!(keys, bake_camera(&d, 0, 3)?);
        Ok(())
    }

    #[test]
    fn camera_mount_splits_all_lanes_and_keeps_manual_or_existing_curves() -> Result<()> {
        use crate::track::{Insertion, split_bezier};
        for mode in [Insertion::Split, Insertion::Linear] {
            let mut d = two_models();
            d.scene.end = 30;
            let curves = [
                [53, 0, 74, 127], [23, 13, 89, 123], [5, 42, 40, 84],
                [32, 2, 91, 118], [20, 0, 89, 127], [12, 39, 65, 112],
            ];
            d.scene.camera.push(CameraKey {
                frame: 30, target: Vec3::new(2., 6., 4.),
                rotation: Vec3::new(0.1, -0.4, 0.2),
                distance: -20., fov: 50., perspective: false, curves,
                ..Default::default()
            });
            d.choose(Target::Camera);
            d.seek(12);
            d.parenting.keep = true;
            d.timeline.camera_insertion = mode;
            let before = d.scene.camera.clone();
            let original = scene::local_view(&d.scene, 12.);
            assign_camera(&mut d, Some((0, 0)))?;
            assert_eq!(d.sel, BTreeSet::from([12]));
            assert_eq!(d.timeline.group[&Target::Camera], d.sel);
            let keys = &d.scene.camera;
            assert_eq!(keys.len(), 3);
            assert_eq!(keys[1].target, original.target);
            assert_eq!(keys[1].rotation, original.rotation);
            assert_eq!(keys[1].distance, original.distance);
            assert_eq!(keys[1].fov, original.fov);
            assert!(keys[1].perspective);
            assert!(!keys[2].perspective);
            for (axis, curve) in curves.into_iter().enumerate() {
                let expected = if mode == Insertion::Split {
                    split_bezier(curve, 0.4)
                } else {
                    (scene::LINE, curve)
                };
                assert_eq!((keys[1].curves[axis], keys[2].curves[axis]), expected);
            }
            let attached = keys.clone();
            assign_camera(&mut d, None)?;
            assert_eq!(d.scene.camera[1].curves, attached[1].curves);
            assert_eq!(d.scene.camera[2], attached[2]);
            d.history(false);
            assert_eq!(d.scene.camera, attached);
            d.history(false);
            assert_eq!(d.scene.camera, before);
        }
        Ok(())
    }

    #[test]
    fn camera_bake_cancels_before_commit_and_undo_restores_local_keys() -> Result<()> {
        fn require_send<T: Send>() {}
        require_send::<CameraBake>();
        let mut d = two_models();
        d.scene.end = 6;
        d.scene.camera[0].parent = Some((0, 0));
        d.choose(Target::Camera);
        d.start = 2;
        d.last = 4;
        let before = d.scene.camera.clone();
        let cancelled = CameraBake::new(&d)?.compute(|f| f < 3);
        assert!(cancelled.is_err());
        assert_eq!(d.scene.camera, before);
        assert!(d.undo.is_empty());

        let keys = CameraBake::new(&d)?.compute(|_| true)?;
        assert_eq!(keys.len(), 6);
        assert_eq!(keys[0], before[0]);
        assert_eq!(keys[1], camera_key(&d.scene, 1));
        assert_eq!(&keys[2..5], bake_camera(&d, 2, 4)?.as_slice());
        assert_eq!(keys[5], camera_key(&d.scene, 5));
        assert_eq!(d.scene.camera, before);
        apply_camera_bake(&mut d, keys);
        assert_eq!(d.undo.len(), 1);
        assert!(!hooked(&d.scene.camera[2]));
        d.history(false);
        assert_eq!(d.scene.camera, before);
        Ok(())
    }

    #[test]
    fn solver_indices_follow_keyed_parents_and_skipped_targets() -> Result<()> {
        let mut d = two_models();
        let third = d.scene.actors[1].clone();
        d.scene.actors.push(third);
        for a in &mut d.scene.actors {
            a.model.bones.resize_with(32, Bone::default);
            a.model.hierarchy = (0..32).collect();
        }
        d.choose(Target::Bone(0, "対象".into()));
        d.parenting.root = true;
        d.parenting.keep = false;
        assign_external(&mut d, Some((1, 0)), false)?;
        d.scene.actors[0].motion.switches[0].frame = 1;
        for (f, expected) in [(0.5, [1, 0, 1]), (1., [1, 1, 1])] {
            let mut counts = [0; 3];
            let targets = Some(&[0, 2][..]);
            let solved = scene::walk_solvers(&d.scene, f, targets, &mut counts, None,
                |_, _, _, count, _| *count += 1);
            let serial = scene::walk_subset(&d.scene, f, targets, |_, _, _| {});
            assert_eq!(counts, expected);
            let mut rows = vec![Vec::new(); counts.len()];
            scene::walk_solvers(&d.scene, f, targets, &mut counts, Some(&mut rows),
                |_, _, rig, _, row| row.unwrap().extend_from_slice(rig));
            for (row, rig) in rows.iter().zip(&serial) {
                assert_eq!(row.as_slice(), &rig[..]);
            }
            for (a, b) in solved.iter().zip(&serial) {
                assert_eq!(a.len(), b.len());
                for (p, q) in a.iter().zip(b.iter()) {
                    assert_eq!(p.p, q.p);
                    assert_eq!(p.q, q.q);
                }
            }
        }
        Ok(())
    }

    #[test]
    fn parent_order_cycle_and_camera_bake() -> Result<()> {
        let mut d = two_models();
        d.scene.calculation_order = vec![2, 0, 1];
        let third = d.scene.actors[0].clone();
        d.scene.actors.push(third);
        assert_eq!(Plan::new(&d.scene, 0., None).order, [2, 0, 1]);
        let ranks = |scene: &Scene| {
            Plan::adjusted_model_ranks(scene, 0., &scene.calculation_order, &[2, 0, 1])
        };
        assert!(ranks(&d.scene).is_empty());
        assert_eq!(Plan::with_order(&d.scene, 0., None, &[2, 8, 2]).order, [2, 0, 1]);
        d.choose(Target::Bone(0, "対象".into()));
        d.parenting.root = true;
        d.parenting.keep = false;
        assign_external(&mut d, Some((1, 0)), false)?;
        assert_eq!(Plan::new(&d.scene, 0., None).order, [2, 1, 0]);
        assert_eq!(ranks(&d.scene), [2, 1, 0]);
        assert!(Plan::adjusted_model_ranks(&d.scene, 0., &[1, 0, 2], &[1, 0, 2]).is_empty());
        validate_cycles(&d.scene)?;
        let mut invalid = d.scene.clone();
        let mut link = invalid.actors[0].motion.switches[0].clone();
        link.frame = 2;
        link.parents.as_mut().unwrap().get_mut(&-1).unwrap().parent = Some((0, 0));
        invalid.actors[1].motion.switches.push(link);
        assert!(validate_cycles(&invalid).is_err());
        let expected = Vec3::new(2., 1., 0.);
        assert_eq!(scene::pose(&d.scene, 0.)[0].joints[0], expected);
        d.choose(Target::Bone(1, "対象".into()));
        let revision = d.changed;
        assert!(assign_external(&mut d, Some((0, 0)), false).is_err());
        assert_eq!(d.changed, revision);
        d.choose(Target::Camera);
        assign_camera(&mut d, Some((0, 0)))?;
        let poses = scene::pose(&d.scene, 0.);
        assert_eq!(scene::view_with_pose(&d.scene, 0., &poses).target, expected);
        let export = camera_motion(&d)?;
        assert_eq!(export.camera.len(), 4);
        assert!(
            export
                .camera
                .iter()
                .all(|k| k.parent.is_none() && k.target == expected)
        );
        assert_eq!(d.scene.camera[0].parent, Some((0, 0)));
        d.history(false);
        assert_eq!(d.scene.camera[0].parent, None);
        d.history(false);
        assert_eq!(scene::pose(&d.scene, 0.)[0].joints[0], Vec3::Y);
        d.history(true);
        assert_eq!(scene::pose(&d.scene, 0.)[0].joints[0], expected);
        Ok(())
    }

    #[test]
    fn keep_between_child_keys_uses_the_post_switch_local_pose() -> Result<()> {
        let mut d = two_models();
        d.scene.actors[0].motion.bones.insert("対象".into(), vec![
            BoneKey { frame: 0, pos: Vec3::ZERO, rot: Quat::IDENTITY, curves: [scene::LINE; 4], ..Default::default() },
            BoneKey { frame: 3, pos: 3. * Vec3::X, rot: Quat::from_rotation_y(0.9), curves: [scene::LINE; 4], ..Default::default() },
        ]);
        d.choose(Target::Bone(0, "対象".into()));
        d.parenting.keep = true;
        d.frame = 1;
        let sample = |d: &Document| scene::walk_subset(&d.scene, 1., Some(&[0]), |_, _, _| {})[0][0];
        let original = sample(&d);
        for parent in [Some((1, 0)), None] {
            assign_external(&mut d, parent, false)?;
            let after = sample(&d);
            assert!(after.p.distance(original.p) < 0.00001);
            assert!(after.q.dot(original.q).abs() > 0.999999);
        }
        Ok(())
    }

    #[test]
    fn preserve_world_at_attachment_and_release() -> Result<()> {
        let mut d = two_models();
        d.scene.actors[1].motion.bones.insert(
            "対象".into(),
            vec![
                BoneKey {
                    frame: 0,
                    pos: Vec3::ZERO,
                    rot: Quat::IDENTITY,
                    curves: [scene::LINE; 4],
                    ..Default::default()
                },
                BoneKey {
                    frame: 3,
                    pos: Vec3::Z * 3.,
                    rot: Quat::IDENTITY,
                    curves: [scene::LINE; 4],
                    ..Default::default()
                },
            ],
        );
        d.choose(Target::Bone(0, "対象".into()));
        assign_external(&mut d, Some((1, 0)), false)?;
        assert_eq!(scene::pose(&d.scene, 0.)[0].joints[0], Vec3::Y);
        d.frame = 2;
        let hold = Vec3::new(0., 1., 2.);
        assert_eq!(scene::pose(&d.scene, 2.)[0].joints[0], hold);
        d.parenting.keep = false;
        detach_external(&mut d, true)?;
        assert!(!d.parenting.keep);
        assert_eq!(scene::pose(&d.scene, 2.)[0].joints[0], hold);
        assert_eq!(scene::pose(&d.scene, 3.)[0].joints[0], hold);
        d.parenting.keep = true;
        detach_external(&mut d, false)?;
        assert!(d.parenting.keep);
        assert_eq!(scene::pose(&d.scene, 3.)[0].joints[0], Vec3::Y);
        d.history(false);
        assert_eq!(scene::pose(&d.scene, 3.)[0].joints[0], hold);
        d.history(false);
        assert_eq!(
            scene::pose(&d.scene, 3.)[0].joints[0],
            Vec3::new(0., 1., 3.)
        );
        Ok(())
    }
}
