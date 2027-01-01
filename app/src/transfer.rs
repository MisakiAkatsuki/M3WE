//! Motion staging never clones actor geometry or mutates the source asset.
//! Plans hold only destination tracks and are invalidated by later edits.
use crate::{
    edit::Document,
    motion::{self, AccessoryKey, Actor, Motion, ShadowKey, SwitchKey},
    project,
    track::{Channel, Keys, Target},
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Strategy {
    #[default]
    Merge,
    Keep,
    Replace,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Toggle(usize),
    Page(usize),
    All,
    Current,
    Start(bool),
    RangeStart,
    OriginalStart,
    Mode(Strategy),
    Review,
    Apply,
    Cancel,
    Selection,
    Actor,
    Camera(bool),
    Rebase(bool),
    Unassigned,
    ShowExport(bool),
}
#[derive(Default)]
pub struct State {
    pub offset: String,
    pub page: usize,
    pub targets: BTreeSet<usize>,
    pub mode: Strategy,
    explicit_mode: bool,
    pub camera: bool,
    pub rebase: bool,
    pub unassigned: bool,
    pub show_export: bool,
    pub queue: VecDeque<Source>,
    pub plan: Option<Plan>,
    reviewing: Option<Arc<()>>,
    pending_review: Option<Arc<()>>,
    last_attempt: Option<(u64, u64, u32)>,
    automatic: bool,
}
#[derive(Clone)]
pub struct Source {
    path: Option<PathBuf>,
    pub title: String,
    pub(crate) id: u64,
    pub(crate) model_end: u32,
    data: Arc<Motion>,
    pub pose: bool,
    pub model: bool,
    pub count: usize,
    pub from: Option<usize>,
    pub selection_range: Option<(u32, u32)>,
    pub(crate) key_range: (u32, u32),
    pub legacy_name_bytes: Option<usize>,
    pub duplicates: usize,
    pub trailing_bytes: usize,
}
impl Source {
    pub(crate) fn preview_data(&self) -> Option<Arc<Motion>> {
        (self.model && !self.pose && self.from.is_none()).then(|| self.data.clone())
    }

    pub(crate) fn has_environment(&self) -> bool {
        !self.data.camera.is_empty() || !self.data.lights.is_empty() || !self.data.shadows.is_empty()
    }

    pub(crate) fn display_path(&self) -> String {
        self.path.as_deref().map_or_else(
            || self.title.clone(),
            |path| path.display().to_string(),
        )
    }

    pub(crate) fn placed_range(&self, offset: u32) -> Option<(u32, u32)> {
        let (first, last) = self.key_range;
        let end = offset.checked_add(last).filter(|&at| at <= LIMIT)?;
        Some((offset + first, end))
    }

    fn new(
        title: String,
        path: Option<PathBuf>,
        data: Motion,
        pose: bool,
        from: Option<usize>,
    ) -> Result<Self> {
        let local = data.bones.values().map(Vec::len).sum::<usize>()
            + data.faces.values().map(Vec::len).sum::<usize>()
            + data.switches.len();
        let count = local + data.camera.len() + data.lights.len() + data.shadows.len();
        ensure!(count > 0, "モーションにキーがありません");
        // Source data stays immutable throughout review. Compute these once, not once
        // per destination on each redraw of the transfer panel.
        let first = first_key(&data).context("モーションにキーがありません")?;
        let last = last_key(&data);
        // Queue entries can have identical titles, time ranges and key counts.
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        Ok(Self {
            id: NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            model_end: model_ends(&data).max().unwrap_or(0),
            path,
            title,
            data: Arc::new(data),
            pose,
            from,
            selection_range: None,
            count,
            model: local > 0,
            legacy_name_bytes: None,
            key_range: (first, last),
            duplicates: 0,
            trailing_bytes: 0,
        })
    }
    fn from_selection(d: &Document, title: String) -> Result<Self> {
        let mut data = selected(d, false, false, true)?;
        // Only actually transferred keys set the origin. A selected camera key
        // or an external-parent-only event must not shift the model motion.
        let first = first_key(&data).context("対象モデルのキーを選択してください")?;
        let last = last_key(&data);
        rebase(&mut data, first);
        let mut source = Self::new(title, None, data, false, Some(d.actor))?;
        source.selection_range = Some((first, last));
        Ok(source)
    }
}
#[derive(Default)]
pub struct Plan {
    version: u64,
    offset: u32,
    pub first: u32,
    pub last: u32,
    pub count: usize,
    pub conflicts: usize,
    pub erased: usize,
    pub unbound: usize,
    pub unbound_conflicts: usize,
    pub unbound_ik_conflicts: usize,
    pub auto_keep: bool,
    channels: Vec<(Target, Keys)>,
    flags: Vec<(Target, Vec<u32>)>,
    switches: Vec<(usize, Vec<SwitchKey>)>,
    shadows: Option<Vec<ShadowKey>>,
}
impl State {
    pub fn reviewing(&self) -> bool {
        self.reviewing.is_some() || self.pending_review.is_some()
    }
    pub(crate) fn invalidate_review(&mut self) {
        self.plan = None;
        self.reviewing = None;
        self.pending_review = None;
        self.last_attempt = None;
        self.automatic = false;
    }
    pub(crate) fn manual_plan(&self) -> bool {
        !self.automatic && self.plan.is_some()
    }
    // A failed review is retried only on an explicit request or after a
    // condition changes. Rendering the error must never start another job.
    fn schedule_review(&mut self, version: u64, revision: u64) -> Option<std::sync::Weak<()>> {
        if self.show_export || self.reviewing() { return None; }
        let src = self.queue.front()?;
        if src.model && self.targets.is_empty() { return None; }
        let offset = self.start_frame()?;
        src.placed_range(offset)?;
        if self.last_attempt == Some((version, revision, offset))
            || self.plan.as_ref().is_some_and(|p| (p.version, p.offset) == (version, offset))
        {
            return None;
        }
        let token = Arc::new(());
        let request = Arc::downgrade(&token);
        self.pending_review = Some(token);
        Some(request)
    }
    fn claim_review(&mut self, request: &std::sync::Weak<()>) -> bool {
        if !self.pending_review.as_ref().is_some_and(|t| request.ptr_eq(&Arc::downgrade(t))) {
            return false;
        }
        self.pending_review = None;
        true
    }
    fn start(&mut self, actors: &[Actor], actor: usize, frame: u32) {
        self.invalidate_review();
        self.mode = Strategy::Merge;
        self.explicit_mode = false;
        self.show_export = false;
        self.page = 0;
        self.targets.clear();
        let Some(src) = self.queue.front() else {
            return;
        };
        self.offset = if src.pose { frame } else { 0 }.to_string();
        if src.model && actors.get(actor).is_some_and(|a| src.accepts(actor, a)) {
            self.targets.insert(actor);
            self.page = actors
                .iter()
                .enumerate()
                .take(actor)
                .filter(|(i, a)| src.accepts(*i, a))
                .count()
                / 5;
        }
    }
    fn restore_selection_start(&mut self) -> Result<()> {
        let (first, _) = self
            .queue
            .front()
            .and_then(|src| src.selection_range)
            .context("選択キーの転送時に指定してください")?;
        self.offset = first.to_string();
        self.invalidate_review();
        Ok(())
    }
    pub(crate) fn start_frame(&self) -> Option<u32> {
        let offset = self.offset.trim().parse().ok();
        if self.mode == Strategy::Replace {
            // Replacement keeps the source timeline. For a selection the
            // original timeline and the rebased clip are both available.
            let origin = self
                .queue
                .front()
                .and_then(|s| s.selection_range)
                .map(|r| r.0);
            Some(offset.filter(|&f| Some(f) == origin).unwrap_or(0))
        } else {
            offset
        }
    }
    pub fn ready(&self, d: &Document) -> bool {
        self.plan.as_ref().is_some_and(|plan| {
            plan.version == d.version && self.start_frame() == Some(plan.offset)
        })
    }
}
pub(crate) fn read_source(path: &Path) -> Result<Source> {
    let path = project::local(path, false)?;
    let pose = path
        .extension()
        .is_some_and(|v| v.eq_ignore_ascii_case("vpd"));
    let title = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    if pose {
        let data = motion::load_vpd(&path)?;
        return Source::new(title, Some(path), data, true, None);
    }
    let loaded = motion::load_vmd_details(&path)?;
    let mut source = Source::new(title, Some(path), loaded.motion, false, None)?;
    source.legacy_name_bytes = (loaded.name_bytes != 20).then_some(loaded.name_bytes);
    source.duplicates = loaded.duplicates;
    source.trailing_bytes = loaded.trailing_bytes;
    Ok(source)
}
const LIMIT: u32 = 1_000_000;
// FrameWeave's X reader exposes one virtual motion channel. In M3WE this
// transform belongs to the accessory itself, not to a skinned model bone.
pub(crate) const X_CENTER: &str = "操作中心";

fn accessory_track(data: &Motion) -> bool {
    data.bones
        .get(X_CENTER)
        .is_some_and(|keys| !keys.is_empty())
        && data
            .bones
            .iter()
            .all(|(name, keys)| name == X_CENTER || keys.is_empty())
        && data.faces.values().all(Vec::is_empty)
}

impl Source {
    pub(crate) fn accepts(&self, index: usize, actor: &Actor) -> bool {
        self.from != Some(index)
            && (actor.accessory.is_empty() || (self.from.is_none() && accessory_track(&self.data)))
    }
}
fn shift(src: u32, offset: u32) -> Result<u32> {
    src.checked_add(offset)
        .filter(|f| *f <= LIMIT)
        .context("読み込み後のキーが 1,000,000 F を超えます")
}
pub(crate) fn shifted(data: &mut Motion, offset: u32) -> Result<()> {
    macro_rules! move_keys {
        ($iter:expr) => {
            for k in $iter {
                k.frame = shift(k.frame, offset)?;
            }
        };
    }
    move_keys!(data.bones.values_mut().flatten());
    move_keys!(data.faces.values_mut().flatten());
    move_keys!(&mut data.switches);
    move_keys!(&mut data.camera);
    move_keys!(&mut data.lights);
    move_keys!(&mut data.shadows);
    for f in data.physics_off.values_mut().flatten() {
        *f = shift(*f, offset)?
    }
    Ok(())
}
fn combine<T: Clone>(
    old: &[T],
    incoming: Vec<T>,
    mode: Strategy,
    stats: &mut Plan,
    frame: impl Fn(&T) -> u32,
) -> Result<Vec<T>> {
    ensure!(
        incoming.windows(2).all(|p| frame(&p[0]) < frame(&p[1])),
        "読み込むトラックに同じ時刻のキーがあります"
    );
    let replace = mode == Strategy::Replace;
    let mut out = Vec::with_capacity(incoming.len() + if replace { 0 } else { old.len() });
    let mut i = 0;
    for key in incoming {
        let f = frame(&key);
        stats.first = stats.first.min(f);
        stats.last = stats.last.max(f);
        stats.count += 1;
        while i < old.len() && frame(&old[i]) < f {
            if replace {
                stats.erased += 1;
            } else {
                out.push(old[i].clone())
            }
            i += 1;
        }
        if i < old.len() && frame(&old[i]) == f {
            stats.conflicts += 1;
            if mode == Strategy::Keep {
                out.push(old[i].clone());
            } else {
                out.push(key);
            }
            i += 1;
        } else {
            out.push(key);
        }
    }
    if replace {
        stats.erased += old.len() - i;
    } else {
        out.extend_from_slice(&old[i..]);
    }
    Ok(out)
}
// A single display key can carry several independent IK names. Count each
// missing controller once, but only one conflicting event per frame, just as
// combine() counts the corresponding display keys.
fn note_unassigned_ik(actor: &Actor, incoming: &[SwitchKey], plan: &mut Plan) {
    if incoming.iter().all(|s| s.ik.is_empty()) { return; }
    let known = actor.model.iks.iter()
        .filter_map(|ik| actor.model.bones.get(ik.target))
        .map(|b| b.name.as_str())
        .collect::<BTreeSet<_>>();
    let previous = &actor.motion.switches;
    let mut extras = BTreeSet::new();
    for key in incoming.iter().filter(|s| !s.parent_only && !s.ik.is_empty()) {
        let old = previous.binary_search_by_key(&key.frame, |s| s.frame).ok()
            .map(|index| &previous[index]).filter(|s| !s.parent_only);
        let mut conflict = false;
        for name in key.ik.keys().filter(|name| !known.contains(name.as_str())) {
            extras.insert(name.as_str());
            conflict |= old.is_some_and(|s| s.ik.contains_key(name));
        }
        if conflict {
            plan.unbound_conflicts += 1;
            plan.unbound_ik_conflicts += 1;
        }
    }
    plan.unbound += extras.len();
}

pub(crate) fn merge_switches(
    existing: &[SwitchKey],
    mut incoming: Vec<SwitchKey>,
    mode: Strategy,
    plan: &mut Plan,
) -> Result<Vec<SwitchKey>> {
    let old = existing
        .iter()
        .filter(|k| !k.parent_only)
        .cloned()
        .collect::<Vec<_>>();
    if mode == Strategy::Merge {
        for k in &mut incoming {
            if let Ok(i) = old.binary_search_by_key(&k.frame, |k| k.frame) {
                for (name, &value) in &old[i].ik {
                    k.ik.entry(name.clone()).or_insert(value);
                }
            }
        }
    }
    let imported = incoming
        .iter()
        .flat_map(|k| k.ik.keys().cloned())
        .collect::<BTreeSet<_>>();
    let authored = incoming.iter().map(|k| k.frame).collect::<BTreeSet<_>>();
    let mut map = combine(&old, incoming, mode, plan, |k| k.frame)?
        .into_iter()
        .map(|k| (k.frame, k))
        .collect::<BTreeMap<_, _>>();
    if mode == Strategy::Replace {
        for key in &old {
            for (name, &value) in &key.ik {
                if imported.contains(name) {
                    continue;
                }
                let keep = map.entry(key.frame).or_insert_with(|| {
                    plan.erased = plan.erased.saturating_sub(1);
                    let visible = false;
                    SwitchKey {
                        frame: key.frame,
                        visible,
                        ..Default::default()
                    }
                });
                keep.ik.insert(name.clone(), value);
            }
        }
        let mut visible = true;
        for k in map.values_mut() {
            if !authored.contains(&k.frame) {
                k.visible = visible;
            }
            visible = k.visible;
        }
    }
    for k in existing.iter().filter(|k| k.parents.is_some()) {
        let event = map.entry(k.frame).or_insert_with(|| SwitchKey {
            frame: k.frame,
            parent_only: true,
            ..Default::default()
        });
        event.parents = k.parents.clone();
    }
    let mut visible = true;
    for k in map.values_mut() {
        if k.parent_only {
            k.visible = visible;
            k.ik.clear();
        } else {
            visible = k.visible;
        }
    }
    Ok(map.into_values().collect())
}
/// The virtual bone in a VMD carries only the transform. Keep authored X
/// attachment, opacity, visibility, scale and shadow events on their frames.
/// When replacing a motion, split incoming curves at retained event times.
fn retain_attachments(old: &[AccessoryKey], motion: Vec<AccessoryKey>) -> Vec<AccessoryKey> {
    let mut output: Vec<AccessoryKey> = Vec::with_capacity(old.len() + motion.len());
    let mut states = old.iter().peekable();
    for mut right in motion {
        while let Some(prev) = states.next_if(|k| k.frame < right.frame) {
            let mut saved = prev.clone();
            saved.incoming = None;
            if let Some(left) = output.last() {
                let t = (saved.frame - left.frame) as f32 / (right.frame - left.frame) as f32;
                let (pos, end, rotation) = crate::scene::accessory_motion(left, &right, t);
                saved.pos = pos;
                saved.rotation =
                    crate::scene::accessory_angles(left.rotation, end, rotation);
                for (a, b) in saved.curves.iter_mut().zip(&mut right.curves) {
                    (*a, *b) = crate::track::split_bezier(*b, t);
                }
            } else {
                saved.pos = right.pos;
                saved.rotation = right.rotation;
                saved.curves = [crate::scene::LINE; 4];
            }
            output.push(saved);
        }
        states.next_if(|k| k.frame == right.frame);
        output.push(right);
    }
    if let Some(last) = output.last() {
        let (pos, rotation) = (last.pos, last.rotation);
        output.extend(states.map(|k| AccessoryKey {
            pos,
            rotation,
            curves: [crate::scene::LINE; 4],
            incoming: None,
            ..k.clone()
        }));
    }
    output
}

pub(crate) fn accessory_motion_key(key: &AccessoryKey) -> motion::BoneKey {
    motion::BoneKey {
        frame: key.frame,
        pos: key.pos,
        rot: crate::scene::rotate(key.rotation),
        curves: key.curves,
        ..Default::default()
    }
}

pub(crate) fn import_accessory(a: &mut Actor, data: &mut Motion, pose: bool) -> Result<u32> {
    let mut plan = Plan {
        first: LIMIT,
        ..Default::default()
    };
    let keys = plan.accessory_keys(&a.accessory, data, pose, Strategy::Merge)?;
    let switches = if data.switches.is_empty() {
        None
    } else {
        Some(merge_switches(
            &a.motion.switches,
            std::mem::take(&mut data.switches),
            Strategy::Merge,
            &mut plan,
        )?)
    };
    a.accessory = keys;
    if let Some(events) = switches {
        a.motion.switches = events;
    }
    Ok(plan.last)
}

// Only the tab and request identity survive on the UI side. The worker owns
// the channel snapshots and releases them before returning the checked plan.
pub(crate) struct ReviewTicket {
    tab: u64,
    version: u64,
    revision: u64,
    token: std::sync::Weak<()>,
    source: std::sync::Weak<Motion>,
    from: Option<usize>,
    offset: u32,
    mode: Strategy,
    protect_unbound: bool,
    targets: BTreeSet<usize>,
}

pub(crate) struct ReviewInput {
    actors: BTreeMap<usize, Actor>,
    camera: Vec<motion::CameraKey>,
    lights: Vec<motion::LightKey>,
    shadows: Vec<ShadowKey>,
    source: Source,
}

// Auto-review runs after every settled change. Snapshot only the kinds of
// tracks touched by this import. Preserve their complete name tables for
// resolving short VMD fields and their existing keys for overlap checks.
fn review_actor(actor: &Actor, incoming: &Motion) -> Actor {
    let mut motion = Motion::default();
    if actor.accessory.is_empty() {
        if !incoming.bones.is_empty() {
            motion.bones.clone_from(&actor.motion.bones);
            motion.physics_off.clone_from(&actor.motion.physics_off);
        }
        if !incoming.faces.is_empty() {
            motion.faces.clone_from(&actor.motion.faces);
        }
    }
    if !incoming.switches.is_empty() {
        motion.switches.clone_from(&actor.motion.switches);
    }
    Actor {
        model: actor.channel_model(),
        motion,
        accessory: actor.accessory.clone(),
    }
}

impl ReviewTicket {
    pub(crate) fn start(d: &mut Document) -> Result<(Self, ReviewInput)> {
        let s = &d.transfer;
        ensure!(!s.reviewing(), "重複を確認中です");
        let offset = s
            .start_frame()
            .context("開始フレームを整数で指定してください")?;
        let src = s.queue.front().context("モーションを読み込んでください")?;
        let token = Arc::new(());
        let snapshot = Self::snapshot(d, src, offset, s.mode, &token);
        d.transfer.last_attempt = Some((d.version, d.changed, offset));
        let (ticket, input) = snapshot?;
        d.transfer.plan = None;
        d.transfer.reviewing = Some(token);
        Ok((ticket, input))
    }

    fn snapshot(
        d: &Document,
        src: &Source,
        offset: u32,
        mode: Strategy,
        token: &Arc<()>,
    ) -> Result<(Self, ReviewInput)> {
        ensure!(offset <= LIMIT, "開始フレームは0～1,000,000です");
        ensure!(src.placed_range(offset).is_some(), "読み込み後のキーが 1,000,000 F を超えます");
        ensure!(
            mode != Strategy::Replace || !src.pose,
            "ポーズは置換できません"
        );
        if !src.data.lights.is_empty() { d.scene.require_vmd_light()?; }
        let targets = &d.transfer.targets;
        let mut actors = BTreeMap::new();
        if src.model {
            ensure!(!targets.is_empty(), "対象モデルを選択してください");
            ensure!(
                src.count.saturating_mul(targets.len()) <= 4_000_000,
                "一度に読み込むキーが多すぎます。対象を減らしてください"
            );
            for &index in targets {
                let actor = d
                    .scene
                    .actors
                    .get(index)
                    .context("対象モデルを選択してください")?;
                ensure!(Some(index) != src.from, "転送元と転送先が同じです");
                actors.insert(index, review_actor(actor, &src.data));
            }
        }
        let ticket = Self {
            tab: d.mcp_id,
            version: d.version,
            revision: d.changed,
            token: Arc::downgrade(token),
            source: Arc::downgrade(&src.data),
            from: src.from,
            offset,
            mode,
            protect_unbound: !d.transfer.explicit_mode && mode == Strategy::Merge,
            targets: targets.clone(),
        };
        let input = ReviewInput {
            actors,
            camera: if src.data.camera.is_empty() {
                Vec::new()
            } else {
                d.scene.camera.clone()
            },
            lights: if src.data.lights.is_empty() {
                Vec::new()
            } else {
                d.scene.lights.clone()
            },
            shadows: if src.data.shadows.is_empty() {
                Vec::new()
            } else {
                d.scene.shadows.clone()
            },
            source: src.clone(),
        };
        Ok((ticket, input))
    }

    pub(crate) fn finish(self, d: &mut Document, result: Result<Plan>) -> Result<()> {
        let s = &mut d.transfer;
        if d.mcp_id != self.tab
            || !s
                .reviewing
                .as_ref()
                .is_some_and(|token| self.token.ptr_eq(&Arc::downgrade(token)))
        {
            return Ok(());
        }
        s.reviewing = None;
        ensure!(
            self.version == d.version
                && self.revision == d.changed
                && self.targets == s.targets
                && self.mode == s.mode
                && s.start_frame() == Some(self.offset)
                && s.queue
                    .front()
                    .is_some_and(|src| src.from == self.from
                        && self.source.ptr_eq(&Arc::downgrade(&src.data))),
            "シーンまたは読み込み条件が変わりました。再度確認してください"
        );
        let plan = result?;
        if plan.auto_keep {
            s.mode = Strategy::Keep;
        }
        s.plan = Some(plan);
        Ok(())
    }
}

impl Plan {
    pub(crate) fn unbound_hint(&self, english: bool) -> Option<&'static str> {
        (self.unbound > 0).then_some(if english {
            "Unassigned keys stay in the .m3we file. Choose Motion → Assign motion… to assign them later."
        } else {
            "未割り当てのキーも .m3we に保存されます。「モーション」→「モーションの割り当て…」で後から割り当て先を選べます。"
        })
    }

    pub(crate) fn conflict_summary(&self, mode: Strategy, english: bool) -> String {
        let (n, removed) = (self.conflicts, self.erased);
        let mut message = match (english, mode, n) {
            (false, _, 0) => "重複なし".into(),
            (false, Strategy::Keep, _) => format!("重複 {n} 件は既存キーを維持"),
            (false, _, _) => format!("重複 {n} 件を上書き"),
            (true, _, 0) => "No overlaps".into(),
            (true, Strategy::Keep, _) => format!("Keep {n} existing {}", if n == 1 { "key" } else { "keys" }),
            (true, _, _) => format!("Overwrite {n} {}", if n == 1 { "key" } else { "keys" }),
        };
        if removed != 0 {
            if english {
                message.push_str(&format!(" · Delete {removed} other {}", if removed == 1 { "key" } else { "keys" }));
            } else {
                message.push_str(&format!("　ほか {removed} 件を削除"));
            }
        }
        message
    }

    fn accessory_keys(
        &mut self,
        old: &[AccessoryKey],
        data: &Motion,
        pose: bool,
        mode: Strategy,
    ) -> Result<Vec<AccessoryKey>> {
        ensure!(
            accessory_track(data),
            "X アクセサリには「操作中心」の移動・回転だけを読み込めます。対象モデルを確認してください"
        );
        let mut row = Vec::with_capacity(data.bones[X_CENTER].len());
        let mut previous: Option<glam::Vec3> = None;
        for bone in &data.bones[X_CENTER] {
            ensure!(
                bone.pos.is_finite() && bone.rot.is_finite() && bone.rot.length_squared() > 1e-12,
                "操作中心の {} F の位置・回転が不正です",
                bone.frame
            );
            let at = old.binary_search_by_key(&bone.frame, |k| k.frame);
            let mut key = match at {
                Ok(i) => old[i].clone(),
                Err(_) => AccessoryKey::sample(old, bone.frame as f32),
            };
            if mode == Strategy::Replace { key.incoming = None; }
            key.pos = bone.pos;
            let euler = crate::scene::angles(bone.rot.normalize());
            let turn = std::f32::consts::TAU;
            key.rotation =
                previous.map_or(euler, |prev| euler + ((prev - euler) / turn).round() * turn);
            previous = Some(key.rotation);
            if !pose || at.is_err() {
                key.curves = bone.curves;
            }
            row.push(key);
        }
        let merged = combine(old, row, mode, self, |k| k.frame)?;
        if mode != Strategy::Replace {
            return Ok(merged);
        }
        let count = merged.len();
        let with_states = retain_attachments(old, merged);
        self.erased = self.erased.saturating_sub(with_states.len() - count);
        Ok(with_states)
    }
    fn actor(
        &mut self,
        index: usize,
        a: &Actor,
        mut incoming: Motion,
        pose: bool,
        vmd: bool,
        mode: Strategy,
    ) -> Result<()> {
        let old = &a.motion;
        if !a.accessory.is_empty() {
            let row = self.accessory_keys(&a.accessory, &incoming, pose, mode)?;
            if row != a.accessory {
                self.channels
                    .push((Target::Accessory(index), Keys::Accessory(row)));
            }
            if !incoming.switches.is_empty() {
                note_unassigned_ik(a, &incoming.switches, self);
                let result = merge_switches(&old.switches, incoming.switches, mode, self)?;
                if result != old.switches {
                    self.switches.push((index, result));
                }
            }
            return Ok(());
        }
        if vmd {
            motion::resolve_vmd_names(&mut incoming, &a.model)?;
        }
        let bones = a
            .model
            .bones
            .iter()
            .map(|b| &b.name)
            .collect::<BTreeSet<_>>();
        let faces = a
            .model
            .morphs
            .iter()
            .map(|m| &m.name)
            .collect::<BTreeSet<_>>();
        for (name, mut src) in incoming.bones {
            if src.is_empty() {
                continue;
            }
            let before = self.conflicts;
            let dest = old.bones.get(&name).map(Vec::as_slice).unwrap_or_default();
            let previous = old.physics_off.get(&name).cloned().unwrap_or_default();
            let mut off = if mode == Strategy::Replace {
                BTreeSet::new()
            } else {
                previous.iter().copied().collect::<BTreeSet<_>>()
            };
            let incoming_off = incoming.physics_off.get(&name);
            for k in &mut src {
                let i = dest.binary_search_by_key(&k.frame, |b| b.frame);
                if pose {
                    match i {
                        Ok(n) => {
                            k.curves = dest[n].curves;
                            k.vmd_layout.clone_from(&dest[n].vmd_layout);
                        }
                        Err(n) if n > 0 && off.contains(&dest[n - 1].frame) => {
                            off.insert(k.frame);
                        }
                        _ => {}
                    }
                } else if mode != Strategy::Keep || i.is_err() {
                    off.remove(&k.frame);
                    if incoming_off.is_some_and(|v| v.binary_search(&k.frame).is_ok()) {
                        off.insert(k.frame);
                    }
                }
            }
            let result = combine(dest, src, mode, self, |k| k.frame)?;
            if !bones.contains(&name) {
                self.unbound += 1;
                self.unbound_conflicts += self.conflicts - before;
            }
            let target = Target::Bone(index, name);
            let off = off.into_iter().collect::<Vec<_>>();
            if off != previous {
                self.flags.push((target.clone(), off));
            }
            if result != dest {
                self.channels.push((target, Keys::Bone(result)))
            }
        }
        for (name, src) in incoming.faces {
            if src.is_empty() {
                continue;
            }
            let before = self.conflicts;
            let dest = old.faces.get(&name).map(Vec::as_slice).unwrap_or_default();
            let result = combine(dest, src, mode, self, |k| k.frame)?;
            if !faces.contains(&name) {
                self.unbound += 1;
                self.unbound_conflicts += self.conflicts - before;
            }
            if result != dest {
                self.channels
                    .push((Target::Face(index, name), Keys::Face(result)))
            }
        }
        if !incoming.switches.is_empty() {
            note_unassigned_ik(a, &incoming.switches, self);
            let result = merge_switches(&old.switches, incoming.switches, mode, self)?;
            if result != old.switches {
                self.switches.push((index, result));
            }
        }
        Ok(())
    }
    #[cfg(test)]
    fn prepare(d: &Document, src: &Source, offset: u32, mode: Strategy) -> Result<Self> {
        let token = Arc::new(());
        let (ticket, input) = ReviewTicket::snapshot(d, src, offset, mode, &token)?;
        Self::review(&ticket, input)
    }
    pub(crate) fn review(ticket: &ReviewTicket, input: ReviewInput) -> Result<Self> {
        let plan = Self::review_mode(ticket, &input, ticket.mode)?;
        if !ticket.protect_unbound || plan.unbound_conflicts == 0 {
            return Ok(plan);
        }
        // The entire import shares one policy, including bound tracks. Keep
        // the original source intact until the user explicitly chooses Merge.
        drop(plan);
        let mut protected = Self::review_mode(ticket, &input, Strategy::Keep)?;
        protected.auto_keep = true;
        Ok(protected)
    }
    fn review_mode(ticket: &ReviewTicket, input: &ReviewInput, mode: Strategy) -> Result<Self> {
        let src = &input.source;
        let offset = ticket.offset;
        ensure!(ticket.token.strong_count() != 0, "確認を取り消しました");
        let mut plan = Plan {
            first: LIMIT,
            offset,
            version: ticket.version,
            ..Default::default()
        };
        let mut data = src.data.as_ref().clone();
        shifted(&mut data, offset)?;
        let old = &input.camera;
        if !data.camera.is_empty() {
            for k in &mut data.camera {
                let i = old.partition_point(|o| o.frame <= k.frame);
                if i > 0 {
                    k.parent = old[i - 1].parent;
                    k.mount = old[i - 1].mount;
                }
            }
            let mut result = combine(
                old,
                std::mem::take(&mut data.camera),
                mode,
                &mut plan,
                |k| k.frame,
            )?;
            if mode == Strategy::Replace {
                let mut last = (None, motion::CameraMount::default());
                let mut missing = Vec::new();
                for key in old {
                    let pair = (key.parent, key.mount);
                    if pair != last
                        && result
                            .binary_search_by_key(&key.frame, |k| k.frame)
                            .is_err()
                    {
                        let mut k = motion::CameraKey::sample(&result, key.frame as f32);
                        k.parent = key.parent;
                        k.mount = key.mount;
                        missing.push(k);
                    }
                    last = pair;
                }
                plan.erased = plan.erased.saturating_sub(missing.len());
                result.extend(missing);
                result.sort_by_key(|k| k.frame);
            }
            if result != *old {
                plan.channels.push((Target::Camera, Keys::Camera(result)))
            }
        }
        if !data.lights.is_empty() {
            let result = combine(
                &input.lights,
                std::mem::take(&mut data.lights),
                mode,
                &mut plan,
                |k| k.frame,
            )?;
            if result != input.lights {
                plan.channels.push((Target::Light, Keys::Light(result)))
            }
        }
        if !data.shadows.is_empty() {
            let result = combine(
                &input.shadows,
                std::mem::take(&mut data.shadows),
                mode,
                &mut plan,
                |k| k.frame,
            )?;
            if result != input.shadows {
                plan.shadows = Some(result);
            }
        }
        if src.model {
            for (&index, actor) in &input.actors {
                ensure!(ticket.token.strong_count() != 0, "確認を取り消しました");
                plan.actor(
                    index,
                    actor,
                    if Some(&index) == ticket.targets.last() {
                        std::mem::take(&mut data)
                    } else {
                        data.clone()
                    },
                    src.pose,
                    !src.pose && src.from.is_none(),
                    mode,
                )?;
            }
        }
        ensure!(plan.count > 0, "読み込むキーがありません");
        Ok(plan)
    }
    fn apply(mut self, d: &mut Document) -> Result<bool> {
        ensure!(
            self.version == d.version,
            "シーンが変わりました。読み込み内容を確認してください"
        );
        ensure!(
            !d.has_drafts(),
            "編集中のポーズを登録するか破棄してください"
        );
        if self.channels.is_empty()
            && self.flags.is_empty()
            && self.switches.is_empty()
            && self.shadows.is_none()
        {
            return Ok(false);
        }
        let focus = if self.channels.iter().any(|(target, _)| *target == d.target) {
            None
        } else {
            self.channels
                .iter()
                .find_map(|(target, _)| {
                    let bound = match target {
                        Target::Bone(i, name) => d.scene.actors[*i]
                            .model
                            .bones
                            .iter()
                            .any(|b| b.name == *name),
                        Target::Face(i, name) => d.scene.actors[*i]
                            .model
                            .morphs
                            .iter()
                            .any(|m| m.name == *name),
                        _ => true,
                    };
                    bound.then(|| target.clone())
                })
                .or_else(|| self.shadows.is_some().then_some(Target::Light))
        };
        let mut undo = d.snapshot();
        for (t, keys) in self.channels.drain(..) {
            if t != d.target {
                undo.remember(&d.scene, t.clone(), t.read(&d.scene))
            }
            t.write(&mut d.scene, keys);
        }
        d.timeline.group.clear();
        d.sel.clear();
        d.extend(self.last);
        d.commit(undo);
        for (t, values) in self.flags {
            d.record_flags(&t, values)
        }
        d.transfer_events(self.switches, self.shadows);
        d.seek(self.first);
        if let Some(target) = focus {
            d.choose(target);
        } else {
            d.fit();
        }
        Ok(true)
    }
}
// Sorted tracks need only one lookup each. Camera, light and shadow keys
// can extend a mixed file beyond the duration of its model animation.
fn model_ends(m: &Motion) -> impl Iterator<Item = u32> + '_ {
    m.bones.values().filter_map(|v| v.last().map(|k| k.frame))
        .chain(m.faces.values().filter_map(|v| v.last().map(|k| k.frame)))
        .chain(m.switches.last().map(|k| k.frame))
}
fn last_key(m: &Motion) -> u32 {
    model_ends(m)
        .chain(m.camera.last().map(|k| k.frame))
        .chain(m.lights.last().map(|k| k.frame))
        .chain(m.shadows.last().map(|k| k.frame))
        .max().unwrap_or(0)
}
pub(crate) fn first_key(m: &Motion) -> Option<u32> {
    m.bones
        .values()
        .filter_map(|v| v.first().map(|k| k.frame))
        .chain(m.faces.values().filter_map(|v| v.first().map(|k| k.frame)))
        .chain(m.switches.first().map(|k| k.frame))
        .chain(m.camera.first().map(|k| k.frame))
        .chain(m.lights.first().map(|k| k.frame))
        .chain(m.shadows.first().map(|k| k.frame))
        .min()
}
pub(crate) fn rebase(m: &mut Motion, origin: u32) {
    macro_rules! trim {
        ($v:expr) => {
            for k in $v {
                k.frame -= origin;
            }
        };
    }
    trim!(m.bones.values_mut().flatten());
    trim!(m.faces.values_mut().flatten());
    trim!(&mut m.switches);
    trim!(&mut m.camera);
    trim!(&mut m.lights);
    trim!(&mut m.shadows);
    for f in m.physics_off.values_mut().flatten() {
        *f -= origin
    }
}
// Sorted channel and sorted selection. A small clip in a long recording
// should only visit its selected frames. Dense selections use a linear merge.
fn selected_row<'a, K: 'a>(
    row: &'a [K],
    frames: &'a crate::edit::Selection,
    at: impl Fn(&K) -> u32 + 'a,
) -> impl Iterator<Item = &'a K> + 'a {
    let mut cursor = frames.first().map_or(0, |f| row.partition_point(|k| at(k) < *f));
    let sparse = row.len() - cursor > frames.len().saturating_mul(12);
    frames.iter().filter_map(move |&f| {
        if sparse && row.get(cursor).is_some_and(|k| at(k) < f) {
            cursor += row[cursor..].partition_point(|k| at(k) < f);
        } else {
            while row.get(cursor).is_some_and(|k| at(k) < f) { cursor += 1; }
        }
        let key = row.get(cursor).filter(|k| at(k) == f)?;
        cursor += 1;
        Some(key)
    })
}

