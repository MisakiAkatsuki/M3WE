//! Mouth motion for the viewport only. Never commit these lanes to the scene.
use super::{Document, FaceKey, Note, Region};
use crate::scene::Pose;
use std::sync::Arc;

enum SavedLayers {
    All(Arc<Vec<super::Layer>>),
    One(usize, super::Layer),
}

struct PreviewLanes<'a> {
    doc: &'a mut Document,
    actor: usize,
    originals: Vec<(String, Option<Arc<Vec<FaceKey>>>)>,
    drives_physics: bool,
    phrases: SavedLayers,
}

impl Document {
    /// The warm-up sees the saved motion, never the live pronunciation.
    /// Check all five current assignments because a tap or a boundary drag
    /// can change the active vowel without changing the document version.
    pub(crate) fn visual_mouth_preview(&self) -> bool {
        if !self.lyrics.wide {
            return true;
        }
        let Some(actor) = self.scene.actors.get(self.actor) else { return false };
        let m = &actor.model;
        (!m.has_bone_morphs && m.impulses.is_empty()) || (self.new_lyric_mapping()
            .is_ok_and(|names| names.iter().all(|n| n.is_empty() || m.visual_morph(n))
                && self.mouth_blends(None, &names).iter().flatten().all(|p| m.visual_morph(&p.name)))
            && self.last_timing().is_none_or(|r| r.notes.iter().filter_map(|n| n.shape.as_ref()).chain(r.extra_morphs())
                .all(|name| m.visual_morph(name))))
    }

    fn mouth_sample(
        &self,
        r: &Region,
        frame: f32,
        gain: f32,
        mapping: [String; 5],
    ) -> Vec<(String, Vec<FaceKey>)> {
        // A ripple can move several syllables past the cursor. Search the
        // displayed spans, keeping the two-frame ramps and their neighbours.
        let split = |before: fn(f32, u32, u32) -> bool| {
            let (mut lo, mut hi) = (0, r.notes.len());
            while lo < hi {
                let mid = lo + (hi - lo) / 2;
                let (a, b) = self.timing_span(r, mid);
                if before(frame, a, b) {
                    lo = mid + 1;
                } else {
                    hi = mid;
                }
            }
            lo
        };
        let from = split(|f, _, hi| (hi as f32) < f - 2.).saturating_sub(1);
        let to = (split(|f, lo, _| lo as f32 <= f + 2.) + 1).min(r.notes.len());
        let (start, end) = self.preview_bounds(r);
        let slider = self
            .lyrics
            .slider
            .filter(|s| s.actor == r.actor && s.region.is_none() && s.version == self.version);
        let local = Region {
            layer: None, score_timing: r.score_timing,
            blends: self.mouth_blends(r.layer.map(|_| r), &mapping),
            actor: r.actor,
            start,
            end,
            text: String::new(),
            gain,
            mapping,
            notes: (from..to)
                .map(|i| {
                    let n = &r.notes[i];
                    let (lo, hi) = self.timing_span(r, i);
                    let level = slider
                        .filter(|s| s.handle == super::Handle::Opening && s.note == i)
                        .map_or(n.level, |s| s.percent as f32 * 0.01);
                    Note {
                        shape: n.shape.clone(), parts: n.parts.clone(), close: self.preview_close(i, n), ease: n.ease,
                        overlap: self.preview_overlap(i, n),
                    join: self.preview_join(i, n),
                        text: String::new(),
                        lo,
                        hi,
                        vowel: n.vowel,
                        level,
                        lock: n.lock,
                    }
                })
                .collect(),
        };
        let eased = local.notes.iter().any(|n| n.ease != [0;2]).then(|| super::Layer::compile(&local));
        let mut channels = local.curves();
        let old = &self.scene.actors[r.actor].motion.faces;
        // During a rest, close the phrase's other vowels without hiding
        // unrelated authored channels. Only existing lanes need that override.
        for (v, name) in local.mapping.iter().enumerate() {
            if !name.is_empty()
                && old.contains_key(name)
                && !channels.contains_key(name)
                && r.notes.iter().any(|note| note.vowel == Some(v))
            {
                channels.insert(name.clone(), [(start, 0.)].into());
            }
        }
        for name in r.notes.iter().filter_map(|n| n.shape.as_ref()).chain(r.extra_morphs()) {
            if old.contains_key(name) { channels.entry(name.clone()).or_insert_with(|| [(start, 0.)].into()); }
        }
        for p in local.blends.iter().flatten() {
            if old.contains_key(&p.name) { channels.entry(p.name.clone()).or_insert_with(|| [(start, 0.)].into()); }
        }
        channels
            .into_iter()
            .map(|(name, row)| {
                if let Some(value) = eased.as_ref().and_then(|layer| layer.weight(&name,frame)) {
                    return (name,vec![FaceKey {frame:0,value}]);
                }
                let keys = row
                    .into_iter()
                    .map(|(frame, value)| FaceKey { frame, value })
                    .collect();
                (name, keys)
            })
            .collect()
    }

