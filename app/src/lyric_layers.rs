//! Project-owned dialogue tracks. Motion.faces remains editable under a muted or active phrase.
use super::{Document, FaceKey, Region};
use crate::motion::{Motion, Scene};
use anyhow::{Context, Result, ensure};
use std::{collections::BTreeMap, sync::Arc};

#[derive(Clone, Debug)]
pub(crate) struct Layer {
    start: u32,
    end: u32,
    lanes: BTreeMap<String, Vec<FaceKey>>,
    ramps: BTreeMap<String, BTreeMap<u32, Ramp>>,
}

#[derive(Clone, Debug)]
struct Ramp {
    start: u32,
    end: u32,
    a: f32,
    b: f32,
    kind: u8,
}

impl Ramp {
    fn sample(&self, frame: f32) -> f32 {
        let t = (frame - self.start as f32) / (self.end - self.start) as f32;
        self.a + (self.b - self.a) * super::ease_weight(self.kind, t)
    }
}

impl Layer {
    pub(crate) fn compile(r: &Region) -> Self {
        let (mut lanes, adjusted) = r.mouth_curves();
        // Silence is an explicit closed mouth, including vowels absent from this reading.
        // Leave unrelated facial animation (e.g. blinks) alone.
        for name in r.mapping.iter().filter(|n| !n.is_empty()) {
            lanes.entry(name.clone()).or_default();
        }
        let mut ramps = BTreeMap::<String, BTreeMap<u32, Ramp>>::new();
        for (n, name, _) in r.weighted_sounds() {
            if n.ease == [0; 2] || !n.join.legacy() {
                continue;
            }
            let Some(row) = lanes.get(name) else { continue };
            let peak = if r.score_timing {
                n.lo
            } else {
                n.lo + ((n.hi - n.lo) / 2).min(2)
            };
            let release = super::Note::release(peak, n.hi, n.close);
            let attack = if r.score_timing {
                peak.saturating_sub(2).max(r.start)
            } else {
                n.lo
            };
            for (start, end, kind) in [(attack, peak, n.ease[0]), (release, n.hi, n.ease[1])] {
                if kind == 0 || end <= start || adjusted.get(name).is_some_and(|segments|
                    segments.iter().any(|&(a,b,_)| a < end && b > start)) {
                    continue;
                }
                let Some((&start, &a)) = row.range(start..end).next_back() else {
                    continue;
                };
                let Some(&b) = row.get(&end) else { continue };
                if a != b {
                    ramps.entry(name.clone()).or_default().insert(
                        start,
                        Ramp {
                            start,
                            end,
                            a,
                            b,
                            kind,
                        },
                    );
                }
            }
        }
        for (name, segments) in adjusted {
            let row = &lanes[&name];
            for (start, end, kind) in segments {
                if kind == 0 || start >= end { continue; }
                let (Some(&a), Some(&b)) = (row.get(&start), row.get(&end)) else { continue };
                if a != b {
                    ramps.entry(name.clone()).or_default().insert(start, Ramp { start, end, a, b, kind });
                }
            }
        }
        let lanes = lanes
            .into_iter()
            .map(|(name, mut row)| {
                row.entry(r.start).or_insert(0.);
                row.entry(r.end).or_insert(0.);
                (
                    name,
                    row.into_iter()
                        .map(|(frame, value)| FaceKey { frame, value })
                        .collect(),
                )
            })
            .collect();
        Self {
            start: r.start,
            end: r.end,
            lanes,
            ramps,
        }
    }

    pub(crate) fn opening(&self, frame: f32, gain: f32) -> f32 {
        let sum: f32 = self.lanes.keys().filter_map(|name| self.weight(name,frame)).sum();
        (sum / gain.max(0.0001)).clamp(0.,1.)
    }