pub(crate) fn selected(
    d: &Document,
    camera: bool,
    normalize: bool,
    unassigned: bool,
) -> Result<Motion> {
    let mut data = Motion::default();
    let events = d.transfer_event_times(camera);
    let group = |target: &Target| match d.timeline.mode {
        crate::sheet::Mode::Overview => d.timeline.group.get(target),
        // Match the export review. Lyrics and clips have their own selection;
        // a graph key retained behind them is not a transfer source.
        crate::sheet::Mode::Controls | crate::sheet::Mode::Expressions | crate::sheet::Mode::Clips => None,
        _ => (target == &d.target && !d.sel.is_empty()).then_some(&d.sel),
    };
    if camera {
        data.name = "カメラ・照明".to_owned();
        if let Some(frames) = group(&Target::Camera) {
            data.camera = selected_row(&d.scene.camera, frames, |k| k.frame).cloned().collect();
        }
        if let Some(frames) = group(&Target::Light) {
            data.lights = selected_row(&d.scene.lights, frames, |k| k.frame).cloned().collect();
            if !data.lights.is_empty() { d.scene.require_vmd_light()?; }
        }
        if let Some(frames) = events {
            data.shadows = selected_row(&d.scene.shadows, frames, |k| k.frame).cloned().collect();
        }
    } else {
        let actor = d
            .scene
            .actors
            .get(d.actor)
            .context("モデルを選択してください")?;
        let m = &actor.motion;
        data.name = actor.model.name.clone();
        let overview = d.timeline.mode == crate::sheet::Mode::Overview;
        let active = (!overview).then(|| group(&d.target).map(|frames| (&d.target, frames))).flatten();
        let rows = overview.then_some(&d.timeline.group).into_iter().flatten().chain(active);
        for (target, frames) in rows {
            match target {
                Target::Accessory(i) if *i == d.actor => {
                    let keys: Vec<_> = selected_row(&actor.accessory, frames, |k| k.frame)
                        .map(accessory_motion_key).collect();
                    if !keys.is_empty() {
                        data.bones.insert(X_CENTER.into(), keys);
                    }
                }
                Target::Bone(i, name) if *i == d.actor => {
                    if let Some(row) = m.bones.get(name) {
                        let keys: Vec<_> = selected_row(row, frames, |k| k.frame).cloned().collect();
                        if keys.is_empty() { continue; }
                        if let Some(off) = m.physics_off.get(name) {
                            // Flags are part of authored bone keys, not separate
                            // keyframes. A stale selection cannot move the origin.
                            let complete = keys.len() == frames.len();
                            let matched: Vec<_> = selected_row(off, frames, |f| *f).copied()
                                .filter(|f| complete || keys.binary_search_by_key(f, |k| k.frame).is_ok())
                                .collect();
                            if !matched.is_empty() {
                                data.physics_off.insert(name.clone(), matched);
                            }
                        }
                        data.bones.insert(name.clone(), keys);
                    }
                }
                Target::Face(i, name) if *i == d.actor => {
                    if let Some(row) = m.faces.get(name) {
                        let keys: Vec<_> = selected_row(row, frames, |k| k.frame).cloned().collect();
                        if !keys.is_empty() {
                            data.faces.insert(name.clone(), keys);
                        }
                    }
                }
                _ => {}
            }
        }
        if let Some(frames) = events {
            data.switches = selected_row(&m.switches, frames, |k| k.frame)
                .filter(|k| !k.parent_only).cloned().collect();
        }
        let known = (!unassigned && !data.switches.is_empty()).then(|| actor
            .model
            .iks
            .iter()
            .filter_map(|i| actor.model.bones.get(i.target))
            .map(|b| &b.name)
            .collect::<BTreeSet<_>>());
        for key in &mut data.switches {
            key.parents = None;
            if let Some(known) = &known {
                key.ik.retain(|n, _| known.contains(n));
            }
        }
    }
    let first = first_key(&data).context(if camera {
        "カメラ・ライト・セルフ影のキーを選択してください"
    } else {
        "対象モデルのボーン・表情・表示のキーを選択してください"
    })?;
    if normalize {
        rebase(&mut data, first);
    }
    Ok(data)
}
#[path = "selection_export.rs"]
pub(crate) mod selection_export;

