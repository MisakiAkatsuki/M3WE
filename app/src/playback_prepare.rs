//! Anticipate a mid-scene start while playback is stopped. The worker
//! never edits the active document and pressing Play never waits for it.
use super::Editor;
use crate::{
    edit::Document,
    motion::Scene,
    physics::{Cache, Options, PlaybackBase, PlaybackStep},
    ui::dynamics_panel::freeze_task::animation,
};
use std::{
    sync::{
        Arc, Mutex, mpsc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

// Keep the rewind checkpoints and just the latest chunk between them.
// The worker takes the snapshot before locking. Play never waits for it.
type LatestStep = Arc<Mutex<Option<PlaybackStep>>>;

struct Publisher {
    seconds: mpsc::Sender<PlaybackStep>,
    latest: LatestStep,
}

struct Progress {
    seconds: mpsc::Receiver<PlaybackStep>,
    latest: LatestStep,
}

fn progress_channel() -> (Publisher, Progress) {
    let (tx, rx) = mpsc::channel();
    let latest = LatestStep::default();
    (Publisher { seconds: tx, latest: latest.clone() }, Progress { seconds: rx, latest })
}

impl Publisher {
    fn publish(&self, step: PlaybackStep) -> bool {
        let next = if step.frame().is_multiple_of(30) {
            if self.seconds.send(step).is_err() {
                return false;
            }
            None
        } else {
            Some(step)
        };
        // Free the previous snapshot outside the critical section.
        let Ok(mut slot) = self.latest.lock() else { return false };
        let previous = std::mem::replace(&mut *slot, next);
        drop(slot);
        drop(previous);
        true
    }
}

impl Progress {
    fn drain(&self) -> Vec<PlaybackStep> {
        // Read the endpoint first so we cannot skip a whole second
        // published immediately before it.
        let latest = self.latest.try_lock().ok().and_then(|mut slot| slot.take());
        let mut steps: Vec<_> = self.seconds.try_iter().collect();
        if let Some(tail) = latest && steps.last().is_none_or(|p| p.frame() < tail.frame()) {
            steps.push(tail);
        }
        steps
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Start {
    owner: u64,
    // Background work uses a stable revision during view-only edits.
    // The editor cache and rendered image keep the actual document version.
    version: u64,
    frame: u32,
    base: PlaybackBase,
}

impl Start {
    fn same_revision(self, other: Self) -> bool {
        self.owner == other.owner && self.version == other.version && self.base == other.base
    }

    fn for_document(d: &Document) -> Option<Self> {
        Self::at(d, d.playback_positions(None).0)
    }

    fn at(d: &Document, frame: u32) -> Option<Self> {
        let base = d.cache.playback_base(&d.scene, d.version, &d.physics, frame)?;
        if d.has_drafts()
            || d.clip_state.preview.is_some()
            || !d.visual_mouth_preview()
            || !d.scene.actors.iter().any(|a| {
                a.model
                    .bodies
                    .iter()
                    .any(|b| matches!(b.mode, 1 | 2) && b.mass > 0. && b.bone.is_some())
            })
        {
            return None;
        }
        Some(Self {
            owner: d.mcp_id,
            version: d.playback_revision(),
            frame,
            base,
        })
    }

    fn calculate(
        self, s: &Scene, options: &Options, cancelled: &AtomicBool,
        progress: &Publisher, prefix: Vec<PlaybackStep>,
    ) -> Option<Cache> {
        if cancelled.load(Ordering::Acquire) {
            return None;
        }
        let mut cache = Cache::default();
        if !prefix.is_empty() {
            cache.accept_prepared_playback(s, self.version, options, self.frame, None, prefix.into_iter());
        }
        // Leave the first displayed pose for the normal viewport path.
        // Short chunks let a new seek cancel a running job between ticks.
        let mut at = cache.prepared_frame();
        // Never integrate from zero after losing a late-scene seed.
        if at < self.base.frame() {
            return None;
        }
        while at + 1 < self.frame {
            if cancelled.load(Ordering::Acquire) {
                return None;
            }
            // Resuming at e.g. 119F must still publish the 120F checkpoint.
            at = (at + 5).min((at / 30 + 1) * 30).min(self.frame - 1);
            cache.prepare_playback_chunk(s, at, self.frame, self.version, options);
            if at + 1 < self.frame
                && let Some(point) = cache.playback_step()
                && !progress.publish(point)
            {
                return None;
            }
        }
        Some(cache)
    }
}

pub(super) struct Preparation {
    start: Start,
    cancelled: Arc<AtomicBool>,
    progress: Option<Progress>,
    inherited: Vec<PlaybackStep>,
    ready: Option<Cache>,
    // Move, never clone, the last finished simulation across ruler moves.
    // Drop it as soon as the new position is ready or the revision changes.
    previous: Option<Cache>,
}

impl Preparation {
    // Repeated seeks can merge two jobs. Retain at most one partial
    // endpoint, strictly before the destination, after all whole seconds.
    fn retain_steps(steps: &mut Vec<PlaybackStep>, d: &Document, frame: u32) {
        steps.retain(|p| p.usable(d.playback_revision(), &d.physics, d.scene.actors.len(), frame));
        steps.sort_unstable_by_key(PlaybackStep::frame);
        steps.dedup_by_key(|p| p.frame());
        if let Some(last) = steps.last().map(PlaybackStep::frame) {
            steps.retain(|p| p.frame().is_multiple_of(30) || p.frame() == last);
        }
    }

    fn carry(&mut self, d: &Document, start: Start) -> (Option<Cache>, Vec<PlaybackStep>) {
        if start.owner != d.mcp_id || start.version != d.playback_revision() {
            return (None, Vec::new());
        }
        let cut = if self.start.same_revision(start) {
            None
        } else {
            // Never bridge projects, nonzero reset origins or unrelated
            // changes. A key affects the interpolation leading into it.
            let Some(limit) = d.playback_limit(self.start.version) else { return (None, Vec::new()) };
            if self.start.owner != start.owner || self.start.base != PlaybackBase::Cold
                || start.base != PlaybackBase::Cold || limit == 0
            {
                return (None, Vec::new());
            }
            Some(limit.min(start.frame))
        };
        self.cancelled.store(true, Ordering::Release);
        let mut steps = std::mem::take(&mut self.inherited);
        if let Some(progress) = self.progress.take() {
            steps.extend(progress.drain());
        }
        let mut prepared = self.ready.take().or_else(|| self.previous.take());
        if let Some(limit) = cut {
            // Only complete checkpoints cross this edit, never the old
            // solver, its later history, or any pending computations.
            if let Some(cache) = prepared.take() {
                steps.extend(cache.playback_prefix(0, limit));
            }
            steps.retain(|p| p.usable(self.start.version, &d.physics, d.scene.actors.len(), limit));
            steps = steps.into_iter().map(|p| p.retain_view_edit(self.start.version, start.version)).collect();
        }
        Self::retain_steps(&mut steps, d, start.frame);
        (prepared, steps)
    }

    fn prefix(&self, d: &Document) -> Vec<PlaybackStep> {
        let mut steps = self.previous.as_ref()
            .map_or_else(Vec::new, |c| c.playback_prefix(self.start.base.frame(), self.start.frame));
        steps.extend(self.inherited.iter().cloned());
        Self::retain_steps(&mut steps, d, self.start.frame);
        if steps.is_empty() && let Some(seed) = d.cache.playback_seed(self.start.base) {
            steps.push(seed.retain_view_edit(d.version, self.start.version));
        }
        steps
    }

    fn apply(&mut self, d: &mut Document, start: Start) {
        let (mut prepared, steps) = self.carry(d, start);
        if prepared.is_none() && steps.is_empty() {
            return;
        }
        // Only cross the revision boundary as the worker hands off its
        // result. This includes interrupted jobs with no finished cache.
        let version = d.version;
        if start.version != version && let Some(cache) = &mut prepared {
            cache.retain_view_edit(start.version, version, &d.physics);
        }
        let steps = steps.into_iter().map(|p| p.retain_view_edit(start.version, version));
        match start.base {
            PlaybackBase::Cold => d.cache.accept_prepared_playback(
                &d.scene, version, &d.physics, start.frame, prepared, steps,
            ),
            PlaybackBase::Live { .. } => {
                d.cache.continue_playback(start.base, start.frame, prepared, steps);
            }
        }
    }
}

impl Drop for Preparation {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

/// One cancellable job for the foreground document. Its receiver is read only
/// when the target changes or Play is pressed. A sleeping editor stays asleep.
pub(super) struct Pending {
    task: Preparation,
    due: Instant,
    result: Option<mpsc::Receiver<Cache>>,
}

impl Pending {
    fn launch(&mut self, d: &Document) {
        let start = self.task.start;
        let prefix = self.task.prefix(d);
        let scene = animation(&d.scene);
        let options = d.physics.clone();
        let stop = self.task.cancelled.clone();
        let (publish, progress) = progress_channel();
        let (tx, rx) = mpsc::channel();
        self.task.progress = Some(progress);
        self.result = Some(rx);
        // A failed launch leaves the ordinary synchronous playback path intact.
        let _ = std::thread::Builder::new().name("M3WE playback".into()).spawn(move || {
            if let Some(cache) = start.calculate(&scene, &options, &stop, &publish, prefix)
                && !stop.load(Ordering::Acquire) {
                let _ = tx.send(cache);
            }
        });
    }

    fn finish(mut self) -> Preparation {
        if let Some(mut cache) = self.result.and_then(|rx| rx.try_recv().ok()) {
            if let Some(previous) = self.task.previous.take() {
                cache.inherit_prepared_tail(previous);
            }
            self.task.progress = None;
            self.task.inherited.clear();
            self.task.ready = Some(cache);
        }
        self.task
    }
}

impl Editor {
    fn idle_start(&self) -> Option<Start> {
        if self.starter || self.shot.is_none() || self.exporting.is_some()
            || self.live.use_springs() && self.live.spring_status!="authored" || self.preset_wait().is_some() {
            return None;
        }
        let d = self.d();
        if self.owner != Some(d.mcp_id) || self.loading.contains(&d.mcp_id)
            || self.calculating.contains_key(&d.mcp_id)
            || d.physics.mode != crate::physics::Mode::Playback {
            return None;
        }
        // Cover both the usual transport and switching to "from cursor" after
        // a seek. Only fall back to a loop of the selected keys when idle.
        Start::for_document(d)
            .or_else(|| Start::at(d, d.frame))
            .or_else(|| Start::at(d, d.key_audition()?.span.0))
    }

    pub(super) fn prepare_playback_if_idle(&mut self) -> Option<Duration> {
        let Some(start) = self.idle_start() else {
            self.start_preparation = None;
            return None;
        };
        if self.start_preparation.as_ref().is_none_or(|p| p.task.start != start) {
            let (previous, inherited) = self.start_preparation.take()
                .map(|p| p.finish().carry(self.d(), start)).unwrap_or_default();
            self.dm().watch_playback_prefix(start.version);
            let task = Preparation { start, previous, inherited, ready: None,
                progress: None, cancelled: Arc::default() };
            // Debounce continuous scrubbing, not playback. No busy-wait or
            // background timer continues once the simulation has started.
            let due = Instant::now() + Duration::from_millis(24);
            self.start_preparation = Some(Pending { task, due, result: None });
        }
        let pending = self.start_preparation.as_mut()?;
        if pending.result.is_some() { return None }
        if let Some(wait) = pending.due.checked_duration_since(Instant::now()) {
            return Some(wait);
        }
        pending.launch(&self.tabs[self.index]);
        None
    }

    pub(super) fn take_prepared_playback(&mut self) {
        self.prefetched = None;
        if let Some(pending) = self.start_preparation.take()
            && let Some(start) = Start::at(self.d(), self.d().frame) {
            let initial = self.d().cache.prepared_frame();
            pending.finish().apply(self.dm(), start);
            let frame = self.d().cache.prepared_frame();
            self.prefetched = (frame != initial).then_some(frame);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::physics::Mode;

    fn document() -> anyhow::Result<Document> {
        let file = std::env::var_os("M3WE_TEST_SCENE").expect("M3WE_TEST_SCENE");
        let mut d = Document::open(file.as_ref())?;
        d.physics.mode = Mode::Playback;
        d.pmm_view.play_from_cursor = true;
        d.seek(120);
        d.cache.reset();
        Ok(d)
    }

    #[test]
    fn playback_prefix_follows_the_earliest_edited_bone_interval() {
        use crate::{model::{Body, Bone, Model}, motion::{Actor, BoneKey}, scene, track::Target};
        let mut scene = scene::blank();
        let mut model = Model::default();
        model.bones.push(Bone { name: "髪".into(), ..Default::default() });
        model.bodies.push(Body {
            bone: Some(0), mode: 2, mass: 1., size: glam::Vec3::splat(0.2), ..Default::default()
        });
        let mut actor = Actor { model, motion: Default::default(), accessory: vec![] };
        actor.motion.bones.insert("髪".into(), [0, 45, 90, 110, 120, 145].map(|frame| BoneKey {
            frame, pos: glam::Vec3::X * (frame as f32 * 0.1), curves: [scene::LINE; 4],
            ..Default::default()
        }).into());
        scene.actors.push(actor);
        let mut d = Document::new(scene, None);
        d.physics.mode = Mode::Playback;
        d.physics.modern = true;
        d.physics.noise = true;
        d.seek(120);
        let start = Start::at(&d, 120).unwrap();
        d.watch_playback_prefix(start.version);
        let (tx, rx) = progress_channel();
        let ready = start.calculate(&d.scene, &d.physics, &AtomicBool::new(false), &tx, vec![]).unwrap();
        let mut pending = Preparation {
            start, cancelled: Arc::default(), progress: Some(rx), inherited: vec![],
            previous: None, ready: None,
        };
        d.choose(Target::Bone(0, "髪".into()));
        d.axis = 0;
        let before = d.snapshot();
        d.scene.actors[0].motion.bones.get_mut("髪").unwrap()[3].pos.x += 2.;
        d.graph_preview_changed(&before, 110);
        d.commit_graph_key(before);
        d.choose(Target::Light);
        d.key_at(120, 0.375);
        d.choose(Target::Bone(0, "髪".into()));
        d.sel = [120].into();
        d.delete();
        d.history(false);
        d.history(true);
        let now = Start::at(&d, 120).unwrap();
        assert_eq!(d.playback_limit(start.version), Some(90));
        // A different project's work must never be used, even with
        // identical revision numbers and actor counts.
        pending.start.owner ^= 1;
        assert!(pending.carry(&d, now).1.is_empty());
        pending.start = start;
        let (_, prefix) = pending.carry(&d, now);
        assert_eq!(prefix.iter().map(PlaybackStep::frame).collect::<Vec<_>>(), [30, 60]);
        let (sender, _progress) = progress_channel();
        let mut resumed = now.calculate(&d.scene, &d.physics, &AtomicBool::new(false), &sender, prefix).unwrap();
        assert_eq!(resumed.prepared_frame(), 119);
        pending.ready = Some(ready);
        pending.apply(&mut d, now);
        assert!((60..90).contains(&d.cache.prepared_frame()));
        let fresh = Cache::default().pose(&d.scene, 120.5, d.version, &d.physics, true, false);
        for actual in [
            d.viewport_pose(120.5, true, "", 1.),
            resumed.pose(&d.scene, 120.5, now.version, &d.physics, true, false),
        ] {
            assert_eq!(actual[0].joints, fresh[0].joints);
            assert_eq!(actual[0].orientations, fresh[0].orientations);
        }
        d.edit_physics(|o| o.seed ^= 1);
        d.key_at(110, 15.);
        assert_eq!(d.playback_limit(start.version), None);
    }

    #[test]
    #[ignore = "set M3WE_TEST_SCENE to a model or scene with live physics"]
    fn prepared_and_cold_motion_match_including_fractional_poses() -> anyhow::Result<()> {
        let mut d = document()?;
        let start = Start::for_document(&d).unwrap();
        let begin = Instant::now();
        let animation = animation(&d.scene);
        let snapshot = begin.elapsed();
        let (sender, progress) = progress_channel();
        assert!(
            start
                .calculate(&animation, &d.physics, &AtomicBool::new(true), &sender, vec![])
                .is_none()
        );
        assert!(progress.drain().is_empty());
        let prepared = start
            .calculate(&animation, &d.physics, &AtomicBool::new(false), &sender, vec![])
            .unwrap();
        println!(
            "snapshot {snapshot:?}, including warm-up {:?}",
            begin.elapsed()
        );
        let mut reference = d.cache.clone();
        let steps = progress.drain();
        assert_eq!(steps.iter().map(PlaybackStep::frame).collect::<Vec<_>>(), [30, 60, 90, 115]);
        // Two interrupted seeks can leave both the previous and the
        // newest partial endpoint. A backward seek must exclude its target.
        let mut c = Cache::default();
        c.accept_prepared_playback(&d.scene, d.version, &d.physics, 95, None, steps[..3].iter().cloned());
        for at in [95, 100, 105] {
            c.prepare_playback_chunk(&animation, at, 120, d.version, &d.physics);
            assert!(sender.publish(c.playback_step().unwrap()));
        }
        let mut combined = progress.drain();
        assert_eq!(combined.len(), 1);
        combined.extend(steps.iter().cloned());
        Preparation::retain_steps(&mut combined, &d, 115);
        assert_eq!(combined.iter().map(PlaybackStep::frame).collect::<Vec<_>>(), [30, 60, 90, 105]);
        // These edits happen after the worker took its snapshot. Both a
        // partial handoff and a completed run must still serve the new image.
        let mut pending = Preparation {
            start, cancelled: Arc::default(), progress: Some(progress), inherited: vec![],
            previous: None, ready: None,
        };
        for step in steps {
            assert!(sender.publish(step));
        }
        d.choose(crate::track::Target::Camera);
        d.enter_property(6, -32.25)?;
        d.choose(crate::track::Target::Light);
        d.enter_property(0, 0.375)?;
        d.history(false);
        d.history(true);
        let now = Start::for_document(&d).unwrap();
        assert!(start == now && now.version != d.version);
        pending.apply(&mut d, now);
        let mut partial = std::mem::take(&mut d.cache);
        assert_eq!(partial.prepared_frame(), 115);
        assert!(!partial.cold_playback(d.version, &d.physics));
        let mut finished = Preparation {
            start, cancelled: Arc::default(), progress: None, inherited: vec![],
            previous: None, ready: Some(prepared),
        };
        finished.apply(&mut d, now);
        assert_eq!(d.cache.prepared_frame(), 119);
        assert!(Start::for_document(&d).is_none());
        for at in [120., 120.5, 121., 89., 123.] {
            reference.prepare_viewport(&d.scene, at, d.version, &d.physics, true);
            let expected = reference.pose(&d.scene, at, d.version, &d.physics, true, false);
            partial.prepare_viewport(&d.scene, at, d.version, &d.physics, true);
            let resumed = partial.pose(&d.scene, at, d.version, &d.physics, true, false);
            let actual = d.viewport_pose(at, true, "", 1.);
            for poses in [actual, resumed] {
                assert_eq!(poses.len(), expected.len());
                for (a, b) in poses.iter().zip(&expected) {
                    assert!(a.positions == b.positions && a.normals == b.normals);
                    assert!(a.joints == b.joints && a.orientations == b.orientations);
                }
            }
        }
        d.version += 1;
        assert!(Start::for_document(&d) != Some(start));
        d.cache.reset_bodies(d.frame, d.version);
        assert!(Start::for_document(&d).is_none());
        Ok(())
    }

    #[test]
    #[ignore = "set M3WE_TEST_SCENE to an animated model or scene with live physics"]
    fn repeated_seek_preparation_matches_a_fresh_start() -> anyhow::Result<()> {
        let d = document()?;
        let first = Start::for_document(&d).unwrap();
        let stop = AtomicBool::new(false);
        let (sender, rx) = progress_channel();
        let base = first.calculate(&animation(&d.scene), &d.physics, &stop, &sender, vec![]).unwrap();
        let mut previous = Preparation {
            start: first, previous: Some(base), cancelled: Arc::default(),
            progress: None, ready: None, inherited: Vec::new(),
        };
        assert_eq!(rx.drain().len(), 4);
        for (frame, crossings) in [(121, 0), (145, 1), (89, 0)] {
            let start = Start { frame, ..first };
            previous.start = start;
            let prepare = |reuse: bool| {
                let begin = Instant::now();
                let copy = animation(&d.scene);
                let prefix = if reuse { previous.prefix(&d) } else { vec![] };
                let cache = start.calculate(&copy, &d.physics, &stop, &sender, prefix).unwrap();
                let elapsed = begin.elapsed();
                assert_eq!(cache.prepared_frame(), frame - 1);
                let seconds = rx.drain().iter().filter(|p| p.frame().is_multiple_of(30)).count();
                (cache, elapsed, seconds)
            };
            let (mut fresh, full, _) = prepare(false);
            let (mut resumed, delta, published) = prepare(true);
            assert_eq!(published, crossings);
            println!("120 -> {frame}F prepare, including snapshot: full {full:?}, reuse {delta:?}");
            for at in [frame as f32, frame as f32 + 0.5, 59., 121.] {
                let a = fresh.pose(&d.scene, at, d.version, &d.physics, true, false);
                let b = resumed.pose(&d.scene, at, d.version, &d.physics, true, false);
                assert_eq!(a.len(), b.len());
                for (a, b) in a.iter().zip(&b) {
                    assert!(a.positions == b.positions && a.normals == b.normals);
                    assert!(a.joints == b.joints && a.orientations == b.orientations);
                }
            }
        }
        Ok(())
    }

    #[test]
    #[ignore = "set M3WE_TEST_SCENE to a scene longer than 600F with live physics"]
    fn late_seek_preserves_motion_and_rewind() -> anyhow::Result<()> {
        let mut d = document()?;
        d.start = 0;
        d.last = d.scene.end;
        anyhow::ensure!(d.last >= 600);
        let mut reference = d.cache.clone();
        let reference_version = d.version;
        for f in [441., 447., 451.] {
            reference.prepare_viewport(&d.scene, f, d.version, &d.physics, true);
            reference.pose(&d.scene, f, d.version, &d.physics, true, false);
            d.viewport_pose(f, true, "", 1.);
        }
        d.ruler_seek(570);
        d.choose(crate::track::Target::Camera);
        d.enter_property(6, -36.75)?;
        let start = Start::for_document(&d).unwrap();
        assert_ne!(start.version, d.version);
        assert_eq!(start.base, PlaybackBase::Live { origin: 441, at: 451 });
        let (sender, rx) = progress_channel();
        let mut pending = Preparation {
            start, cancelled: Arc::default(), progress: Some(rx), inherited: Vec::new(),
            previous: None, ready: None,
        };
        let begin = Instant::now();
        let ready = start.calculate(&animation(&d.scene), &d.physics, &pending.cancelled,
                                    &sender, pending.prefix(&d)).unwrap();
        println!("451 -> 570F preparation including snapshot: {:?}", begin.elapsed());
        assert_eq!(ready.prepared_frame(), 569);
        let steps = pending.progress.as_ref().unwrap().drain();
        assert_eq!(steps.iter().map(PlaybackStep::frame).collect::<Vec<_>>(), [480, 510, 540, 565]);
        pending.ready = Some(ready);
        pending.progress = None;
        d.history(false);
        // Preserve a late start across both timeline and audio changes
        // after the worker finished, including the original 441F origin.
        d.set_range(570, 600);
        d.set_marker(570, 570, Some("見直し".into()))?;
        d.set_audio_offset(12);
        let range = d.save_work_range("繰り返し")?;
        d.remove_work_range(range)?;
        d.history(false);
        d.history(true);
        let now = Start::for_document(&d).unwrap();
        assert!(start == now);
        pending.apply(&mut d, now);
        assert_eq!(d.cache.prepared_frame(), 569);
        for at in [570., 570.5, 571., 568., 568.5, 447., 450., 572.] {
            reference.prepare_viewport(&d.scene, at, reference_version, &d.physics, true);
            let expected = reference.pose(&d.scene, at, reference_version, &d.physics, true, false);
            let actual = d.viewport_pose(at, true, "", 1.);
            assert_eq!(actual.len(), expected.len());
            for (a, b) in actual.iter().zip(&expected) {
                assert!(a.positions == b.positions && a.normals == b.normals, "mesh at {at}");
                assert!(a.joints == b.joints && a.orientations == b.orientations, "rig at {at}");
            }
        }
        Ok(())
    }
}
