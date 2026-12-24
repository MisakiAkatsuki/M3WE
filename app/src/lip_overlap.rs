//! Per-morph attack and release extensions. Keep the kana, duration, peaks and
//! assigned morph weights in the original notes, including during a drag.
use super::{Document, Lanes, Note, Region};
use anyhow::{Context as _, Result, ensure};
use std::collections::BTreeMap;

#[derive(Clone,serde::Serialize)]
pub(crate) struct Shape {
    pub note: usize,
    pub weight: f32,
    pub limits: [u32; 2],
    pub extra: [u32; 2],
    pub times: [u32; 4],
}

pub(crate) type Rows = Vec<(String, Vec<Shape>)>;
pub(super) type Ramps = BTreeMap<String, Vec<(u32, u32, u8)>>;

impl Region {
    pub(crate) fn mouth_rows(&self) -> Rows {
        let mut tracks = BTreeMap::<&str, Vec<Shape>>::new();
        for (i, n) in self.notes.iter().enumerate() {
            let left = i
                .checked_sub(1)
                .and_then(|j| self.notes.get(j))
                .filter(|p| p.is_open() && p.hi == n.lo)
                .map_or(n.lo, |p| p.lo);
            let right = self
                .notes
                .get(i + 1)
                .filter(|p| p.is_open() && p.lo == n.hi)
                .map_or(n.hi, |p| p.hi);
            let mix = n.blend(&self.blends);
            let main = n
                .morph(&self.mapping)
                .filter(|s| mix.is_empty() && !s.is_empty());
            for (name, weight) in main
                .into_iter()
                .map(|s| (s, 1.))
                .chain(mix.iter().map(|p| (&p.name, p.percent as f32 * 0.01)))
            {
                let lane = tracks.entry(name).or_default();
                let attack = if self.score_timing {
                    n.lo.saturating_sub(2).max(
                        lane.last()
                            .map_or(self.start, |prev| self.notes[prev.note].hi),
                    )
                } else {
                    n.lo
                };
                let mut limits = [attack.saturating_sub(left), right.saturating_sub(n.hi)];
                // A controlled join holds the adjacent peaks fixed. The two
                // duration handles set how far the blend reaches on each side.
                if !n.join.legacy() && self.touches(i) {
                    limits[0] = limits[0].min(attack.saturating_sub(self.peak_frame(i-1)));
                }
                if self.touches(i+1) && !self.notes[i+1].join.legacy() {
                    limits[1] = limits[1].min(self.peak_frame(i+1).saturating_sub(n.hi));
                }
                let requested = n.overlap.get(name).copied().unwrap_or_default();
                let extra = [requested[0].min(limits[0]), requested[1].min(limits[1])];
                let peak = if self.contoured(i) {
                    self.peak_frame(i)
                } else if self.score_timing || n.hi == n.lo + 1 && extra[0] > 0 {
                    n.lo
                } else {
                    n.lo + ((n.hi - n.lo) / 2).min(2)
                };
                let tail = if self.contoured(i) && n.close.is_none() { peak } else { Note::release(peak, n.hi, n.close) };
                lane.push(Shape {
                    note: i,
                    weight,
                    limits,
                    extra,
                    times: [attack - extra[0], peak, tail, n.hi + extra[1]],
                });
            }
        }
        let mut rows: Rows = tracks
            .into_iter()
            .map(|(name, lane)| (name.to_owned(), lane))
            .collect();
        rows.sort_by_key(|(_, lane)| lane[0].note);
        rows
    }

    // Return the exact old channel for every untouched morph, including VSQ
    // sustained vowels. Only the edited morph needs a new envelope.
    pub(super) fn mouth_curves(&self) -> (Lanes, Ramps) {
        let (mut lanes, mut ramps) = self.overlapped_curves();
        self.join_curves(&mut lanes, &mut ramps);
        (lanes, ramps)
    }