/// Distinguish an empty selection from one with both model and scene keys.
/// The inspector asks this on each redraw, so only borrow the selected rows.
pub(crate) fn selection_kinds(d: &Document) -> (bool, bool) {
    let present = |t: &Target, frames: &crate::edit::Selection|
        selection_export::Span::track(d, t, frames, 1).count > 0;
    let shadow = || d.transfer_event_times(true)
        .is_some_and(|s| selected_row(&d.scene.shadows, s, |k| k.frame).next().is_some());
    match d.timeline.mode {
        crate::sheet::Mode::Expressions | crate::sheet::Mode::Clips => (false, false),
        crate::sheet::Mode::Controls => (d.has_selected_vmd_switch(), shadow()),
        crate::sheet::Mode::Overview => {
            let group = &d.timeline.group;
            (
                d.has_selected_vmd_switch()
                    || group.iter().any(
                        |(t, frames)| !matches!(t, Target::Camera | Target::Light) && present(t, frames),
                    ),
                shadow() || [Target::Camera, Target::Light].iter()
                    .any(|t| group.get(t).is_some_and(|frames| present(t, frames))),
            )
        }
        _ if !d.sel.is_empty() && present(&d.target, &d.sel) => {
            let scene = matches!(d.target, Target::Camera | Target::Light);
            (!scene, scene)
        }
        _ => (false, false),
    }
}
/// A single selected category determines the VMD kind, even when invoking
/// Save from the main menu without first opening the transfer panel.
pub(crate) fn selection_category(d: &Document) -> Option<bool> {
    let (model, scene) = selection_kinds(d);
    (model != scene).then_some(scene)
}
// Read the open export review first. Import settings must neither override
// this one export nor be changed by confirming or cancelling the file picker.
pub(crate) fn selection_options(d:&Document) -> Result<(bool,bool,bool)> {
    if let Some(review)=d.timeline.selection_review() {
        ensure!(review.matches_selection(d), "キーの選択が変わりました。書き出す範囲を確認してください");
        return Ok(review.settings(d));
    }
    let defaults=&d.transfer;
    Ok((selection_category(d).unwrap_or(defaults.camera),defaults.rebase,defaults.unassigned))
}
pub(crate) fn selection_motion(d: &Document) -> Result<Motion> {
    let (camera,from_zero,unassigned)=selection_options(d)?;
    // Keep authored scene time until the parent hierarchy and physics have
    // been evaluated, even when the first exported key belongs to a light.
    let mut data = selected(d, camera, false, unassigned)?;
    if camera {
        d.export_camera_selection(&mut data.camera)?;
    }
    if from_zero
        && let Some(origin) = first_key(&data)
    {
        rebase(&mut data, origin);
    }
    if !camera {
        let model = &d.scene.actors[d.actor].model;
        let names = motion::VmdNames::new(model);
        if unassigned && !data.switches.is_empty() {
            let known = model.iks.iter().filter_map(|ik| model.bones.get(ik.target))
                .map(|b| &b.name).collect::<BTreeSet<_>>();
            for switch in &mut data.switches {
                switch.ik.retain(|name, _| known.contains(name) || names.can_export_extra_ik(name));
            }
        }
        names.check(&data)?;
        for (&i, name) in &model.pmm_bone_names {
            let alias = &model.bones[i].name;
            ensure!(
                !data.bones.contains_key(alias)
                    && data.switches.iter().all(|k| !k.ik.contains_key(alias)),
                "VMD では同名ボーン「{name}」を区別できません"
            );
        }
        for (&i, name) in &model.pmm_face_names {
            ensure!(
                !data.faces.contains_key(&model.morphs[i].name),
                "VMD では同名表情「{name}」を区別できません"
            );
        }
    }
    Ok(data)
}
impl Document {
    pub(crate) fn stage_motion(&mut self, source:Source, actor:usize, frame:u32) {
        self.transfer.queue.push_back(source);
        if self.transfer.queue.len()==1 {
            self.transfer.start(&self.scene.actors,actor,frame);
        }
    }
    pub(crate) fn configure_motion(&mut self, action:Action) -> Result<Option<String>> {
        use Action::*;
        if matches!(action, Selection | Actor) {
            let d = &*self;
            let a = d
                .scene
                .actors
                .get(d.actor)
                .filter(|a| a.accessory.is_empty())
                .context("転送元のモデルを選択してください")?;
            ensure!(d.scene.actors.iter().enumerate().any(|(i,other)| i!=d.actor && other.accessory.is_empty()),
                "転送先のモデルを追加してください");
            let title = a.model.name.clone();
            let src = if action == Selection {
                Source::from_selection(d, title)?
            } else {
                let mut m = a.motion.clone();
                m.camera.clear();
                m.lights.clear();
                m.shadows.clear();
                m.switches.retain(|k| !k.parent_only);
                for k in &mut m.switches {
                    k.parents = None;
                }
                Source::new(title, None, m, false, Some(d.actor))?
            };
            self.stage_motion(src, self.actor, self.frame);
            return Ok(None);
        }
        let d = self;
        let s = &mut d.transfer;
        match action {
            Page(i) => s.page = i,
            Camera(value) => s.camera = value,
            Unassigned => s.unassigned = !s.unassigned,
            ShowExport(export) => s.show_export = export,
            Rebase(value) => s.rebase = value,
            Start(at) => {
                s.offset = if at { d.frame } else { 0 }.to_string();
                s.invalidate_review();
            }
            RangeStart => {
                s.offset = d.start.to_string();
                s.invalidate_review();
            }
            OriginalStart => s.restore_selection_start()?,
            Mode(mode) => {
                s.mode = mode;
                s.explicit_mode = true;
                s.invalidate_review();
            }
            Current | All | Toggle(_) => {
                let src = s.queue.front().context("モーションを読み込んでください")?;
                if let Toggle(i) = action {
                    ensure!(
                        d.scene.actors.get(i).is_some_and(|a| src.accepts(i, a)),
                        "対象モデルを選択してください"
                    );
                    if !s.targets.remove(&i) {
                        s.targets.insert(i);
                    }
                } else {
                    // Keep the previous selection if a queued request has lost its target.
                    let targets:BTreeSet<_> = d
                        .scene
                        .actors
                        .iter()
                        .enumerate()
                        .filter(|(i, a)| {
                            src.accepts(*i, a)
                                && (if action == All {
                                    a.accessory.is_empty()
                                } else {
                                    *i == d.actor
                                })
                        })
                        .map(|(i, _)| i)
                        .collect();
                    ensure!(!targets.is_empty(), "対象にできるモデルがありません");
                    s.targets = targets;
                }
                s.invalidate_review();
            }
            Apply | Cancel => {
                let mut result = if d.english_ui { "Operation cancelled." } else { "操作を取り消しました。" }.to_owned();
                if action == Apply {
                    ensure!(!d.has_drafts(), "未登録の編集を登録するか破棄してください");
                    ensure!(
                        d.transfer.ready(d),
                        "読み込み条件が変わりました。再度確認してください"
                    );
                    let plan = d
                        .transfer
                        .plan
                        .take()
                        .context("読み込み内容を確認してください")?;
                    let local = d.transfer.queue.front().is_some_and(|src|src.from.is_some());
                    let range = if plan.first == plan.last {
                        format!("{} F", plan.first)
                    } else {
                        format!("{}–{} F", plan.first, plan.last)
                    };
                    let summary = if d.english_ui {
                        let action = if local { "Transfer" } else { "Import" };
                        format!("{action} complete. Processed {} {} ({range}).", plan.count, if plan.count == 1 { "key" } else { "keys" })
                    } else {
                        let action = if local { "転送" } else { "読み込み" };
                        format!("{action}が完了しました。{range} のキーを {} 個処理しました。", plan.count)
                    };
                    let summary = match (d.english_ui, plan.unbound) {
                        (_, 0) => summary,
                        (true, n) => format!("{summary} Use “Assign motion…” for {n} unassigned {}.", if n == 1 { "track" } else { "tracks" }),
                        (false, n) => format!("{summary}未割り当てのトラック {n} 本は「モーションの割り当て…」で設定できます。"),
                    };
                    if plan.apply(d)? {
                        result = summary;
                        if let Some(path) = d.transfer.queue.front().and_then(|v| v.path.clone()) {
                            d.remember_motion(&path);
                        }
                    } else {
                        result = if d.english_ui { "No keys changed." }
                            else { "キーに変更はありませんでした。" }.to_owned();
                    }
                }
                d.transfer.queue.pop_front();
                d.transfer.start(&d.scene.actors, d.actor, d.frame);
                return Ok(Some(result));
            }
            _ => bail!("転送操作が不正です"),
        }
        Ok(None)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        model::{Bone, Model},
        motion::{BoneKey, FaceKey},
    };
    fn actor() -> Actor {
        let mut model = Model::default();
        model.bones.push(Bone {
            name: "腕".into(),
            ..Default::default()
        });
        let mut motion = Motion::default();
        motion.bones.insert(
            "腕".into(),
            vec![BoneKey {
                frame: 8,
                rot: glam::Quat::IDENTITY,
                ..Default::default()
            }],
        );
        motion.switches.push(SwitchKey {
            frame: 8,
            visible: true,
            parents: Some(BTreeMap::new()),
            parent_only: true,
            ..Default::default()
        });
        Actor {
            model,
            motion,
            accessory: Vec::new(),
        }
    }
    #[test]
    fn transfer_placement_keeps_leading_silence_and_checks_the_last_channel() -> Result<()> {
        let mut data = actor().motion;
        data.faces.insert("笑い".to_owned(), vec![FaceKey { frame: 38, value: 0.9 }]);
        let path = PathBuf::from("dance").join("sample.vmd");
        let src = Source::new("sample.vmd".into(), Some(path.clone()), data, false, None)?;
        assert_eq!(src.display_path(), path.display().to_string());
        assert_eq!(src.placed_range(20), Some((28, 58)));
        assert_eq!(src.placed_range(LIMIT - 38), Some((LIMIT - 30, LIMIT)));
        assert_eq!(src.placed_range(LIMIT - 37), None);
        assert_eq!(src.placed_range(u32::MAX), None);
        Ok(())
    }
    #[test]
    fn selection_review_visits_only_selected_intervals() {
        use std::cell::Cell;
        let row = (0..100_000u32).step_by(2).collect::<Vec<_>>();
        let count = Cell::new(0usize);
        let frames = [0, 3, 85_410, 99_998].into();
        let result = selected_row(&row, &frames, |k| { count.set(count.get() + 1); *k })
            .copied().collect::<Vec<_>>();
        assert_eq!(result, [0, 85_410, 99_998]);
        assert!(count.get() < 100);
        let dense = (99_900..=100_003).collect();
        assert_eq!(selected_row(&row, &dense, |k| *k).copied().collect::<Vec<_>>(), row[49_950..]);
    }
    #[test]
    fn transfer_and_export_only_use_the_visible_key_selection() -> Result<()> {
        use crate::sheet::Mode;
        let mut scene = crate::scene::blank();
        scene.actors.push(actor());
        let mut d = Document::new(scene, None);
        d.actor = 0;
        d.target = Target::Bone(0, "腕".into());
        d.sel = BTreeSet::from([8]);
        for mode in [Mode::Expressions, Mode::Clips, Mode::Controls, Mode::Overview] {
            d.timeline.mode = mode;
            assert_eq!(selection_kinds(&d), (false, false));
            assert!(Source::from_selection(&d, "裏の選択".into()).is_err());
            assert!(selection_export::Review::open(&d).is_err());
            assert!(selection_motion(&d).is_err());
        }
        for mode in [Mode::Graph, Mode::Axes] {
            d.timeline.mode = mode;
            assert_eq!(selection_kinds(&d), (true, false));
            assert_eq!(selection_export::Review::open(&d)?.span().first, 8);
            assert_eq!(Source::from_selection(&d, "腕".into())?.selection_range, Some((8, 8)));
            assert_eq!(selection_motion(&d)?.bones["腕"][0].frame, 8);
        }
        assert_eq!(d.sel, BTreeSet::from([8]));
        Ok(())
    }
    #[test]
    fn selection_review_and_rebase_ignore_removed_keys_and_orphan_flags() -> Result<()> {
        use selection_export::Review;
        use crate::sheet::Mode;
        let mut scene = crate::scene::blank();
        let mut a = actor();
        a.motion.physics_off.insert("腕".into(), vec![2, 8]);
        a.model.morphs.push(crate::model::Morph {
            name: "笑い".into(),
            panel: 2,
            ..Default::default()
        });
        a.motion.faces.insert("笑い".into(), vec![FaceKey { frame: 19, value: 0.8 }]);
        scene.actors.push(a);
        scene.camera.clear();
        let mut d = Document::new(scene, None);
        d.actor = 0;
        let arm = Target::Bone(0, "腕".into());
        d.target = arm.clone();
        d.timeline.mode = Mode::Overview;
        d.timeline.group = [
            (Target::Camera, [1].into()),
            (arm, [2, 8, 51].into()),
            (Target::Face(0, "笑い".into()), [19].into()),
        ].into();
        d.transfer.rebase = true;
        d.transfer.camera = true;
        let review = Review::from_panel(&d)?;
        assert_eq!(selection_category(&d), Some(false));
        assert!(!review.camera);
        assert_eq!((review.model.count, review.scene.count, review.unavailable), (2, 0, 3));
        assert_eq!(review.span().label(false), "8 – 19 F");
        assert_eq!(review.span().label(true), "0 – 11 F");
        let out = selection_motion(&d)?;
        assert_eq!(out.bones["腕"][0].frame, 0);
        assert_eq!(out.physics_off["腕"], [0]);
        assert_eq!(out.faces["笑い"][0].frame, 11);
        assert_eq!(d.scene.actors[0].motion.physics_off["腕"], [2, 8]);
        d.timeline.mode = Mode::Graph;
        d.sel = [2, 51].into();
        assert_eq!(selection_kinds(&d), (false, false));
        assert!(Review::open(&d).is_err());
        assert!(selection_motion(&d).is_err());
        Ok(())
    }