    pub(crate) fn viewport_pose(
        &mut self,
        frame: f32,
        playing: bool,
        text: &str,
        gain: f32,
    ) -> Vec<Pose> {
        self.cache.prepare_viewport(&self.scene, frame, self.version, &self.physics, playing);
        if playing && self.previewing_expression_mix() {
            // Sample at the scene clock, not the static inspection pose. The
            // temporary overrides are restored even if evaluation unwinds.
            let mut samples = Vec::new();
            if let Some(clip) = self.clip_state.draft.as_ref().filter(|c| {
                c.envelope
                    && c.actor == self.actor
                    && (c.start as f32..=c.end() as f32).contains(&frame)
            }) {
                for lane in &clip.lanes {
                    if let crate::clips::Lane::Face { name, keys } = lane {
                        let value = (crate::scene::face(keys, frame - clip.start as f32)
                            * clip.gain)
                            .clamp(0., 1.);
                        samples.push((name.clone(), vec![FaceKey { frame: 0, value }]));
                    }
                }
            }
            if !samples.is_empty() {
                return self.evaluate_preview_lanes(frame, playing, samples);
            }
        }
        if !self.lyrics.wide || (!playing && self.clip_state.preview.is_some()) {
            return self.evaluated(frame, playing);
        }
        // The playhead can be in the old span, the new span, or both. Evaluate
        // the tentative layer in all three cases, restoring the original on drop.
        if let Some(next) = &self.lyrics.track_preview
            && let Some(source) = self.timing_draft(text)
            && source.actor == self.actor && source.layer == Some(true)
            && next.actor == self.actor && next.layer == Some(true)
        {
            let bounds = (source.start, source.end);
            let touches = |r: &Region| (r.start as f32..=r.end as f32).contains(&frame);
            if bounds != (next.start, next.end) && (touches(source) || touches(next)) {
                let drives_physics = !self.visual_mouth_preview();
                let actor = self.actor;
                let motion = &mut self.scene.actors[actor].motion;
                if let Some((i, original)) = motion.preview_phrase_layer(bounds, next) {
                    let preview = PreviewLanes {
                        doc: self, actor, originals: Vec::new(), drives_physics,
                        phrases: SavedLayers::One(i, original),
                    };
                    if drives_physics { preview.doc.cache.clear_recent(); }
                    return preview.doc.evaluated(frame, playing);
                }
            }
            return self.evaluated(frame, playing);
        }
        let Some(r) = self.displayed_phrase(text).filter(|r| {
            let (start, end) = self.preview_bounds(r);
            r.actor == self.actor && !r.notes.is_empty() && r.layer != Some(false)
                && (start as f32..=end as f32).contains(&frame)
        }) else {
            return self.evaluated(frame, playing);
        };
        if r.layer.is_some() && !self.dragging_lyric_slider() {
            return self.evaluated(frame, playing);
        }
        let Ok(mapping) = self.new_lyric_mapping() else {
            return self.evaluated(frame, playing);
        };
        let sample = self.mouth_sample(r, frame, gain, mapping);
        self.evaluate_preview_lanes(frame, playing, sample)
    }

