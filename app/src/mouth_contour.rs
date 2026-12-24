//! A round point owns one syllable. The square just before it controls the
//! intermediate pose, independently of timing and either neighbour's peak.
use super::{history, overlap::Ramps, *};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Join {
    #[default]
    Legacy,
    Auto,
    Fixed(u8),
}

impl Join {
    pub(super) fn legacy(&self) -> bool {
        *self == Self::Legacy
    }
}

type PoseWeights<'a> = BTreeMap<&'a str, f32>;

impl Region {
    pub(crate) fn touches(&self, i: usize) -> bool {
        i > 0 && i < self.notes.len() && self.notes[i - 1].hi == self.notes[i].lo
    }

    pub(crate) fn editable_join(&self, i: usize) -> bool {
        self.join_blocker(i, false).is_none()
    }

    // The curve, inspector and actual edit must agree about what is blocking
    // the change. Two closed sounds aren't locked and can't be unlocked.
    pub(crate) fn join_blocker(&self, i: usize, english: bool) -> Option<&'static str> {
        let tr = |ja: &'static str, en: &'static str| if english { en } else { ja };
        if !self.touches(i) {
            return Some(tr("隣り合う音の境目を選んでください", "Select a transition between adjacent sounds."));
        }
        let (l, r) = (&self.notes[i - 1], &self.notes[i]);
        if l.lock || r.lock {
            Some(tr("前後の音の固定を解除してください", "Unlock the adjacent sounds."))
        } else if !l.is_open() && !r.is_open() {
            Some(tr("前後とも口を閉じる音です", "Both sounds have a closed mouth."))
        } else if r.hi.saturating_sub(r.lo) <= 1 {
            Some(tr("後の音を 2 F 以上に延ばしてください", "Make the next sound at least 2 frames long."))
        } else {
            None
        }
    }

    pub(crate) fn contoured(&self, i: usize) -> bool {
        !self.notes[i].join.legacy() || self.touches(i + 1) && !self.notes[i + 1].join.legacy()
    }

    pub(crate) fn peak_frame(&self, i: usize) -> u32 {
        let n = &self.notes[i];
        if !n.join.legacy() {
            n.lo + (n.hi - n.lo) / 2
        } else if self.score_timing {
            n.lo
        } else {
            n.lo + ((n.hi - n.lo) / 2).min(2)
        }
    }

    fn shapes(&self, i: usize) -> PoseWeights<'_> {
        let n = &self.notes[i];
        let mix = n.blend(&self.blends);
        if mix.is_empty() {
            return n
                .morph(&self.mapping)
                .filter(|s| !s.is_empty())
                .map(|s| BTreeMap::from([(s.as_str(), 1.)]))
                .unwrap_or_default();
        }
        mix.iter()
            .map(|part| (part.name.as_str(), part.percent as f32 / 100.))
            .collect()
    }

    pub(crate) fn junction_percent(&self, i: usize) -> u8 {
        if !self.touches(i) {
            return 0;
        }
        let (l, r) = (&self.notes[i - 1], &self.notes[i]);
        match r.join {
            Join::Fixed(pct) => pct.min(100),
            Join::Auto if l.is_open() && r.is_open() => {
                let same = self.shapes(i - 1) == self.shapes(i);
                (l.level.min(r.level).clamp(0., 1.) * if same { 100. } else { 50. }).round() as u8
            }
            // Existing manual extensions can already have non-zero values
            // at the divider. Show the same value as the playback engine.
            Join::Legacy => {
                (Layer::compile(self).opening(r.lo as f32, self.gain) * 100.).round() as u8
            }
            Join::Auto => 0,
        }
    }

    fn peak_pose(&self, i: usize) -> PoseWeights<'_> {
        let mut shapes = self.shapes(i);
        let amount = (self.notes[i].level * self.gain).clamp(0., 1.);
        for value in shapes.values_mut() {
            *value *= amount;
        }
        shapes
    }

    fn transition_pose(&self, i: usize) -> PoseWeights<'_> {
        // A one-frame syllable has no separate point for an incoming blend.
        if self.notes[i].hi == self.notes[i].lo + 1 {
            return self.peak_pose(i);
        }
        let mut a = self.shapes(i - 1);
        let b = self.shapes(i);
        let amount = (self.junction_percent(i) as f32 * self.gain / 100.).clamp(0., 1.);
        let part = if !a.is_empty() && !b.is_empty() {
            amount * 0.5
        } else {
            amount
        };
        for value in a.values_mut() {
            *value *= part;
        }
        for (name, value) in b {
            *a.entry(name).or_default() += value * part;
        }
        a
    }

    // Replace just the adjacent halves. The two original endpoints, pause
    // gaps, VSQ attacks and non-participating channels remain unchanged.
    pub(super) fn join_curves(&self, lanes: &mut Lanes, ramps: &mut Ramps) {
        if self.notes.iter().all(|n| n.join.legacy()) {
            return;
        }
        let mut half = |lo: u32,
                        hi: u32,
                        a: &PoseWeights<'_>,
                        b: &PoseWeights<'_>,
                        kind,
                        extension: Option<(&Note, usize)>| {
            if lo >= hi {
                return;
            }
            // An overlap handle changes when a morph crossfades. It must not
            // introduce a dip in total opening on each side of the square.
            // Share the knots of all parts and conserve the intended opening
            // at each knot. The same easing then applies to every part.
            let mut knots = vec![lo, hi];
            let mut parts = Vec::with_capacity(a.len() + b.len());
            for &key in a.keys().chain(b.keys().filter(|key| !a.contains_key(*key))) {
                let Some(row) = lanes.get_mut(key) else {
                    continue;
                };
                let stale: Vec<_> = row.range(lo + 1..hi).map(|(&f, _)| f).collect();
                for f in stale {
                    row.remove(&f);
                }
                let from = a.get(key).copied().unwrap_or(0.);
                let to = b.get(key).copied().unwrap_or(0.);
                row.insert(lo, from);
                row.insert(hi, to);
                let (mut start, mut end) = (lo, hi);
                if let Some((other, side)) = extension
                    && let Some(extra) = other.overlap.get(key).map(|e| e[side]).filter(|&v| v > 0)
                {
                    if side == 0 && !a.contains_key(key) {
                        start = hi.saturating_sub(extra).max(lo);
                        knots.push(start);
                    } else if side == 1 && !b.contains_key(key) {
                        end = lo.saturating_add(extra).min(hi);
                        knots.push(end);
                    }
                }
                if let Some(previous) = ramps.get_mut(key) {
                    previous.retain(|&(s, e, _)| e <= lo || s >= hi);
                }
                parts.push((key, from, to, start, end));
            }
            knots.sort_unstable();
            knots.dedup();
            if knots.len() > 2 {
                let total_a: f32 = a.values().sum();
                let total_b: f32 = b.values().sum();
                let mut samples = Vec::with_capacity(parts.len());
                for &at in &knots[1..knots.len() - 1] {
                    let t = ease_weight(kind, (at - lo) as f32 / (hi - lo) as f32);
                    let total = total_a + (total_b - total_a) * t;
                    samples.clear();
                    for &(_, from, to, start, end) in &parts {
                        let weight = if at <= start {
                            from
                        } else if at >= end {
                            to
                        } else {
                            from + (to - from)
                                * ease_weight(kind, (at - start) as f32 / (end - start) as f32)
                        };
                        samples.push(weight);
                    }
                    let sum: f32 = samples.iter().sum();
                    for (&(key, _, _, _, _), &value) in parts.iter().zip(&samples) {
                        let level = if sum <= f32::EPSILON {
                            0.
                        } else {
                            value * total / sum
                        };
                        lanes.get_mut(key).unwrap().insert(at, level.clamp(0., 1.));
                    }
                }
            }
            if kind != 0 {
                for &(key, _, _, _, _) in &parts {
                    let row = &lanes[key];
                    for pair in knots.windows(2) {
                        let (s, e) = (pair[0], pair[1]);
                        if row[&s] != row[&e] {
                            ramps.entry(key.to_owned()).or_default().push((s, e, kind));
                        }
                    }
                }
            }
        };
        for (i, n) in self.notes.iter().enumerate() {
            if !self.contoured(i) {
                continue;
            }
            let peak = self.peak_frame(i);
            let pose = self.peak_pose(i);
            if !n.join.legacy() {
                let start = if self.touches(i) {
                    self.transition_pose(i)
                } else {
                    PoseWeights::new()
                };
                half(
                    n.lo,
                    peak,
                    &start,
                    &pose,
                    n.ease[0],
                    i.checked_sub(1).map(|j| (&self.notes[j], 1)),
                );
            }
            let next = if self.touches(i + 1) && !self.notes[i + 1].join.legacy() {
                self.transition_pose(i + 1)
            } else if !n.join.legacy() && !self.touches(i + 1) {
                PoseWeights::new()
            } else {
                continue;
            };
            let hold = if n.close.is_some() {
                Note::release(peak, n.hi, n.close)
            } else {
                peak
            };
            half(peak, hold, &pose, &pose, 0, None);
            half(
                hold,
                n.hi,
                &pose,
                &next,
                n.ease[1],
                self.notes.get(i + 1).map(|n| (n, 0)),
            );
        }
    }
}

