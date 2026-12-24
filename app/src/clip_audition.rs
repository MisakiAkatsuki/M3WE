//! Preset playback shares the viewport, but has no transport or undo state.
use super::{Document, Lane, StudioClip};
use crate::presets::PlacementAnchor;
use anyhow::{Context as _, Result};
use glam::Vec3;
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Lens {
    #[default]
    Scene,
    Face,
    Body,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Command {
    Library(usize),
    Align(usize, PlacementAnchor),
    AlignPreview(usize),
    Play,
    Frame(u32),
    Lens(Lens),
    Close,
}
#[derive(Default)]
pub(crate) struct Audition {
    pub(crate) library: Option<(usize, StudioClip)>,
    pub(crate) lens: Lens,
    pub(crate) started: Option<Instant>,
    scrub: Option<Scrub>,
    // Remember the frame on the original scrub scale so retiming back and
    // forth cannot accumulate rounding or jump back to the placement anchor.
    manual_sample: Option<(u32, u32)>,
    bounds: std::cell::Cell<Option<RestBounds>>,
}

// Freeze the horizontal scale at mouse-down. Opening the preview adds controls
// to the inspector, and the pointer can cross the separate playback slider.
#[derive(Clone, Copy)]
struct Scrub {
    left: f32,
    width: f32,
    duration: u32,
}

impl Scrub {
    fn frame(self, x: f32) -> u32 {
        (((x - self.left) / self.width).clamp(0., 1.) * self.duration as f32).round() as u32
    }
}

#[derive(Clone, Copy)]
struct RestBounds {
    actor: usize,
    version: u64,
    lo: Vec3,
    hi: Vec3,
    eyes: Option<(Vec3, f32)>,
}

// Some models have a head pivot near the neck and no eye joints. Derive
// a stable focus from the *rest* eyelids, not the changing preview pose.
fn blink_bounds(model: &crate::model::Model, height: f32) -> Option<(Vec3, f32)> {
    let blink = model.morphs.iter().find(|m| m.panel == 2 && !m.offsets.is_empty()
        && (crate::presets::blink_label(&m.name) || crate::presets::blink_label(&m.english_name)))?;
    let mut lo = Vec3::splat(f32::INFINITY);
    let mut hi = Vec3::splat(f32::NEG_INFINITY);
    for &(i, delta) in &blink.offsets {
        if delta == Vec3::ZERO { continue; }
        let p = model.vertices.get(i)?.pos;
        lo = lo.min(p);
        hi = hi.max(p);
    }
    // Ignore empty, one-point or whole-body offsets.
    let extent = hi - lo;
    (extent.is_finite() && extent.x > height * 0.02 && extent.x < height * 0.5
        && extent.y < height * 0.25 && extent.z < height * 0.25)
        .then_some(((lo + hi) * 0.5, extent.x))
}

impl Document {
    pub(crate) fn previewing_expression_mix(&self) -> bool {
        self.timeline.mode == crate::sheet::Mode::Expressions
            && self.lyrics.mixing
            && self.clip_state.preview.is_some()
            && self.clip_state.audition.library.is_none()
            && self.clip_state.draft.as_ref().is_some_and(|clip| clip.envelope && clip.actor == self.actor)
    }

    pub(crate) fn sync_mix_frame(&mut self) {
        if self.previewing_expression_mix()
            && let Some(clip) = self.clip_state.draft.as_ref()
        {
            self.clip_state.preview = Some(self.frame.saturating_sub(clip.start).min(clip.duration));
            self.clip_state.audition.started = None;
        }
    }

    pub(crate) fn audition_clip(&self) -> Option<&StudioClip> {
        let state = &self.clip_state;
        state
            .audition
            .library
            .as_ref()
            .map(|(_, c)| c)
            .or(state.draft.as_ref())
    }

    fn retune_library_preview(
        &mut self,
        items: &[crate::presets::Item],
        gain: f32,
        speed: Option<f32>,
    ) -> Result<bool> {
        let Some((index, current)) = &self.clip_state.audition.library else {
            return Ok(false);
        };
        if self.clip_state.preview.is_none() || current.actor != self.actor {
            return Ok(false);
        }
        let item = items.get(*index).context("プリセットが見つかりません")?;
        // A shared adjustment that cannot change this particular preview
        // must not interrupt playback or jump from a scrubbed frame.
        if let Some(rate) = speed {
            let frames = item.trial_frames(rate);
            if frames == current.duration {
                return Ok(false);
            }
            if let Some(issue) = item.timing_issue(frames, &crate::presets::Compatibility::new(self)) {
                anyhow::bail!("{}", issue.message(frames, self.english_ui));
            }
        } else if current.gain == item.trial_strength(gain) {
            return Ok(false);
        }
        // Retime from the source so repeated changes don't accumulate rounding.
        // Strength alone can be updated in place even for large motion clips.
        let replacement = speed.map(|rate| item.clip_for(self, gain, rate, true)).transpose()?;
        let state = &mut self.clip_state;
        let (_, clip) = state.audition.library.as_mut().unwrap();
        if let Some(replacement) = replacement {
            *clip = replacement;
        } else {
            clip.set_gain(item.trial_strength(gain));
        }
        state.audition.started = None;
        state.audition.scrub = None;
        state.preview = Some(if let Some((at, duration)) = state.audition.manual_sample {
            crate::presets::scaled_frame(at, duration, clip.duration)
        } else if clip.envelope {
            clip.lanes.iter().filter_map(|lane| lane.frame(1)).max().unwrap_or(clip.anchor)
        } else {
            clip.anchor
        });
        Ok(true)
    }
    pub(crate) fn audition_lens(&self) -> Lens {
        if self.clip_state.preview.is_some() && !self.has_drafts() && !self.shelf_preview_active() {
            self.clip_state.audition.lens
        } else {
            Lens::Scene
        }
    }
}

pub(super) fn default_lens(clip: &StudioClip) -> Lens {
    if clip
        .lanes
        .iter()
        .any(|lane| matches!(lane, Lane::Bone { .. }))
    {
        Lens::Body
    } else {
        Lens::Face
    }
}

fn playback_frame(started: Instant, now: Instant, duration: u32) -> u32 {
    let elapsed = now.saturating_duration_since(started);
    let ticks = elapsed.as_nanos() * 30 / 1_000_000_000;
    ticks.min(duration as u128) as u32
}
impl Document {
    // The mesh in its rest pose stays fixed while the playback cursor moves.
    // Relinking an actor advances the document version, even at the same slot.
    fn audition_bounds(&self) -> RestBounds {
        let cache = &self.clip_state.audition.bounds;
        if let Some(bounds) = cache.get()
            && bounds.actor == self.actor
            && bounds.version == self.version
        {
            return bounds;
        }
        let mut bounds = RestBounds {
            actor: self.actor,
            version: self.version,
            lo: Vec3::splat(f32::INFINITY),
            hi: Vec3::splat(f32::NEG_INFINITY),
            eyes: None,
        };
        let model = &self.scene.actors[self.actor].model;
        for v in &model.vertices {
            bounds.lo = bounds.lo.min(v.pos);
            bounds.hi = bounds.hi.max(v.pos);
        }
        bounds.eyes = blink_bounds(model, bounds.hi.y - bounds.lo.y);
        cache.set(Some(bounds));
        bounds
    }

    /// Disposable work-view camera; neither the scene camera nor the editor
    /// orbit is keyed or modified when the user switches preview lenses.
    pub(crate) fn audition_camera(
        &self,
        poses: &[crate::scene::Pose],
        output: crate::scene::Camera,
    ) -> crate::scene::Camera {
        self.review_camera(poses,output,self.audition_lens())
    }

    pub(crate) fn expression_camera(&self,poses:&[crate::scene::Pose],output:crate::scene::Camera,body:bool)->crate::scene::Camera{
        let mut camera=self.review_camera(poses,output,if body{Lens::Body}else{Lens::Face});
        if !body && let (Some(pose),Some(actor))=(poses.get(self.actor),self.scene.actors.get(self.actor)){
            // Keep the face in front of the editor even during dance motion.
            if let Some(i)=actor.model.bones.iter().position(|b|b.name=="頭"||b.name.eq_ignore_ascii_case("head")||b.english_name.eq_ignore_ascii_case("head"))
                && let Some(q)=pose.orientations.get(i).filter(|q|q.is_finite()){
                camera.rotation=-crate::scene::angles(*q);
            }
            const LENS:f32=10.;
            let span=camera.distance*(0.5*camera.fov.to_radians()).tan();
            camera.fov=LENS;
            camera.output_fov=LENS;
            camera.distance=span/(0.5*LENS.to_radians()).tan();
        }
        camera
    }

    fn review_camera(&self,poses:&[crate::scene::Pose],output:crate::scene::Camera,lens:Lens)->crate::scene::Camera{
        if lens == Lens::Scene {
            return if self.using_output(false) {
                output
            } else {
                self.orbit.unwrap_or(output)
            };
        }
        let Some(pose) = poses.get(self.actor) else {
            return output;
        };
        let model = &self.scene.actors[self.actor].model;
        let RestBounds { lo, hi, eyes, .. } = self.audition_bounds();
        let extent = hi - lo;
        if !extent.is_finite() || extent.y < 0.001 {
            return output;
        }
        let joint = |jp: &str, en: &str| {
            model
                .bones
                .iter()
                .position(|b| {
                    b.name == jp
                        || b.name.eq_ignore_ascii_case(en)
                        || b.english_name.eq_ignore_ascii_case(en)
                })
                .and_then(|n| {
                    pose.joints
                        .get(n)
                        .filter(|p| p.is_finite())
                        .map(|p| (*p, model.bones[n].pos, n))
                })
        };
        let base = (lo + hi) * 0.5;
        let shift = joint("センター", "center")
            .or_else(|| joint("全ての親", "root"))
            .map_or(Vec3::ZERO, |(p, bind, _)| p - bind);
        let aspect = output.aspect.max(0.1);
        let (target, span, depth) = if lens == Lens::Face {
            let mut size = extent.y * 0.225;
            let mut focus = base + shift + Vec3::Y * extent.y * 0.39;
            let head = joint("頭", "head");
            if let (Some((l, ..)), Some((r, ..))) = (joint("左目", "eye_l"), joint("右目", "eye_r"))
            {
                size = size.max((r - l).length() * 3.4);
                focus = (l + r) * 0.5 - Vec3::Y * size * 0.05;
            } else if let Some((center, width)) = eyes {
                size = size.max(width * 1.65);
                let live = head.map_or(center + shift, |(p, bind, i)| {
                    let offset = center - bind;
                    p + pose.orientations.get(i).filter(|q| q.is_finite())
                        .map_or(offset, |q| *q * offset)
                });
                focus = live - Vec3::Y * size * 0.05;
            } else if let Some((head, ..)) = head {
                focus = head + Vec3::Y * size * 0.19;
            }
            (focus, size.max(size / aspect), size * 0.12)
        } else {
            (
                base + shift,
                (extent.x / aspect).max(extent.y) * 1.13,
                extent.z * 0.5,
            )
        };
        crate::scene::Camera {
            target,
            rotation: Vec3::ZERO,
            distance: -(depth + span * 0.5 / 13f32.to_radians().tan()),
            fov: 26.,
            output_fov: 26.,
            perspective: true,
            ..output
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn tuning_blink_preview_matches_placement_without_accumulating_changes() -> Result<()> {
        use crate::{model::{Model, Morph}, motion::{Actor, Motion}};
        let mut scene = crate::scene::blank();
        let mut model = Model::default();
        model.morphs.push(Morph { name: "まばたき".into(), panel: 2, ..Default::default() });
        scene.actors.push(Actor { model, motion: Motion::default(), accessory: vec![] });
        let mut doc = Document::new(scene, None);
        let items = [crate::presets::blink()?];
        doc.frame = 10;
        let clip = items[0].clip_for(&doc, 1., 1., true)?;
        doc.clip_state.audition.library = Some((0, clip));
        doc.clip_state.audition.started = Some(Instant::now());
        doc.clip_state.audition.lens = Lens::Body;
        doc.clip_state.preview = Some(8);
        // At 6 frames the closure and release keys would coincide. Reject
        // the change without losing the previous preview or its playback.
        assert!(doc.retune_library_preview(&items, 1., Some(1.25)).is_err());
        assert_eq!(doc.audition_clip().unwrap().duration, 8);
        assert!(doc.clip_state.audition.started.is_some());
        assert_eq!(doc.clip_state.preview, Some(8));
        for speed in [1.1, 0.5] {
            assert!(doc.retune_library_preview(&items, 1., Some(speed))?);
        }
        for gain in [0.9, 0.75] {
            assert!(doc.retune_library_preview(&items, gain, None)?);
        }
        let clip = doc.audition_clip().unwrap();
        assert_eq!((clip.start, clip.anchor, clip.duration, clip.gain), (6, 4, 16, 0.75));
        assert_eq!(doc.clip_state.preview, Some(4));
        assert_eq!(doc.audition_lens(), Lens::Body);
        assert!(doc.clip_state.audition.started.is_none());
        assert!(doc.undo.is_empty() && doc.scene.actors[0].motion.faces.is_empty());
        assert_eq!(doc.frame, 10);
        crate::presets::apply_scaled(&mut doc, &items[0], 0.75, 0.5)?;
        let keys = &doc.scene.actors[0].motion.faces["まばたき"];
        assert_eq!(keys.iter().map(|k| (k.frame, k.value)).collect::<Vec<_>>(),
            vec![(6, 0.), (10, 0.75), (12, 0.75), (22, 0.)]);
        Ok(())
    }

    #[test]
    fn audition_camera_keeps_live_head_tracking_and_refreshes_model_bounds() {
        use crate::model::{Bone, Model, Vertex};
        use crate::motion::Actor;

        let actor = |height: f32| Actor {
            model: Model {
                vertices: vec![
                    Vertex::default(),
                    Vertex {
                        pos: Vec3::Y * height,
                        ..Default::default()
                    },
                ],
                bones: vec![Bone {
                    name: "頭".into(),
                    ..Default::default()
                }],
                ..Default::default()
            },
            motion: Default::default(),
            accessory: vec![],
        };
        let mut scene = crate::scene::blank();
        scene.actors = vec![actor(10.), actor(20.)];
        let mut d = Document::new(scene, None);
        d.clip_state.preview = Some(0);
        d.clip_state.audition.lens = Lens::Face;
        let output = crate::scene::Camera::default();
        let mut poses = crate::scene::pose(&d.scene, 0.);
        let first = d.audition_camera(&poses, output);
        assert!(d.clip_state.audition.bounds.get().is_some());
        d.clip_state.preview = Some(1);
        poses[0].joints[0].x += 3.;
        let moved = d.audition_camera(&poses, output);
        assert_eq!(moved.target, first.target + Vec3::X * 3.);
        assert_eq!(moved.distance, first.distance);
        d.actor = 1;
        let taller = d.audition_camera(&poses, output);
        assert_eq!(taller.distance, first.distance * 2.);
        d.scene.actors[1] = actor(10.);
        d.mark();
        assert_eq!(d.audition_camera(&poses, output).distance, first.distance);
    }

    #[test]
    fn preview_ticks_at_thirty_and_stops_at_end() {
        let start = Instant::now();
        let frame = |n| playback_frame(start, start + Duration::from_millis(n), 8);
        assert_eq!(
            [
                frame(0),
                frame(33),
                frame(34),
                frame(167),
                frame(266),
                frame(267),
                frame(1000)
            ],
            [0, 0, 1, 5, 7, 8, 8]
        );
    }
}