    fn evaluate_preview_lanes(
        &mut self,
        frame: f32,
        playing: bool,
        sample: Vec<(String, Vec<FaceKey>)>,
    ) -> Vec<Pose> {
        // Plain mouth shapes change the mesh, not the simulated bodies.
        // Keep recent poses for replaying the same phrase. Bone and impulse
        // overrides still require invalidation on both sides of the preview.
        let drives_physics = sample.iter().any(|(name, _)| !self.visual_morph(self.actor, name));
        if drives_physics {
            self.cache.clear_recent();
        }
        let mut preview = PreviewLanes {
            actor: self.actor,
            phrases: SavedLayers::All(std::mem::take(&mut self.scene.actors[self.actor].motion.phrases)),
            doc: self,
            originals: Vec::with_capacity(5),
            drives_physics,
        };
        let faces = &mut preview.doc.scene.actors[preview.actor].motion.faces;
        for (name, keys) in sample {
            let original = faces.insert(name.clone(), keys);
            preview.originals.push((name, original));
        }
        preview.doc.evaluated(frame, playing)
    }
}

impl Drop for PreviewLanes<'_> {
    fn drop(&mut self) {
        if self.drives_physics {
            self.doc.cache.clear_recent();
        }
        let motion = &mut self.doc.scene.actors[self.actor].motion;
        match &mut self.phrases {
            SavedLayers::All(layers) => std::mem::swap(&mut motion.phrases, layers),
            SavedLayers::One(i, original) => std::mem::swap(&mut Arc::make_mut(&mut motion.phrases)[*i], original),
        }
        let faces = &mut motion.faces;
        for (name, original) in self.originals.drain(..).rev() {
            if let Some(keys) = original {
                faces.restore(name, keys);
            } else {
                faces.remove(&name);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec3;

    #[test]
    fn mouth_warmup_checks_reassigned_groups_without_a_key_edit() -> anyhow::Result<()> {
        use crate::model::Morph;
        let mut d = Document::new(crate::test_scene::scene(), None);
        let m = &mut d.scene.actors[0].model;
        m.has_bone_morphs = true;
        let bone = m.morphs.len();
        m.morphs.push(Morph { name: "顎".into(), kind: 2, ..Default::default() });
        m.morphs.push(Morph {
            name: "口と顎".into(), kind: 0, members: vec![(bone, 1.)], ..Default::default()
        });
        d.lyrics.wide = true;
        d.set_lyric_spacing("あい", 12)?;
        let version = d.version;
        assert!(d.visual_mouth_preview());
        d.lyrics.draft_mappings.entry(0).or_default()[1] = Some("口と顎".into());
        assert!(!d.visual_mouth_preview());
        d.lyrics.draft_mappings.get_mut(&0).unwrap()[1] = Some("あ".into());
        assert!(d.visual_mouth_preview());
        assert_eq!(d.version, version);
        Ok(())
    }

    fn mouth_document() -> anyhow::Result<Document> {
        let mut scene = crate::scene::blank();
        let mut model = crate::model::Model::default();
        model.vertices.push(Default::default());
        for (name, axis) in [("あ", Vec3::X), ("い", Vec3::Y), ("まばたき", Vec3::Z)] {
            model.morphs.push(crate::model::Morph {
                name: name.into(),
                offsets: vec![(0, axis)],
                ..Default::default()
            });
        }
        let mut motion = crate::motion::Motion::default();
        for (name, value) in [("あ", 0.25), ("まばたき", 0.75)] {
            motion
                .faces
                .insert(name.into(), vec![FaceKey { frame: 0, value }]);
        }
        scene.actors.push(crate::motion::Actor {
            model,
            motion,
            accessory: vec![],
        });
        let mut d = Document::new(scene, None);
        d.start = 10;
        d.set_lyric_spacing("あい", 6)?;
        d.lyrics.wide = true;
        Ok(d)
    }

    #[test]
    fn viewport_drag_preview_unmasks_keys_and_restores_the_original_phrase() -> anyhow::Result<()> {
        let mut d = mouth_document()?;
        let mut source = d.last_timing().unwrap().clone();
        source.layer = Some(true);
        source.gain = 0.5;
        source.mapping = ["あ", "い", "", "", ""].map(str::to_owned);
        d.lyrics.timings.insert(0, source.clone());
        crate::lip::refresh_layers(&mut d.scene, std::slice::from_ref(&source));
        let moved = source.fit_phrase((16, 28))?;
        let mut committed = mouth_document()?;
        crate::lip::refresh_layers(&mut committed.scene, std::slice::from_ref(&moved));
        d.lyrics.track_preview = Some(moved);
        for frame in [12., 18., 24.] {
            let original = d.evaluated(frame, false)[0].positions[0];
            let expected = committed.evaluated(frame, false)[0].positions[0];
            assert_ne!(original, expected, "different mouth shape at {frame}");
            let preview = d.viewport_pose(frame, false, "あい", 0.5)[0].positions[0];
            assert_eq!(preview, expected, "drag preview at {frame}");
            assert_eq!(preview.z, 0.75, "keep the blink");
            assert_eq!(d.evaluated(frame, false)[0].positions[0], original);
        }
        assert!(d.undo.is_empty());
        Ok(())
    }

    #[test]
    fn viewport_plays_only_the_open_phrase_and_restores_expression_keys() -> anyhow::Result<()> {
        let mut d = mouth_document()?;
        let version = d.version;
        let authored = Vec3::new(0.25, 0., 0.75);
        for (frame, expected) in [
            (9.5, authored),
            (10., Vec3::new(0., 0., 0.75)),
            (11., Vec3::new(0.2, 0., 0.75)),
            (12., Vec3::new(0.4, 0., 0.75)),
            (18., Vec3::new(0., 0.275, 0.75)),
            (22., Vec3::new(0., 0., 0.75)),
            (22.5, authored),
        ] {
            let position = d.viewport_pose(frame, true, "あい", 0.5)[0].positions[0];
            assert!(
                (position - expected).length() < 1e-5,
                "frame {frame}: {position:?}"
            );
            assert_eq!(d.evaluated(frame, true)[0].positions[0], authored);
            assert_eq!(d.scene.actors[0].motion.faces.len(), 2);
        }
        assert_eq!(
            d.viewport_pose(12., false, "変更", 0.5)[0].positions[0],
            authored
        );
        d.lyrics.wide = false;
        assert_eq!(
            d.viewport_pose(12., true, "あい", 0.5)[0].positions[0],
            authored
        );
        // The ordinary Play button samples the selected mix on the same
        // clock and leaves existing mouth motion untouched.
        use crate::clips::{Action, composer::Command};
        d.timeline.mode = crate::sheet::Mode::Expressions;
        d.lyrics.mixing = true;
        d.clip_action_inner(Action::Compose(Command::AddMorph(2)))?;
        d.clip_action_inner(Action::Compose(Command::Level(35)))?;
        d.clip_state.preview = Some(4);
        d.seek(15);
        d.sync_mix_frame();
        assert_eq!(d.clip_state.preview, Some(5));
        let at_peak = d.viewport_pose(15., true, "", 1.)[0].positions[0];
        assert!(
            (at_peak - Vec3::new(0.25, 0., 0.35)).length() < 1e-5,
            "{at_peak:?}"
        );
        assert_eq!(d.viewport_pose(24., true, "", 1.)[0].positions[0], authored);
        assert_eq!(d.evaluated(15., true)[0].positions[0], authored);
        assert_eq!(d.version, version);
        assert!(d.undo.is_empty());
        Ok(())
    }
}
