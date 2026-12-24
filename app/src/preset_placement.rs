//! Resolve placement on the same inclusive lane ranges that Buffer::insert replaces.
use super::{BoneKey, Buffer, Document, Keys, Lane, Placement, Scene, StudioClip};
use std::{collections::BTreeMap, sync::Arc};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Earlier,
    Later,
    Replace,
    Here,
}

#[derive(Debug, PartialEq)]
pub(crate) struct Track {
    pub name: String,
    pub bone: bool,
    pub start: u32,
    pub end: u32,
    pub replaced: Vec<u32>,
    pub removed: Vec<u32>,
}

#[derive(Debug, PartialEq)]
pub(crate) enum Protected {
    Clip(String, u32, u32),
    Speech(u32, u32),
}

#[derive(Debug, Default, PartialEq)]
pub(crate) struct Review {
    pub tracks: Vec<Track>,
    pub protected: Option<Protected>,
    pub earlier: Option<u32>,
    pub later: Option<u32>,
}

impl Review {
    pub(crate) fn is_clear(&self) -> bool {
        self.protected.is_none() && self.tracks.is_empty()
    }

    pub fn destination(&self, choice: Choice, start: u32) -> Option<u32> {
        match choice {
            Choice::Earlier => self.earlier,
            Choice::Later => self.later,
            Choice::Replace => (self.protected.is_none() && !self.tracks.is_empty()).then_some(start),
            Choice::Here => self.is_clear().then_some(start),
        }
    }
}

impl StudioClip {
    // The user can align the beginning, end or a preview frame. The first
    // maximum of the built-in blink still comes from its retimed second key.
    pub(crate) fn placement_marker(&self, start: u32, english: bool) -> (u32, &'static str) {
        if crate::presets::is_blink(self) && let Some(peak) = self.lanes[0].frame(1) {
            (start + peak, if english { "Peak" } else { "最も閉じた時" })
        } else {
            (start + self.anchor, if english { "Anchor" } else { "基準位置" })
        }
    }
}

// An existing [a,b] touches a lane with offsets [lo,hi] for all clip starts
// in [a-hi,b-lo]. Merge forbidden starts instead of probing one frame at a time.
pub(crate) struct Openings(Vec<(u32, u32)>);

fn openings(mut blocked: Vec<(i64, i64)>, limit: u32) -> Openings {
    blocked.sort_unstable();
    let mut cursor = 0;
    let mut available = Vec::new();
    let last = i64::from(limit);
    for (lo, hi) in blocked.into_iter().chain([(last + 1, last + 1)]) {
        let end = (lo - 1).min(last);
        if cursor <= end {
            available.push((cursor as u32, end as u32));
        }
        cursor = cursor.max(hi + 1);
        if cursor > last { break; }
    }
    Openings(available)
}

impl Openings {
    fn nearest(&self, blocked_start: u32) -> (Option<u32>, Option<u32>) {
        let i = self.0.partition_point(|&(_, end)| end < blocked_start);
        (i.checked_sub(1).map(|index| self.0[index].1), self.0.get(i).map(|r| r.0))
    }
}

// Keep the shared key arrays, including absent tracks and physics switches.
// The preview lasts for just one synchronous pose evaluation, never a draw
// callback, a save or a document revision.
struct PlacementSample<'a> {
    scene: &'a mut Scene,
    actor: usize,
    faces: Vec<(String, Option<Arc<Vec<super::FaceKey>>>)>,
    bones: Vec<(String, Option<Arc<Vec<BoneKey>>>, Option<Vec<u32>>)>,
}

impl Drop for PlacementSample<'_> {
    fn drop(&mut self) {
        let m = &mut self.scene.actors[self.actor].motion;
        for (name, old) in self.faces.drain(..).rev() {
            if let Some(keys) = old { m.faces.restore(name, keys); }
            else { m.faces.remove(&name); }
        }
        for (name, old, flags) in self.bones.drain(..).rev() {
            if let Some(keys) = old { m.bones.restore(name.clone(), keys); }
            else { m.bones.remove(&name); }
            if let Some(flags) = flags { m.physics_off.insert(name, flags); }
            else { m.physics_off.remove(&name); }
        }
    }
}