    fn overlapped_curves(&self) -> (Lanes, Ramps) {
        let mut lanes = self.plain_curves();
        let mut ramps = Ramps::new();
        if self.notes.iter().all(|n| n.overlap.is_empty()) {
            return (lanes, ramps);
        }
        for (name, segments) in self.mouth_rows() {
            if !segments.iter().any(|s| s.extra != [0, 0]) {
                continue;
            }
            let row = lanes.entry(name.clone()).or_default();
            row.clear();
            row.insert(self.start, 0.);
            row.insert(self.end, 0.);
            let curves = ramps.entry(name).or_default();
            curves.clear();
            let mut previous = None::<(u32, u32, usize)>;
            for segment in segments {
                let n = &self.notes[segment.note];
                let [from, peak, release, end] = segment.times;
                let level = (self.gain * n.level).clamp(0., 1.) * segment.weight;
                // Two copies of the same morph share one VMD channel. Bridge
                // their peaks when they overlap, instead of inserting a zero
                // in the middle of a held vowel or adding both weights.
                let joined = previous.is_some_and(|(_, last, j)| {
                    let p = &self.notes[j];
                    from < last
                        || self.score_timing
                            && p.hi == n.lo
                            && p.close.is_none()
                            && n.close.is_none()
                            && p.level == n.level
                });
                if let Some((tail, last, _)) = previous.filter(|_| joined) {
                    row.remove(&last);
                    if tail == last {
                        row.insert(tail, level);
                    }
                    curves.pop();
                    curves.push((tail, peak, n.ease[0]));
                } else {
                    row.insert(from, 0.);
                    curves.push((from, peak, n.ease[0]));
                }
                row.insert(peak, level);
                row.insert(release, level);
                row.insert(end, 0.);
                curves.push((release, end, n.ease[1]));
                previous = Some((release, end, segment.note));
            }
        }
        (lanes, ramps)
    }
}

pub(super) struct Drag {
    actor: usize,
    version: u64,
    index: usize,
    name: String,
    side: usize,
    start: f32,
    frames_per_pixel: f32,
    initial: u32,
    limit: u32,
    value: u32,
}

impl Drag {
    fn apply(&self, values: &mut BTreeMap<String, [u32; 2]>) {
        let amount = values.entry(self.name.clone()).or_default();
        amount[self.side] = self.value;
        if *amount == [0; 2] {
            values.remove(&self.name);
        }
    }
}

impl Document {
    pub(super) fn preview_overlap(&self, i: usize, n: &Note) -> BTreeMap<String, [u32; 2]> {
        let mut values = n.overlap.clone();
        if let Some(drag) = self.lyrics.overlap_drag.as_ref()
            && drag.actor == self.actor
            && drag.version == self.version
            && drag.index == i
        {
            drag.apply(&mut values);
        }
        values
    }

    pub(crate) fn displayed_mouth_rows(&self, r: &Region) -> (Rows, super::Layer) {
        if !self.dragging_lyric_slider() {
            return (r.mouth_rows(), super::Layer::compile(r));
        }
        let next = self.contour_preview(r);
        (next.mouth_rows(), super::Layer::compile(&next))
    }

    pub(crate) fn contour_preview(&self, r: &Region) -> Region {
        let mut next = r.clone();
        for (i, n) in next.notes.iter_mut().enumerate() {
            (n.lo, n.hi) = self.timing_span(r, i);
            n.overlap = self.preview_overlap(i, n);
            n.close = self.preview_close(i, n);
            n.join = self.preview_join(i, n);
            if let Some(slider) = self.lyrics.slider.filter(|s| s.handle == super::Handle::Opening && s.note == i) {
                n.level = slider.percent as f32 * 0.01;
            }
        }
        next
    }