    // Plot exactly the same piecewise curve as playback. Sample only eased segments.
    pub(crate) fn plot(&self, name: &str, x: impl Fn(f32)->f32, width:f32) -> Vec<(f32,f32)> {
        let Some(keys) = self.lanes.get(name) else {return vec![]};
        let mut points = Vec::new();
        let ramps = self.ramps.get(name);
        for pair in keys.windows(2) {
            let (a,b) = (&pair[0], &pair[1]);
            let left = x(a.frame as f32);
            let right = x(b.frame as f32);
            if right < 0. || left > width || (a.value == 0. && b.value == 0.) { continue; }
            points.push((left, a.value));
            if let Some(ramp) = ramps.and_then(|row| row.get(&a.frame)) {
                let count = ((right-left) / 3.).clamp(4.,36.) as u32;
                for i in 1..count {
                    let f = a.frame as f32 + (b.frame-a.frame) as f32 * i as f32 / count as f32;
                    points.push((x(f), ramp.sample(f)));
                }
            }
            points.push((right, b.value));
        }
        points
    }

    pub(crate) fn weight(&self, name: &str, f: f32) -> Option<f32> {
        if let Some((_, ramp)) = self
            .ramps
            .get(name)
            .and_then(|row| row.range(..=f as u32).next_back())
            && f <= ramp.end as f32
        {
            return Some(ramp.sample(f));
        }
        Some(crate::scene::face(self.lanes.get(name)?, f))
    }
}

pub(crate) fn refresh_layers(scene: &mut Scene, regions: &[Region]) {
    for (i, a) in scene.actors.iter_mut().enumerate() {
        let mut layers: Vec<_> = regions
            .iter()
            .filter(|r| {
                r.actor == i
                    && r.layer == Some(true)
                    && r.start < r.end
                    && r.end <= 1_000_000
                    && r.notes
                        .iter()
                        .all(|n| n.lo < n.hi && n.lo >= r.start && n.hi <= r.end)
            })
            .map(Layer::compile)
            .collect();
        layers.sort_by_key(|r| r.start);
        a.motion.phrases = Arc::new(layers);
    }
}

impl Motion {
    // Dragging is constrained by neighbouring phrases. Replace only this slot
    // so adjoining frames, other speakers and the underlying keys stay intact.
    pub(super) fn preview_phrase_layer(
        &mut self, source: (u32, u32), next: &Region,
    ) -> Option<(usize, Layer)> {
        let i = self.phrases.binary_search_by_key(&source.0, |r| r.start).ok()?;
        if self.phrases[i].end != source.1
            || (i > 0 && self.phrases[i - 1].end > next.start)
            || self.phrases.get(i + 1).is_some_and(|r| r.start < next.end)
        {
            return None;
        }
        let original = std::mem::replace(&mut Arc::make_mut(&mut self.phrases)[i], Layer::compile(next));
        Some((i, original))
    }

    pub(crate) fn phrase_value(&self, name: &str, f: f32) -> Option<f32> {
        let i = self.phrases.partition_point(|r| r.start as f32 <= f);
        let layer = self.phrases.get(i.checked_sub(1)?)?;
        if f > layer.end as f32 {
            return None;
        }
        layer.weight(name, f)
    }

    /// Flatten only the interchange copy. Guard keys prevent interpolation from
    /// leaking a replacement into neighbouring frames outside the region.
    pub(crate) fn bake_phrases(&mut self, end: u32) {
        let layers = std::mem::take(&mut self.phrases);
        let mut rows = BTreeMap::<String, BTreeMap<u32, f32>>::new();
        for layer in layers.iter() {
            for (name, keys) in &layer.lanes {
                let original = self.faces.get(name).map_or(&[][..], Vec::as_slice);
                let row = rows
                    .entry(name.clone())
                    .or_insert_with(|| original.iter().map(|k| (k.frame, k.value)).collect());
                for frame in [
                    layer.start.checked_sub(1),
                    (layer.end < end).then_some(layer.end + 1),
                ]
                .into_iter()
                .flatten()
                {
                    row.entry(frame)
                        .or_insert_with(|| crate::scene::face(original, frame as f32));
                }
                let remove: Vec<_> = row.range(layer.start..=layer.end).map(|(&f, _)| f).collect();
                for f in remove {
                    row.remove(&f);
                }
                row.extend(keys.iter().map(|k| (k.frame, k.value)));
                if let Some(ramps) = layer.ramps.get(name) {
                    for ramp in ramps.values() {
                        for frame in ramp.start + 1..ramp.end {
                            row.insert(frame, ramp.sample(frame as f32));
                        }
                    }
                }
            }
        }
        for (name, row) in rows {
            self.faces.insert(
                name,
                row.into_iter()
                    .map(|(frame, value)| FaceKey { frame, value })
                    .collect(),
            );
        }
    }
}