impl Document {
    pub(crate) fn placement_pose(&mut self, clip: &StudioClip, frame: f32) -> Vec<crate::scene::Pose> {
        // Use the same splice as confirmation. A lane starting after the
        // anchor can interpolate from a key outside the placement.
        let actor = clip.actor;
        let mut visual = true;
        let mut changes = Vec::with_capacity(clip.lanes.len());
        for lane in &clip.lanes {
            visual &= matches!(lane, Lane::Face { name, .. } if self.visual_morph(actor, name));
            let mut buf = Buffer::load(self, &lane.target(actor));
            buf.insert(clip, lane);
            changes.push((lane.name().to_owned(), buf));
        }
        let mut sample = PlacementSample {
            scene: &mut self.scene, actor, faces: Vec::new(), bones: Vec::new(),
        };
        let m = &mut sample.scene.actors[actor].motion;
        for (name, buf) in changes {
            match buf.keys {
                Keys::Face(keys) => {
                    let old = m.faces.insert(name.clone(), keys);
                    sample.faces.push((name, old));
                }
                Keys::Bone(keys) => {
                    let old = m.bones.insert(name.clone(), keys);
                    let flags = if buf.off.is_empty() { m.physics_off.remove(&name) }
                        else { m.physics_off.insert(name.clone(), buf.off.into_iter().collect()) };
                    sample.bones.push((name, old, flags));
                }
                _ => unreachable!("only bone and face lanes can be placed"),
            }
        }
        // Mesh-only edits can reuse the original rig. For body motion keep
        // baked results but do not seed the live solver with speculative poses.
        let mut isolated;
        let cache = if visual { &mut self.cache } else {
            isolated = self.cache.clone();
            &mut isolated
        };
        cache.prepare_viewport(sample.scene, frame, self.version, &self.physics, false);
        cache.pose(sample.scene, frame, self.version, &self.physics, false, false)
    }