    pub(crate) fn blend_phrase_edges(&mut self, clear: bool) -> Result<()> {
        let mut next = self
            .last_timing()
            .context("セリフを選択してください")?
            .clone();
        let mut available = false;
        for (name, row) in next.mouth_rows() {
            for s in row {
                let n = &mut next.notes[s.note];
                if n.lock {
                    continue;
                }
                if clear {
                    n.overlap.remove(&name);
                } else if s.limits != [0, 0] {
                    available = true;
                    // Fill only untouched transitions; preserve a custom fade.
                    n.overlap
                        .entry(name.clone())
                        .or_insert(s.limits.map(|f| f.min(2)));
                }
            }
        }
        ensure!(available || clear, "重ねられる隣り合った音がありません");
        self.accept_phrase_timing(next);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lip::{Layer, VOWELS, revision};
    fn example(text: &str) -> Result<Region> {
        Ok(Region {
            actor: 0,
            layer: Some(true),
            score_timing: false,
            blends: Default::default(),
            start: 12,
            end: 72,
            text: text.into(),
            gain: 1.,
            notes: revision(text, 12, 72, None)?,
            mapping: VOWELS.map(str::to_owned),
        })
    }
    #[test]
    fn overlap_preserves_reading_reloads_and_exports_both_morphs() -> Result<()> {
        let mut scene = crate::test_scene::scene();
        let _model = crate::test_scene::ModelFile::attach(&mut scene)?;
        let mut d = Document::new(scene, None);
        let mut r = example("あいう")?;
        let before = serde_json::to_string(&r)?;
        assert!(!before.contains("overlap"));
        let base = serde_json::from_str::<Region>(&before)?;
        assert_eq!(base.curves(), r.plain_curves());
        let f = r.notes[0].hi;
        d.set_phrase_layer(None, Some(base.clone()))?;
        r.notes[0].overlap.insert("あ".into(), [0, 3]);
        r.notes[1].overlap.insert("い".into(), [2, 0]);
        r.notes[0].ease[1] = 1;
        d.set_phrase_layer(Some(0), Some(r.clone()))?;
        let weights = |d: &Document| {
            ["あ", "い"].map(|name| {
                d.scene.actors[0]
                    .motion
                    .phrase_value(name, f as f32)
                    .unwrap()
            })
        };
        let mixed = weights(&d);
        assert!(mixed.iter().all(|v| *v > 0. && *v < 1.));
        d.history(false);
        assert_eq!(weights(&d), [0., 0.]);
        d.history(true);
        assert_eq!(weights(&d), mixed);
        let path = std::env::temp_dir().join(format!(
            "m3we-overlap-{}-{}.m3we",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos()
        ));
        d.save_snapshot()?.write(&path, false)?;
        let reopened = Document::open(&path);
        let _ = std::fs::remove_file(path);
        let d = reopened?;
        assert_eq!(d.lyrics.regions[0], r);
        assert_eq!(weights(&d), mixed);
        let actor = &d.scene.actors[0];
        let out = crate::project::model_motion_snapshot(actor, d.scene.end)?;
        for frame in r.start..=r.end {
            for name in ["あ", "い", "う"] {
                let v = actor.motion.phrase_value(name, frame as f32).unwrap();
                assert!((crate::scene::face(&out.faces[name], frame as f32) - v).abs() < 1e-5);
            }
        }
        assert_eq!(actor.motion.faces["笑い"], out.faces["笑い"]);
        Ok(())
    }
    #[test]
    fn overlap_respects_closed_shapes_and_independent_parts() -> Result<()> {
        let mut r = example("あい、あ")?;
        let f = r.notes[0].hi;
        let gap = r.notes[2].lo;
        r.blends[0] = vec![
            crate::lip::mouth::Part {
                name: "あ".into(),
                percent: 80,
            },
            crate::lip::mouth::Part {
                name: "お".into(),
                percent: 20,
            },
        ];
        r.notes[0].overlap.insert("あ".into(), [0, 3]);
        r.notes[1].overlap.insert("い".into(), [3, 100]);
        let v = Layer::compile(&r);
        assert!(v.weight("あ", f as f32).unwrap() > 0.);
        assert_eq!(v.weight("お", f as f32), Some(0.));
        assert_eq!(v.weight("い", gap as f32), Some(0.));
        let mut same = example("あか")?;
        same.notes[0].overlap.insert("あ".into(), [0, 2]);
        let split = same.notes[0].hi;
        assert!((Layer::compile(&same).weight("あ", split as f32).unwrap() - 0.8).abs() < 1e-5);
        Ok(())
    }
}