impl Document {
    pub(crate) fn set_phrase_layer(&mut self, index: Option<usize>, next: Option<Region>) -> Result<usize> {
        self.set_phrase_with_media(index, next, None)
    }
    pub(super) fn set_phrase_with_media(&mut self, index: Option<usize>, next: Option<Region>,
        media: Option<Box<super::voicevox::Media>>) -> Result<usize> {
        let i = index.unwrap_or(self.lyrics.regions.len());
        let before = index
            .map(|i| {
                self.lyrics
                    .regions
                    .get(i)
                    .cloned()
                    .context("対象のセリフがありません")
            })
            .transpose()?;
        ensure!(
            before.as_ref().is_none_or(|r| r.actor == self.actor),
            "対象モデルを確認してください"
        );
        if let Some(r) = &next {
            ensure!(
                r.actor == self.actor && !r.notes.is_empty() && r.start < r.end && r.end <= 1_000_000,
                "セリフの範囲を確認してください"
            );
            ensure!(
                !self
                    .lyrics
                    .regions
                    .iter()
                    .enumerate()
                    .any(|(j, v)| i != j && v.actor == r.actor && v.start < r.end && v.end > r.start),
                "ほかのセリフと重なっています。区間を調整してください"
            );
        } else {
            ensure!(index.is_some(), "削除するセリフを選んでください");
        }
        if before == next {
            return Ok(i);
        }
        let mut edit = self.snapshot_tracks(std::iter::empty());
        edit.view_target = Some(self.target.clone());
        // Older files have no recoverable pre-placement curve. Migrate only
        // exact generated keys. Preserve any extra or manually corrected keys.
        if let Some(old) = before.as_ref().filter(|r| r.layer.is_none()) {
            let channels = old.curves();
            let targets: Vec<_> = channels
                .keys()
                .map(|n| crate::track::Target::Face(self.actor, n.clone()))
                .collect();
            edit = self.snapshot_tracks(&targets);
            edit.view_target = Some(self.target.clone());
            let faces = &mut self.scene.actors[self.actor].motion.faces;
            for (name, row) in channels {
                if let Some(keys) = faces.get(&name) {
                    let keep: Vec<_> = keys
                        .iter()
                        .filter(|k| row.get(&k.frame) != Some(&k.value))
                        .cloned()
                        .collect();
                    if keep.is_empty() {
                        faces.remove(&name);
                    } else {
                        faces.insert(name, keep);
                    }
                }
            }
        }
        if let Some(r) = &next {
            self.extend(r.end);
            if before.is_some() {
                self.lyrics.regions[i] = r.clone();
            } else {
                self.lyrics.regions.push(r.clone());
            }
        } else {
            self.lyrics.phrase_views = std::mem::take(&mut self.lyrics.phrase_views)
                .into_iter().filter(|(slot, _)| *slot != i)
                .map(|(slot, view)| (slot - usize::from(slot > i), view)).collect();
            self.lyrics.regions.remove(i);
        }
        edit.voice_media = media;
        if let Some(media) = &mut edit.voice_media {
            media.exchange(self);
        }
        self.lyrics.pending = None;
        self.lyrics.active = None;
        refresh_layers(&mut self.scene, &self.lyrics.regions);
        let version = self.changed;
        self.commit(edit);
        self.describe_edit(version, crate::edit::HistoryAction::PhraseEdit);
        self.lyrics.edits.insert(self.changed, (i, before, next));
        while self.lyrics.edits.len() > crate::edit::HISTORY_LIMIT {
            self.lyrics.edits.pop_first();
        }
        Ok(i)
    }
}