    #[test]
    fn selected_vmd_uses_the_confirmed_panel_without_changing_paste_options() -> Result<()> {
        use crate::sheet::curves::adjustment::Adjust;
        use serde_json::{from_value, json};
        let mut scene = crate::scene::blank();
        let mut a = actor();
        a.motion.bones.insert("腕".into(), [18, 36].map(|frame| BoneKey {
            frame, rot: glam::Quat::IDENTITY, ..Default::default()
        }).to_vec());
        scene.actors = vec![a];
        scene.camera = vec![motion::CameraKey { frame: 50, fov: 35., ..Default::default() }];
        let mut d = Document::new(scene, None);
        d.timeline.mode = crate::sheet::Mode::Overview;
        d.timeline.group = [
            (Target::Camera, BTreeSet::from([50])),
            (Target::Bone(0, "腕".into()), BTreeSet::from([18, 36])),
        ].into();
        d.transfer.camera = false;
        d.transfer.rebase = false;
        for (camera, reset) in [(true, true), (true, false), (false, true)] {
            let mut setup = json!({"kind":"selection", "apply":false, "camera":camera, "rebase":reset});
            let preview = from_value::<Adjust>(setup.clone())?.open(&mut d)?;
            setup["apply"] = json!(true);
            setup["stamp"] = preview["stamp"].clone();
            from_value::<Adjust>(setup)?.open(&mut d)?;
            let saved = selection_motion(&d)?;
            if camera {
                assert!(saved.bones.is_empty());
                assert_eq!(saved.camera[0].frame, if reset { 0 } else { 50 });
            } else {
                assert!(saved.camera.is_empty());
                assert_eq!(saved.bones["腕"].iter().map(|k| k.frame).collect::<Vec<_>>(), [0, 18]);
            }
            d.timeline.close_selection_review();
            assert!(!d.transfer.rebase && !d.transfer.camera);
        }
        Ok(())
    }