    /// Reuse the gap index only for the same document revision and retimed
    /// preset. Confirmation always builds a new index from the current keys.
    pub(crate) fn review_placement(
        &self, clip: &StudioClip, mode: Placement, cache: &mut Option<Openings>,
    ) -> Review {
        let mut tracks = Vec::new();
        let mut offsets = BTreeMap::new();
        for lane in &clip.lanes {
            let target = lane.target(clip.actor);
            let (start, end) = Buffer::range(clip, lane);
            let (_, keys) = target.frames_in(&self.scene, start, end);
            offsets.insert(target, (i64::from(start - clip.start), i64::from(end - clip.start)));
            if keys.is_empty() { continue; }
            let mut i = 0;
            let (replaced, removed) = keys.into_iter().partition(|&frame| {
                let f = frame - clip.start;
                while lane.frame(i).is_some_and(|k| k < f) { i += 1; }
                lane.frame(i) == Some(f)
            });
            tracks.push(Track {
                name: lane.name().to_owned(), bone: matches!(lane, Lane::Bone { .. }),
                start, end, replaced, removed,
            });
        }

        let mut protected = None;
        let mut blocked = Vec::new();
        let here = i64::from(clip.start);
        // A gap between two keys belonging to another clip is still occupied.
        for placed in self.clips.iter().filter(|p| p.actor == clip.actor) {
            for lane in &placed.lanes {
                let Some(&(lo, hi)) = offsets.get(&lane.target(placed.actor)) else { continue };
                let (a, b) = Buffer::range(placed, lane);
                let span = (i64::from(a) - hi, i64::from(b) - lo);
                if protected.is_none() && span.0 <= here && here <= span.1 {
                    protected = Some(Protected::Clip(placed.name.clone(), a, b));
                }
                blocked.push(span);
            }
        }
        if mode != Placement::Keys && clip.lyrics.is_some() {
            for r in self.lyrics.regions.iter().filter(|r| r.actor == clip.actor) {
                // Speech regions meet at a boundary without overlapping.
                let span = (i64::from(r.start) + 1 - i64::from(clip.duration), i64::from(r.end) - 1);
                if protected.is_none() && span.0 <= here && here <= span.1 {
                    protected = Some(Protected::Speech(r.start, r.end));
                }
                blocked.push(span);
            }
        }
        if protected.is_none() && tracks.is_empty() { return Review::default(); }

        // Only search the rest of the scene after a collision. Include tracks
        // that were clear at the original position, and never extend the scene.
        let (earlier, later) = if let Some(last) = self.scene.end.checked_sub(clip.duration) {
            cache.get_or_insert_with(|| {
                for (target, (lo, hi)) in offsets {
                    let (_, keys) = target.frames_in(&self.scene, 0, self.scene.end);
                    blocked.extend(keys.into_iter().map(|f| (i64::from(f) - hi, i64::from(f) - lo)));
                }
                openings(blocked, last)
            }).nearest(clip.start)
        } else {
            (None, None)
        };
        Review { tracks, protected, earlier, later }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::motion::FaceKey;
    use crate::{sheet::Mode, track::Target};

    #[test]
    fn blink_marker_follows_key_timing_even_when_aligned_by_the_end() -> anyhow::Result<()> {
        let mut d = Document::new(crate::test_scene::scene(), None);
        d.seek(40);
        let mut item = crate::presets::blink()?;
        item.placement_anchor = crate::presets::PlacementAnchor::End;
        let mut clip = item.clip_for(&d, 1., 0.5, false)?;
        assert_eq!((clip.start, clip.anchor), (24, 16));
        assert_eq!(clip.placement_marker(24, true), (28, "Peak"));
        clip.id = "custom".into();
        assert_eq!(clip.placement_marker(24, false), (40, "基準位置"));
        Ok(())
    }

    #[test]
    fn placement_preview_matches_commit_and_restores_tracks() -> anyhow::Result<()> {
        for mixed in [false, true] {
            let mut d = Document::new(crate::test_scene::scene(), None);
            d.seek(40);
            let mut clip = crate::presets::blink()?.clip_for(&d, 1., 1., false)?;
            if mixed {
                clip.lanes.push(Lane::Bone {
                    name: "右腕".into(),
                    keys: vec![BoneKey {
                        frame: 4, rot: glam::Quat::from_rotation_z(1.2),
                        curves: [crate::scene::LINE; 4], ..Default::default()
                    }],
                    off: vec![4],
                });
                clip.lanes.push(Lane::Face {
                    name: "困る".into(), keys: vec![FaceKey { frame: 2, value: 0.5 }],
                });
            }
            let original = d.scene.actors[0].motion.clone();
            let version = d.version;
            let before = d.evaluated(40., false);
            let preview = d.placement_pose(&clip, 40.);
            let m = &d.scene.actors[0].motion;
            assert_eq!(m.faces, original.faces);
            assert_eq!(m.bones, original.bones);
            assert_eq!(m.physics_off, original.physics_off);
            assert!(d.undo.is_empty() && d.version == version && d.clips.is_empty());
            assert!(before[0].positions != preview[0].positions);
            assert!(before[0].positions == d.evaluated(40., false)[0].positions);
            assert_eq!(d.place_library_clip_at(clip, Placement::Keys, 38, false)?, None);
            let placed = d.evaluated(40., false);
            assert!(preview[0].positions == placed[0].positions);
            assert!(preview[0].joints == placed[0].joints);
        }
        Ok(())
    }

    #[test]
    fn alternate_position_respects_offsets_on_initially_clear_tracks() -> anyhow::Result<()> {
        let mut d = Document::new(crate::test_scene::scene(), None);
        d.timeline.mode = Mode::Overview;
        let mouth = Target::Face(0, "あ".into());
        d.choose(mouth.clone());
        d.seek(20);
        let mut clip = crate::presets::blink()?.clip_for(&d, 1., 1., false)?;
        // 26–34 F would fit the eyes, but the sole mouth key at +4 would hit 30 F.
        clip.lanes.push(Lane::Face {
            name: "あ".into(), keys: vec![FaceKey { frame: 4, value: 0.5 }],
        });
        let r = d.review_placement(&clip, Placement::Keys, &mut None);
        assert_eq!(r.tracks.len(), 1);
        assert_eq!((r.earlier, r.later), (Some(9), Some(27)));
        let original = d.scene.actors[0].motion.faces.clone();
        let start = r.destination(Choice::Later, clip.start).unwrap();
        assert_eq!(d.place_library_clip_at(clip, Placement::Keys, start, false)?, None);
        assert_eq!(d.frame, 29);
        assert!(d.clips.is_empty());
        assert!(d.target == mouth);
        assert_eq!(d.sel, [31].into());
        let placed = d.current_keys();
        assert_eq!(placed.len(), 2);
        assert_eq!(placed[&Target::Face(0, "まばたき".into())], [27, 29, 30, 35].into());
        d.history(false);
        assert_eq!(d.scene.actors[0].motion.faces, original);
        assert!(d.current_keys().is_empty());
        d.history(true);
        assert!(d.current_keys() == placed);
        Ok(())
    }

    #[test]
    fn placement_keeps_single_track_views_and_restores_previous_target() -> anyhow::Result<()> {
        for mode in [Mode::Graph, Mode::Axes] {
            let mut d = Document::new(crate::test_scene::scene(), None);
            let mouth = Target::Face(0, "あ".into());
            let eye = Target::Face(0, "まばたき".into());
            d.timeline.mode = mode;
            d.choose(mouth.clone());
            d.sel = [30, 45].into();
            d.seek(45);
            d.graph.left = 0.;
            d.graph.span = 20.;
            let clip = crate::presets::blink()?.clip_for(&d, 1., 1., false)?;
            assert_eq!(d.place_library_clip_at(clip, Placement::Independent, 43, false)?, None);
            assert!(d.timeline.mode == mode && d.target == eye);
            assert_eq!(d.graph.span, 20.);
            assert!(d.graph.left <= 43. && d.graph.left + d.graph.span >= 51.);
            assert_eq!(d.sel, [43, 45, 46, 51].into());
            assert!(d.timeline.group.is_empty());
            d.history(false);
            assert!(d.target == mouth && d.timeline.mode == mode);
            assert_eq!(d.sel, [30, 45].into());
            d.history(true);
            assert!(d.target == eye && d.timeline.mode == mode);
            assert_eq!(d.sel, [43, 45, 46, 51].into());
        }
        Ok(())
    }

    #[test]
    fn protected_clip_interior_cannot_be_replaced_or_offered_as_a_gap() -> anyhow::Result<()> {
        let mut d = Document::new(crate::test_scene::scene(), None);
        d.seek(45);
        let clip = crate::presets::blink()?.clip_for(&d, 1., 1., false)?;
        let mut held = clip.clone();
        held.duration = 20;
        held.lanes = vec![Lane::Face { name: "まばたき".into(), keys: vec![
            FaceKey { frame: 0, value: 0.5 }, FaceKey { frame: 20, value: 0.5 },
        ] }];
        assert_eq!(d.place_library_clip_at(held, Placement::Independent, 40, false)?, None);
        let r = d.review_placement(&clip, Placement::Keys, &mut None);
        assert!(r.tracks.is_empty());
        assert!(r.destination(Choice::Replace, clip.start).is_none());
        assert_eq!((r.earlier, r.later), (Some(31), Some(61)));
        Ok(())
    }
}