impl Document {
    pub(super) fn auto_joins(&self, prior: Option<&Region>, notes: &mut [Note]) {
        if self.lyrics.wide && prior.is_none() {
            for n in notes {
                n.join = Join::Auto;
            }
        }
    }

    pub(crate) fn focused_join(&self, r: &Region) -> Option<usize> {
        let (i, at) = self.lyrics.selected_join?;
        (self.lyrics.draft_sound == i && r.touches(i) && r.notes[i].lo == at).then_some(i)
    }

    pub(super) fn preview_join(&self, i: usize, n: &Note) -> Join {
        if let Some(s) = self.lyrics.slider
            && s.note == i
            && s.actor == self.actor
            && s.version == self.version
            && let Handle::Join(origin) = s.handle
            && s.percent != origin
        {
            return Join::Fixed(s.percent);
        }
        n.join
    }

    pub(crate) fn set_mouth_join(&mut self, i: usize, value: Join) -> Result<()> {
        let r = self
            .lyrics
            .timings
            .get_mut(&self.actor)
            .filter(|r| (r.start, r.end) == (self.start, self.last))
            .context("セリフを選択してください")?;
        if let Some(reason) = r.join_blocker(i, self.english_ui) {
            anyhow::bail!("{reason}");
        }
        let n = &mut r.notes[i];
        if value != n.join {
            self.lyrics
                .history
                .record(i, history::Change::Notes(i, vec![n.clone()]));
            n.join = value;
            self.lyrics.pending = None;
        }
        self.lyrics.draft_sound = i;
        self.lyrics.selected_join = Some((i, n.lo));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn phrase(s: &str) -> Result<Region> {
        Ok(Region {
            layer: Some(true),
            score_timing: false,
            start: 54,
            end: 78,
            actor: 0,
            text: s.into(),
            notes: revision(s, 54, 78, None)?,
            gain: 1.,
            mapping: VOWELS.map(String::from),
            blends: Default::default(),
        })
    }

    #[test]
    fn transition_hint_matches_what_can_be_edited() -> Result<()> {
        let mut r = phrase("あい")?;
        assert!(r.editable_join(1));
        assert!(r.join_blocker(0, false).is_some());
        r.notes[0].lock = true;
        assert!(!r.editable_join(1));
        assert!(r.join_blocker(1, false).unwrap().contains("固定"));
        r.notes[0].lock = false;
        r.notes[1].hi = r.notes[1].lo + 1;
        assert!(r.join_blocker(1, false).unwrap().contains("2 F"));
        let closed = phrase("んっ")?;
        assert!(closed.join_blocker(1, false).unwrap().contains("口を閉じる"));
        assert!(!closed.editable_join(1));
        Ok(())
    }

    #[test]
    fn adjacent_shapes_keep_their_own_peaks_and_share_one_boundary() -> Result<()> {
        let mut r = phrase("ちは")?;
        let old = serde_json::to_string(&r)?;
        assert!(!old.contains("join"));
        assert_eq!(
            Layer::compile(&serde_json::from_str(&old)?).weight("い", 66.),
            Some(0.)
        );
        for n in &mut r.notes {
            n.level = 0.8;
            n.join = Join::Auto;
            n.ease = [3, 3];
        }
        let auto = Layer::compile(&r);
        assert_eq!(r.junction_percent(1), 40);
        for (name, t, level) in [
            ("い", 60., 0.8),
            ("い", 66., 0.2),
            ("あ", 66., 0.2),
            ("あ", 72., 0.8),
        ] {
            assert!((auto.weight(name, t).unwrap() - level).abs() < 1e-5);
        }
        r.notes[1].join = Join::Fixed(0);
        let reopened: Region = serde_json::from_str(&serde_json::to_string(&r)?)?;
        let closed = Layer::compile(&reopened);
        assert_eq!(closed.weight("い", 66.), Some(0.));
        assert_eq!(closed.weight("あ", 66.), Some(0.));
        assert_eq!(closed.weight("あ", 72.), Some(0.8));
        let mut held = phrase("ああ")?;
        for n in &mut held.notes {
            n.join = Join::Auto;
        }
        assert_eq!(held.junction_percent(1), 80);
        assert_eq!(Layer::compile(&held).weight("あ", 66.), Some(0.8));
        held.notes[1].lo += 1;
        let gap = Layer::compile(&held);
        assert_eq!(gap.weight("あ", 66.5), Some(0.));
        Ok(())
    }
    #[test]
    fn a_custom_overlap_adjusts_duration_without_replacing_the_join() -> Result<()> {
        let mut r = phrase("ちは")?;
        r.notes[0].overlap.insert("い".into(), [0, 2]);
        r.notes[1].overlap.insert("あ".into(), [2, 0]);
        for n in &mut r.notes {
            n.level = 0.8;
            n.ease = [3, 3];
        }
        let legacy = r.junction_percent(1);
        assert_eq!(legacy, 80);
        for n in &mut r.notes {
            n.join = Join::Auto;
        }
        let layer = Layer::compile(&r);
        assert_eq!(layer.weight("あ", 64.), Some(0.));
        assert_eq!(layer.weight("い", 68.), Some(0.));
        assert_eq!(layer.weight("あ", 66.), Some(0.2));
        assert_eq!(layer.weight("い", 66.), Some(0.2));
        for t in 60..66 {
            assert!(layer.opening(t as f32, 1.) >= layer.opening((t + 1) as f32, 1.) - 1e-5);
            assert!(
                layer.opening((132 - t) as f32, 1.) >= layer.opening((131 - t) as f32, 1.) - 1e-5
            );
        }
        r.notes[1].join = Join::Fixed(20);
        let layer = Layer::compile(&r);
        assert_eq!(layer.weight("あ", 66.), Some(0.1));
        assert_eq!(layer.weight("い", 66.), Some(0.1));
        assert_eq!(layer.opening(66., r.gain), 0.2);
        Ok(())
    }
}