    #[test]
    fn selection_review_matches_saved_frames_and_curves() -> Result<()> {
        use selection_export::{Choice, Review};
        let mut scene = crate::scene::blank();
        let mut a = actor();
        a.model.name = "検証".into();
        let curve = [[12, 26, 73, 99]; 4];
        a.motion.bones.insert("腕".into(), [18, 36, 52].map(|frame| BoneKey {
            frame, curves: curve, rot: glam::Quat::IDENTITY, ..Default::default()
        }).to_vec());
        a.motion.physics_off.insert("腕".into(), [36, 52].into_iter().collect());
        scene.actors = vec![a];
        scene.camera = vec![motion::CameraKey { frame: 12, fov: 35., ..Default::default() }];
        let mut d = Document::new(scene, None);
        let arm = Target::Bone(0, "腕".into());
        d.timeline.mode = crate::sheet::Mode::Overview;
        d.timeline.group = [
            (Target::Camera, BTreeSet::from([12])),
            (arm.clone(), BTreeSet::from([18, 36])),
        ].into();
        let mut review = Review::open(&d)?;
        assert!(!review.camera && review.rebase);
        assert_eq!(review.span().count, 2);
        assert_eq!(review.span().label(true), "0 – 18 F");
        d.transfer.rebase = false;
        let options = review.settings(&d);
        assert!(!d.transfer.rebase);
        assert_eq!(options, (false, true, d.transfer.unassigned));
        (d.transfer.camera, d.transfer.rebase, d.transfer.unassigned) = options;
        let out = selection_motion(&d)?;
        assert!(out.camera.is_empty());
        let dir = std::env::temp_dir().join(format!("M3WE-VmdSelection-{}", std::process::id()));
        std::fs::create_dir(&dir)?;
        let path = dir.join("keys.vmd");
        motion::save_vmd(&path, &out)?;
        let loaded = motion::load_vmd(&path)?;
        std::fs::remove_file(path)?;
        std::fs::remove_dir(dir)?;
        assert_eq!(loaded.bones["腕"].iter().map(|k| k.frame).collect::<Vec<_>>(), [0, 18]);
        assert_eq!(loaded.bones["腕"][1].curves, curve);
        assert!(loaded.physics_off["腕"].contains(&18));
        review.choose(Choice::Rebase(false));
        assert_eq!(review.span().label(review.rebase), "18 – 36 F");
        d.transfer.rebase = review.rebase;
        assert_eq!(selection_motion(&d)?.bones["腕"][0].frame, 18);
        review.choose(Choice::Camera(true));
        let options = review.settings(&d);
        assert!(!d.transfer.camera);
        (d.transfer.camera, d.transfer.rebase, d.transfer.unassigned) = options;
        assert_eq!(review.span().label(false), "12 F");
        let camera = selection_motion(&d)?;
        assert_eq!(camera.camera[0].frame, 12);
        assert!(camera.bones.is_empty());
        assert!(review.matches_selection(&d));
        d.timeline.group.insert(arm, [18, 52].into_iter().collect());
        assert!(!review.matches_selection(&d));
        d.timeline.group.clear();
        assert!(Review::open(&d).is_err());
        Ok(())
    }
    #[test]
    fn selected_motion_can_replace_bones_and_faces_at_original_times() -> Result<()> {
        let mut source = actor();
        source.model.morphs.push(crate::model::Morph {
            name: "笑い".into(),
            ..Default::default()
        });
        let dest = source.clone();
        source.motion.bones.get_mut("腕").unwrap()[0].pos = glam::Vec3::Y;
        source.motion.physics_off.insert("腕".into(), vec![8]);
        source.motion.faces.insert(
            "笑い".into(),
            vec![FaceKey { frame: 16, value: 0.6 }, FaceKey { frame: 23, value: 0.8 }],
        );
        let mut scene = crate::scene::blank();
        scene.actors = vec![source, dest];
        let mut d = Document::new(scene, None);
        d.choose(Target::Bone(0, "腕".into()));
        d.timeline.mode = crate::sheet::Mode::Overview;
        d.timeline.group = [
            (Target::Camera, BTreeSet::from([2])),
            (d.target.clone(), BTreeSet::from([8])),
            (Target::Face(0, "笑い".into()), BTreeSet::from([16])),
        ].into();
        let clip = Source::from_selection(&d, "選択キー".into())?;
        assert_eq!(clip.selection_range, Some((8, 16)));
        d.transfer.queue.push_back(clip);
        d.transfer.start(&d.scene.actors, 1, 0);
        d.transfer.mode = Strategy::Replace;
        let (ticket, input) = ReviewTicket::start(&mut d)?;
        let rebased = Plan::review(&ticket, input)?;
        assert_eq!((rebased.first, rebased.last, rebased.conflicts), (0, 8, 0));
        ticket.finish(&mut d, Ok(rebased))?;
        d.transfer.restore_selection_start()?;
        assert!(!d.transfer.ready(&d));
        let (ticket, input) = ReviewTicket::start(&mut d)?;
        let original = Plan::review(&ticket, input)?;
        assert_eq!((original.first, original.last, original.conflicts), (8, 16, 1));
        assert!(original.apply(&mut d)?);
        let motion = &d.scene.actors[1].motion;
        assert_eq!(motion.bones["腕"][0].frame, 8);
        assert_eq!(motion.bones["腕"][0].pos, glam::Vec3::Y);
        assert_eq!(motion.physics_off["腕"], [8]);
        assert_eq!(motion.faces["笑い"], [FaceKey { frame: 16, value: 0.6 }]);
        assert_eq!(d.scene.actors[0].motion.faces["笑い"].len(), 2);
        d.history(false);
        let restored = &d.scene.actors[1].motion;
        assert_eq!(restored.bones["腕"][0].pos, glam::Vec3::ZERO);
        assert!(restored.faces.get("笑い").is_none_or(Vec::is_empty));
        assert!(restored.physics_off.is_empty());
        Ok(())
    }
    #[test]
    fn review_protects_unassigned_ik_at_the_same_frame_only() -> Result<()> {
        use crate::model::Ik;
        let mut scene = crate::scene::blank();
        let mut a = actor();
        a.model.bones[0].ik = Some(0);
        a.model.iks.push(Ik { target: 0, ..Default::default() });
        a.motion.switches.push(SwitchKey {
            frame: 26, visible: true, ik: [
                ("腕".into(), true), ("予備".into(), true), ("補助".into(), true)
            ].into(), ..Default::default()
        });
        scene.actors = vec![a];
        let mut d = Document::new(scene, None);
        d.transfer.targets.insert(0);
        let source = |names: &[&str]| -> Result<_> {
            let mut m = Motion::default();
            m.switches.push(SwitchKey {
                frame: 6, visible: false, ik: names.iter().map(|&n| (n.to_owned(), false)).collect(),
                ..Default::default()
            });
            Source::new("test".into(), None, m, false, None)
        };
        let bound = Plan::prepare(&d, &source(&["腕"])?, 20, Strategy::Merge)?;
        assert!(bound.unbound_hint(false).is_none());
        assert_eq!((bound.unbound, bound.unbound_conflicts, bound.auto_keep), (0, 0, false));
        let other = Plan::prepare(&d, &source(&["別のIK"])?, 20, Strategy::Merge)?;
        assert_eq!((other.unbound, other.unbound_conflicts), (1, 0));
        let src = source(&["予備", "補助"])?;
        let parent = Plan::prepare(&d, &src, 2, Strategy::Merge)?;
        assert_eq!((parent.unbound, parent.conflicts), (2, 0));
        let plan = Plan::prepare(&d, &src, 20, Strategy::Merge)?;
        assert_eq!(plan.unbound_ik_conflicts, 1);
        assert_eq!((plan.unbound, plan.conflicts, plan.unbound_conflicts), (2, 1, 1));
        assert!(plan.auto_keep && plan.switches.is_empty());
        d.transfer.explicit_mode = true;
        let plan = Plan::prepare(&d, &src, 20, Strategy::Merge)?;
        assert!(!plan.auto_keep && plan.apply(&mut d)?);
        assert!(!d.scene.actors[0].motion.switches[1].ik["予備"]);
        d.history(false);
        assert!(d.scene.actors[0].motion.switches[1].ik["予備"]);
        Ok(())
    }
    #[test]
    fn review_protects_unbound_overlaps_unless_explicitly_overridden() -> Result<()> {
        let mut scene = crate::scene::blank();
        let mut a = actor();
        a.motion.faces.insert(
            "未登録".into(),
            vec![FaceKey {
                frame: 8,
                value: 0.25,
            }],
        );
        scene.actors = vec![a];
        let mut d = Document::new(scene, None);
        let mut data = Motion::default();
        data.faces.insert(
            "未登録".into(),
            vec![FaceKey {
                frame: 8,
                value: 1.,
            }],
        );
        data.bones.insert(
            "腕".into(),
            vec![BoneKey {
                frame: 8,
                pos: glam::Vec3::Y,
                ..Default::default()
            }],
        );
        d.transfer
            .queue
            .push_back(Source::new("重複".into(), None, data, false, None)?);
        d.transfer.start(&d.scene.actors, 0, 0);
        let (ticket, input) = ReviewTicket::start(&mut d)?;
        let plan = Plan::review(&ticket, input)?;
        assert!(plan.auto_keep && plan.channels.is_empty());
        assert!(plan.unbound_hint(false).unwrap().contains("モーションの割り当て…"));
        let english = plan.unbound_hint(true).unwrap();
        assert!(english.contains(".m3we") && english.contains("Assign motion…"));
        assert_eq!((plan.unbound_conflicts, plan.conflicts), (1, 2));
        ticket.finish(&mut d, Ok(plan))?;
        assert_eq!(d.transfer.mode, Strategy::Keep);
        assert!(d.transfer.ready(&d));
        d.transfer.explicit_mode = true;
        d.transfer.mode = Strategy::Merge;
        let (ticket, input) = ReviewTicket::start(&mut d)?;
        let plan = Plan::review(&ticket, input)?;
        assert!(!plan.auto_keep);
        assert!(plan.apply(&mut d)?);
        assert_eq!(d.scene.actors[0].motion.faces["未登録"][0].value, 1.);
        assert_eq!(d.scene.actors[0].motion.bones["腕"][0].pos, glam::Vec3::Y);
        d.transfer.mode = Strategy::Replace;
        d.transfer.offset = "123".into();
        assert_eq!(d.transfer.start_frame(), Some(0));
        d.transfer.mode = Strategy::Keep;
        assert_eq!(d.transfer.start_frame(), Some(123));
        Ok(())
    }
    #[test]
    fn auto_review_coalesces_edits_and_never_applies_or_retries_on_repaint() -> Result<()> {
        let mut scene = crate::scene::blank();
        scene.actors = vec![actor(), actor()];
        let mut d = Document::new(scene, None);
        let mut data = actor().motion;
        data.switches.clear();
        data.bones.get_mut("腕").unwrap()[0].pos = glam::Vec3::Y;
        let src = Source::new("腕".into(), None, data, false, Some(0))?;
        d.transfer.queue.push_back(src);
        d.transfer.start(&d.scene.actors, 0, 0);
        let schedule = |d: &mut Document| d.transfer.schedule_review(d.version, d.changed);
        assert!(schedule(&mut d).is_none());
        d.transfer.targets.insert(1);
        let first = schedule(&mut d).unwrap();
        assert!(schedule(&mut d).is_none());
        d.transfer.invalidate_review();
        d.transfer.offset = "1000000".into();
        assert!(schedule(&mut d).is_none());
        d.transfer.offset = "0".into();
        let latest = schedule(&mut d).unwrap();
        assert!(!d.transfer.claim_review(&first));
        assert!(d.transfer.claim_review(&latest));
        d.transfer.automatic = true;
        let (ticket, input) = ReviewTicket::start(&mut d)?;
        assert!(input.actors[&1].motion.switches.is_empty());
        assert!(schedule(&mut d).is_none());
        let plan = Plan::review(&ticket, input)?;
        assert_eq!(plan.conflicts, 1);
        assert_eq!(plan.conflict_summary(Strategy::Merge, false), "重複 1 件を上書き");
        ticket.finish(&mut d, Ok(plan))?;
        assert!(d.transfer.ready(&d) && !d.transfer.manual_plan());
        assert!(schedule(&mut d).is_none());
        assert_eq!(d.scene.actors[1].motion.bones["腕"][0].pos, glam::Vec3::ZERO);
        assert!(d.undo.is_empty());
        d.version += 1;
        let request = schedule(&mut d).unwrap();
        assert!(d.transfer.claim_review(&request));
        let (request, _) = ReviewTicket::start(&mut d)?;
        assert!(request.finish(&mut d, Err(anyhow::anyhow!("invalid source"))).is_err());
        assert!(schedule(&mut d).is_none());
        d.transfer.invalidate_review();
        d.transfer.mode = Strategy::Keep;
        assert!(schedule(&mut d).is_some());
        Ok(())
    }
    #[test]
    fn review_only_publishes_for_current_request_and_unchanged_tab() -> Result<()> {
        let mut scene = crate::scene::blank();
        scene.actors = vec![actor(), actor()];
        let mut d = Document::new(scene, None);
        let source = Source::new("転送".into(), None, actor().motion, false, Some(0))?;
        d.transfer.queue.push_back(source);
        d.transfer.start(&d.scene.actors, 1, 0);
        let (first, input) = ReviewTicket::start(&mut d)?;
        assert!(ReviewTicket::start(&mut d).is_err());
        d.transfer.invalidate_review();
        let (second, next) = ReviewTicket::start(&mut d)?;
        let canceled = Plan::review(&first, input);
        assert!(canceled.is_err());
        first.finish(&mut d, canceled)?;
        assert!(d.transfer.reviewing());
        let result = Plan::review(&second, next)?;
        d.transfer.offset = "10".into();
        assert!(second.finish(&mut d, Ok(result)).is_err());
        assert!(!d.transfer.reviewing() && !d.transfer.ready(&d));
        let (stale, input) = ReviewTicket::start(&mut d)?;
        let result = Plan::review(&stale, input)?;
        d.changed += 1;
        assert!(stale.finish(&mut d, Ok(result)).is_err());
        assert!(d.transfer.plan.is_none());
        let (current, input) = ReviewTicket::start(&mut d)?;
        let result = Plan::review(&current, input)?;
        current.finish(&mut d, Ok(result))?;
        assert!(d.transfer.ready(&d));
        assert_eq!(d.transfer.plan.as_ref().unwrap().first, 18);
        assert_eq!(d.scene.actors[1].motion.bones["腕"].len(), 1);
        Ok(())
    }
    #[test]
    fn x_motion_merges_or_replaces_only_transform_and_undo_restores_all() -> Result<()> {
        let mut scene = crate::scene::blank();
        let mut x = actor();
        x.model.bones.clear();
        x.motion = Motion::default();
        x.accessory = [0, 10, 20]
            .map(|frame| AccessoryKey {
                frame,
                pos: glam::Vec3::Y,
                scale: 0.5 + frame as f32 / 20.,
                opacity: 0.8,
                parent: Some((0, 0)),
                hidden: frame == 10,
                shadow: frame != 0,
                ..Default::default()
            })
            .into();
        let original = x.accessory.clone();
        scene.actors = vec![actor(), x];
        let mut d = Document::new(scene, None);
        d.timeline.mode = crate::sheet::Mode::Graph;
        d.choose(Target::Accessory(1));
        d.transfer.targets.insert(1);
        let mut incoming = Motion::default();
        incoming.bones.insert(
            X_CENTER.into(),
            [0, 20]
                .map(|frame| BoneKey {
                    frame,
                    pos: glam::Vec3::X * frame as f32,
                    rot: glam::Quat::from_rotation_y(frame as f32 * 0.04),
                    curves: [[95, 0, 120, 50]; 4],
                    ..Default::default()
                })
                .into(),
        );
        let mut src = Source::new("X".into(), None, incoming, false, None)?;
        assert!(src.accepts(1, &d.scene.actors[1]));
        let keep = Plan::prepare(&d, &src, 0, Strategy::Keep)?;
        assert_eq!(keep.conflicts, 2);
        assert!(!keep.apply(&mut d)?);
        let replace = Plan::prepare(&d, &src, 0, Strategy::Replace)?;
        assert!(replace.apply(&mut d)?);
        let keys = &d.scene.actors[1].accessory;
        assert_eq!(keys.len(), 3);
        let (pos, rot) = crate::scene::bone(&src.data.bones[X_CENTER], 10.);
        assert!(keys[1].pos.distance(pos) < 1e-4);
        assert!(crate::scene::rotate(keys[1].rotation).dot(rot).abs() > 0.9999);
        assert!(keys[1].hidden && keys[1].shadow);
        assert_eq!(keys[1].parent, Some((0, 0)));
        assert_eq!((keys[1].scale, keys[1].opacity), (1., 0.8));
        d.sel.insert(10);
        assert_eq!(selection_category(&d), Some(false));
        assert_eq!(selection_motion(&d)?.bones[X_CENTER].len(), 1);
        d.history(false);
        assert_eq!(d.scene.actors[1].accessory, original);
        d.choose(Target::Camera);
        let merge = Plan::prepare(&d, &src, 5, Strategy::Merge)?;
        assert!(merge.apply(&mut d)?);
        assert!(d.target == Target::Accessory(1));
        let keys = &d.scene.actors[1].accessory;
        assert_eq!(keys[1].frame, 5);
        assert_eq!(keys[1].scale, 0.75);
        assert_eq!(keys[1].parent, Some((0, 0)));
        assert_eq!(keys[2], original[1]);
        d.history(false);
        Arc::make_mut(&mut src.data)
            .faces
            .insert("まばたき".into(), vec![FaceKey::default()]);
        assert!(!src.accepts(1, &d.scene.actors[1]));
        assert!(Plan::prepare(&d, &src, 0, Strategy::Merge).is_err());
        assert_eq!(d.scene.actors[1].accessory, original);
        Ok(())
    }
    #[test]
    fn transfer_and_undo_hold_parent_only_and_physics() -> Result<()> {
        let mut scene = crate::scene::blank();
        scene.actors = vec![actor(), actor()];
        let mut d = Document::new(scene, None);
        let mut motion = Motion::default();
        motion.bones.insert(
            "腕".into(),
            vec![BoneKey {
                frame: 2,
                pos: glam::Vec3::X,
                rot: glam::Quat::IDENTITY,
                ..Default::default()
            }],
        );
        motion.faces.insert(
            "別のモデル".into(),
            vec![FaceKey {
                frame: 2,
                value: 0.8,
            }],
        );
        motion.physics_off.insert("腕".into(), vec![2]);
        motion.switches.push(SwitchKey {
            frame: 2,
            visible: false,
            ik: BTreeMap::from([("不明IK".into(), false)]),
            ..Default::default()
        });
        let source = Source::new("sample".to_owned(), None, motion, false, None)?;
        d.transfer.targets = BTreeSet::from([0, 1]);
        let keep = Plan::prepare(&d, &source, 6, Strategy::Keep)?;
        assert_eq!(
            (keep.first, keep.last, keep.count, keep.conflicts),
            (8, 8, 6, 2)
        );
        assert!(keep.apply(&mut d)?);
        for a in &d.scene.actors {
            assert!(!a.motion.switches[0].visible);
            assert_eq!(a.motion.switches[0].parents, Some(BTreeMap::new()));
            assert!(!a.motion.switches[0].ik["不明IK"]);
            assert!(a.motion.physics_off.is_empty());
            assert_eq!(a.motion.bones["腕"][0].pos, glam::Vec3::ZERO);
        }
        d.history(false);
        let plan = Plan::prepare(&d, &source, 6, Strategy::Merge)?;
        assert!(plan.apply(&mut d)?);
        for a in &d.scene.actors {
            assert_eq!(a.motion.physics_off["腕"], [8]);
            assert_eq!(a.motion.bones["腕"][0].pos, glam::Vec3::X);
        }
        d.history(false);
        for a in &d.scene.actors {
            assert!(a.motion.switches[0].parent_only);
            assert!(a.motion.physics_off.is_empty());
        }
        assert!(Plan::prepare(&d, &source, LIMIT, Strategy::Merge).is_err());
        Ok(())
    }
}
