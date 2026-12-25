//! The lyric tool shares the scene/audio clock. The uncommitted timing belongs
//! only to this document and actor and never enters the motion or undo stack.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Playback {
    Listen,
    Tap,
}

#[derive(Clone)]
pub(super) struct BoundaryDrag {
    actor: usize,
    edge: usize,
    original: u32,
    delta: i32,
    bounds: (i32, i32),
    grab: f32,
    frames_per_px: f32,
    first: usize,
    // Ordered from the grabbed edge out. Locked notes are carried intact.
    left: Vec<usize>,
    right: Vec<usize>,
    nearest: bool,
    tail: bool,
    spans: Vec<(u32, u32)>,
    end: u32,
}

impl BoundaryDrag {
    fn delta_at(&self, x: f32) -> i32 {
        let frames = ((x - self.grab) * self.frames_per_px).round() as i32;
        frames.clamp(self.bounds.0, self.bounds.1)
    }

    fn distribute(lengths: &mut [u32], side: &[usize], delta: i32, nearest: bool) {
        if side.is_empty() || delta == 0 { return; }
        let mut remaining = delta.unsigned_abs();
        if nearest {
            for &i in side {
                let n = if delta > 0 { remaining } else { remaining.min(lengths[i] - 1) };
                lengths[i] = lengths[i].saturating_add_signed(delta.signum() * n as i32);
                remaining -= n;
                if remaining == 0 { break; }
            }
            return;
        }
        // Distribute equal changes, not equal final lengths. Find the largest
        // common reduction first, then give the residual frames to nearer notes.
        let count = side.len() as u32;
        if delta > 0 {
            for (rank, &i) in side.iter().enumerate() {
                lengths[i] += remaining / count + u32::from((rank as u32) < remaining % count);
            }
            return;
        }
        let (mut lo, mut hi) = (0, remaining + 1);
        while lo + 1 < hi {
            let mid = (lo + hi) / 2;
            let used: u32 = side.iter().map(|&i| mid.min(lengths[i] - 1)).sum();
            if used <= remaining { lo = mid; } else { hi = mid; }
        }
        for &i in side {
            let n = lo.min(lengths[i] - 1);
            lengths[i] -= n;
            remaining -= n;
        }
        for &i in side {
            if remaining == 0 { break; }
            if lengths[i] > 1 { lengths[i] -= 1; remaining -= 1; }
        }
    }

    fn update(&mut self, r: &Region, delta: i32) {
        if self.delta == delta { return; }
        self.delta = delta;
        let mut lengths: Vec<_> = r.notes.iter().map(|n| n.hi - n.lo).collect();
        Self::distribute(&mut lengths, &self.left, delta, self.nearest);
        if !self.tail { Self::distribute(&mut lengths, &self.right, -delta, self.nearest); }
        // Preserve gaps from imported scores, including before the first and
        // after the last note. Only the explicit pause ripple moves the end.
        let mut shift = 0;
        for ((n, length), span) in r.notes.iter().zip(lengths).zip(&mut self.spans) {
            let lo = n.lo.saturating_add_signed(shift);
            *span = (lo, lo + length);
            shift += length as i32 - (n.hi - n.lo) as i32;
        }
        self.end = r.end.saturating_add_signed(shift);
        debug_assert!(self.tail || shift == 0);
    }

    pub(super) fn cost(&self) -> usize { self.spans.len() * 2 + 1 }

    pub(super) fn swap(&mut self, r: &mut Region) {
        std::mem::swap(&mut self.end, &mut r.end);
        for (n, (lo, hi)) in r.notes.iter_mut().zip(&mut self.spans) {
            std::mem::swap(lo, &mut n.lo);
            std::mem::swap(hi, &mut n.hi);
        }
    }
}

impl Note {
    pub(crate) fn is_pause(&self) -> bool {
        !self.is_open() && (self.text == "、" || self.text.trim().is_empty())
    }

    pub(super) fn edit_sound(&mut self, action: Action) -> Result<()> {
        use Action::*;
        ensure!(!self.lock || action == Lock, "この音は固定されています");
        match action {
            Lock => self.lock = !self.lock,
            Ease(pair) => {
                ensure!(pair.iter().all(|&k| k < 4), "補間を選んでください");
                self.ease = pair;
            }
            Release(pct) => {
                ensure!(self.is_open(), "閉じ始めを調整できる音を選んでください");
                self.close = pct.map(|v| v.min(100));
            }
            Level(delta) => {
                ensure!(self.is_open(), "口を閉じる音は、開きを変更できません");
                ensure!(delta.is_finite(), "開きの値を確認してください");
                self.level = (self.level + delta).clamp(0., 1.);
            }
            LevelPreset(level) => {
                ensure!(self.is_open(), "口を閉じる音は、開きを変更できません");
                self.level = level.map_or(self.vowel.map_or(1., |v| OPEN[v]), |p| p.min(100) as f32 / 100.);
            }
            Vowel(step) => {
                self.shape = None;
                self.parts.clear();
                let previous = self.vowel;
                let index = (previous.unwrap_or(5) + step.rem_euclid(6) as usize) % 6;
                self.vowel = (index < 5).then_some(index);
                if !self.is_open() {
                    self.level = 0.;
                } else if previous.is_none() {
                    self.level = OPEN[index];
                }
            }
            _ => anyhow::bail!("音の編集操作を確認してください"),
        }
        Ok(())
    }
}

impl Region {
    pub(super) fn move_edges(&mut self, first:usize, last:usize, delta:i32, nearest:bool, ripple:bool)->Result<()> {
        ensure!(first>0&&first<=last&&last<self.notes.len(),"音の仕切りを選択してください");
        let tail = first == last && self.moves_tail(first - 1, ripple);
        let left: Vec<_> = if tail { vec![first - 1] } else {
            (0..first).rev().filter(|&i| !self.notes[i].lock).collect()
        };
        let right: Vec<_> = (last..self.notes.len()).filter(|&i| !self.notes[i].lock).collect();
        ensure!(!left.is_empty() && (tail || !right.is_empty()),"隣の音の固定を解除してください");
        let spare = |indices: &[usize]| indices.iter().map(|&i| {
            (self.notes[i].hi - self.notes[i].lo - 1) as i32
        }).sum::<i32>();
        let bounds = (-spare(&left), if tail { 1_000_000 - self.end as i32 } else { spare(&right) });
        let mut move_by=BoundaryDrag {
            actor:self.actor,edge:first,original:self.notes[first].lo,grab:0.,frames_per_px:1.,first,
            delta:0,bounds,left,right,nearest,tail,
            spans:self.notes.iter().map(|n|(n.lo,n.hi)).collect(),end:self.end,
        };
        move_by.update(self,delta.clamp(bounds.0,bounds.1));
        move_by.swap(self);
        Ok(())
    }

    pub(crate) fn moves_tail(&self, index: usize, ripple_pauses: bool) -> bool {
        ripple_pauses && self.notes.get(index).is_some_and(|n| !n.lock && n.is_pause())
    }

    fn pause_delta(&self, index: usize, frames: u32, en: bool) -> Result<i32> {
        let note = &self.notes[index];
        let current = note.hi - note.lo;
        let max = current + 1_000_000u32.saturating_sub(self.end);
        ensure!((1..=max).contains(&frames), "{}", if en {
            format!("Enter a whole number of frames between 1 and {max} for the pause.")
        } else { format!("間の長さは 1～{max} F の整数で指定してください。") });
        Ok(frames as i32 - current as i32)
    }

    pub(crate) fn pause_length_to(&self, index: usize, end: u32, en: bool) -> Result<u32> {
        let n = &self.notes[index];
        let min = n.lo + 1;
        let max = n.hi + 1_000_000u32.saturating_sub(self.end);
        ensure!((min..=max).contains(&end), "{}", if en {
            format!("Enter an end frame between {min} and {max} for the pause.")
        } else { format!("間の終了フレームは {min}～{max} の整数で指定してください。") });
        Ok(end - n.lo)
    }

    // Move both endpoints, including those of locked notes. Rebuilding
    // from durations would lose gaps imported from a score.
    pub(super) fn shift_tail(&mut self, first: usize, delta: i32) {
        for n in &mut self.notes[first..] {
            n.lo = n.lo.saturating_add_signed(delta);
            n.hi = n.hi.saturating_add_signed(delta);
        }
        self.end = self.end.saturating_add_signed(delta);
    }

    pub(super) fn stretch_pause(&mut self, index: usize, delta: i32) {
        self.notes[index].hi = self.notes[index].hi.saturating_add_signed(delta);
        self.shift_tail(index + 1, delta);
    }

    pub(crate) fn next_editable_sound(&self, current: usize, opening: bool, backwards: bool, ripple_pauses: bool) -> Option<usize> {
        let available = |&i: &usize| {
            let n = &self.notes[i];
            if opening { !n.lock && n.is_open() }
            else { self.moves_tail(i, ripple_pauses) || self.sound_length(i).is_some() }
        };
        if backwards {
            (0..current.min(self.notes.len())).rev().find(available)
        } else {
            (current.saturating_add(1)..self.notes.len()).find(available)
        }
    }

    // Resolve the actual occurrence in the reading. Several spaces can make
    // one pause, and half-width or contracted kana need not occupy one char.
    pub(super) fn without_pause(&self, index: usize) -> Result<String> {
        let pause = self.notes.get(index).context("間を選択してください")?;
        ensure!(pause.is_pause() && !pause.lock, "固定していない間を選択してください");
        let mismatch = "読みの区切りを確認してください。入力欄で間を削除できます";
        let mut text = self.text.clone();
        let (start, end) = if pause.text == "、" {
            let occurrence = self.notes[..index].iter().filter(|n| n.text == "、").count();
            let (pos, mark) = text.match_indices(['、', '､']).nth(occurrence).context(mismatch)?;
            // A space after a comma is ignored during tokenization. Leaving
            // it behind would immediately create another pause.
            (pos, text.len() - text[pos + mark.len()..].trim_start().len())
        } else {
            let mut offset = 0;
            let mut count = 0;
            loop {
                let rest = &text[offset..];
                let pos = rest.find(char::is_whitespace).context(mismatch)?;
                let word = express::tokenize(&rest[..pos])?;
                count += word.len();
                let end = text.len() - rest[pos..].trim_start().len();
                if word.last().is_some_and(|(_, vowel)| vowel.is_some()) {
                    if count == index {
                        break (offset + pos, end);
                    }
                    count += 1;
                }
                offset = end;
            }
        };
        text.replace_range(start..end, "");
        let text = text.trim().to_owned();
        // Joining adjacent kana may turn them into a single contracted sound.
        // Never drop another sound or reassign its corrections in that case.
        let tokens = express::tokenize(&text)?;
        ensure!(
            tokens.iter().map(|(kana, _)| express::sound_key(kana)).eq(
                self.notes[..index].iter().chain(&self.notes[index + 1..])
                    .map(|n| express::sound_key(&n.text))
            ),
            mismatch
        );
        Ok(text)
    }

    pub(crate) fn sound_length(&self, index: usize) -> Option<SoundLength> {
        let note = self.notes.get(index).filter(|n| !n.lock)?;
        let length = |n: &Note| (!n.lock).then_some(n.hi - n.lo);
        let previous = index.checked_sub(1).and_then(|i| length(&self.notes[i]));
        let next = self.notes.get(index + 1).and_then(length);
        (previous.is_some() || next.is_some()).then_some(SoundLength {
            current: note.hi - note.lo, previous, next,
        })
    }

    pub(super) fn set_sound_duration(&mut self, index: usize, frames: u32) -> Result<()> {
        ensure!(
            (1..=1_000_000).contains(&frames),
            "音の長さは 1 ～ 1,000,000 F で指定してください"
        );
        let note = self.notes.get(index).context("対象の音がありません")?;
        ensure!(!note.lock, "この音の固定を解除してください");
        let length = note.hi - note.lo;
        if length == frames {
            return Ok(());
        }
        let plan = self.sound_length(index)
            .context("区間を変更するか、隣の音の固定を解除してください")?;
        let (start_shift, end_shift) = plan.shifts(frames).with_context(||
            format!("隣の音には最低 1 F 必要です。この音は {} F まで伸ばせます。", plan.max()))?;
        // Check everything before writing. Shift both sides by the same
        // amount to preserve silent gaps between imported score notes.
        if start_shift != 0 {
            self.notes[index - 1].hi = self.notes[index - 1].hi.saturating_add_signed(start_shift);
            self.notes[index].lo = self.notes[index].lo.saturating_add_signed(start_shift);
        }
        if end_shift != 0 {
            self.notes[index + 1].lo = self.notes[index + 1].lo.saturating_add_signed(end_shift);
            self.notes[index].hi = self.notes[index].hi.saturating_add_signed(end_shift);
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub(crate) struct SoundLength {
    pub(crate) current: u32,
    pub(crate) previous: Option<u32>,
    pub(crate) next: Option<u32>,
}
impl SoundLength {
    pub(crate) fn max(self) -> u32 {
        let spare = |frames: u32| frames.saturating_sub(1);
        self.current + self.previous.map_or(0, spare) + self.next.map_or(0, spare)
    }
    // Keep one frame per neighbour. Use the following sound first, then
    // the preceding sound for any remaining frames.
    pub(crate) fn shifts(self, frames: u32) -> Option<(i32, i32)> {
        if !(1..=self.max()).contains(&frames) { return None; }
        let delta = frames as i32 - self.current as i32;
        let end = self.next.map_or(0, |n| delta.min(n as i32 - 1));
        Some((end - delta, end))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SoundTiming {
    pub lo: u32,
    pub hi: u32,
    pub phrase_end: u32,
}

impl SoundTiming {
    // Trim only the padding. Never cut off the selected sound.
    pub(crate) fn audition(self, d: &Document) -> Option<(u32, u32)> {
        self.audition_from(d, d.start)
    }

    fn audition_from(self, d: &Document, start: u32) -> Option<(u32, u32)> {
        if !d.lyrics.wide || d.lyrics.mixing || self.hi > d.scene.end { return None; }
        let lo = self.lo.saturating_sub(15).max(start);
        let hi = self.hi.saturating_add(15).min(self.phrase_end).min(d.scene.end);
        (lo < hi).then_some((lo, hi))
    }
}

fn spaced_length(note: &Note, frames: u32) -> u32 {
    if note.lock { note.hi - note.lo } else { frames }
}

// Unlocked sounds share one spacing, while the duration of each locked
// note is counted separately. Never assume one display character per sound.
struct Spacing {
    adjustable: u32,
    locked: u32,
    fixed_frames: u32,
}

impl Region {
    pub(crate) fn audition_span(&self, d: &Document) -> Option<(u32, u32)> {
        if self.actor != d.actor { return None; }
        let n = self.notes.get(d.lyrics.draft_sound)?;
        SoundTiming { lo: n.lo, hi: n.hi, phrase_end: self.end }.audition_from(d, self.start)
    }

    pub(crate) fn phrase_limits(&self) -> (u32, u32) {
        let plan = Spacing::for_notes(&self.notes);
        if plan.adjustable == 0 {
            let length = self.end - self.start;
            (length, length)
        } else {
            (plan.fixed_frames + plan.adjustable, 1_000_000)
        }
    }

    // Scale the user's actual boundaries, including pauses and gaps. Keep
    // locked lengths out of the scale factor and round absolute positions
    // so rounding errors don't accumulate towards the end of a phrase.
    pub(crate) fn fit_phrase(&self, (start, end): (u32, u32)) -> Result<Self> {
        ensure!(start < end && end <= 1_000_000, "開始と終了フレームを確認してください");
        let mut next = self.clone();
        if self.end - self.start == end - start {
            next.retime(start, end)?;
            return Ok(next);
        }
        let plan = Spacing::for_notes(&self.notes);
        ensure!(plan.adjustable != 0, "長さを変えるには、音の固定を解除してください");
        let mut required = plan.fixed_frames + plan.adjustable;
        ensure!(end - start >= required, "固定した音を含め、全体の長さは {required} F 以上必要です");
        let scale = f64::from(end - start - plan.fixed_frames)
            / f64::from(self.end - self.start - plan.fixed_frames);
        let (mut cursor, mut fixed) = (start, 0);
        for note in &mut next.notes {
            let place = |t: u32| start + fixed
                + (f64::from(t - self.start - fixed) * scale).round_ties_even() as u32;
            let length = note.hi - note.lo;
            note.lo = place(note.lo).clamp(cursor, end - required);
            required -= if note.lock { length } else { 1 };
            note.hi = if note.lock {
                fixed += length;
                note.lo + length
            } else {
                place(note.hi).clamp(note.lo + 1, end - required)
            };
            cursor = note.hi;
        }
        (next.start, next.end) = (start, end);
        Ok(next)
    }
}

impl Spacing {
    fn for_notes(notes: &[Note]) -> Self {
        let mut plan = Self { adjustable: 0, locked: 0, fixed_frames: 0 };
        for n in notes {
            if n.lock {
                plan.locked += 1;
                plan.fixed_frames += n.hi - n.lo;
            } else {
                plan.adjustable += 1;
            }
        }
        plan
    }
    fn end(&self, d: &Document, frames: u32) -> Result<u32> {
        let limit = if d.lyrics.wide { 1_000_000 } else { d.scene.end.max(d.last).min(1_000_000) };
        let fixed = d.start + self.fixed_frames;
        let en = d.english_ui;
        ensure!(self.adjustable > 0, "{}", if en { "Unlock a sound to change its duration." }
            else { "長さを変えたい音の固定を解除してください。" });
        let max = limit.saturating_sub(fixed) / self.adjustable;
        if max == 0 {
            anyhow::bail!(if en { "The sounds do not fit. Move the start earlier or shorten the reading." }
                else { "区間内にすべての音が収まりません。開始位置を早めるか、読みを短くしてください。" });
        }
        if frames == 0 || frames > max {
            anyhow::bail!(if en { format!("Enter a whole number of frames between 1 and {max} per sound.") }
                else { format!("1 音の長さは 1～{max} F の整数で指定してください。") });
        }
        Ok(fixed + self.adjustable * frames)
    }
}

impl Document {
    pub(crate) fn moving_pause_tail(&self) -> bool {
        self.lyrics.wide && self.lyrics.ripple_pauses
    }

    pub(crate) fn ripple_pause_draft(&self, text: &str) -> Option<&Region> {
        self.timing_draft(text).filter(|r| r.moves_tail(self.lyrics.draft_sound, self.moving_pause_tail()))
    }

    pub(crate) fn sound_time_hint(&self, text: &str, spacing: bool, frames: Option<u32>)
        -> Result<(String, Option<SoundTiming>)>
    {
        let en = self.english_ui;
        let text = text.trim();
        if spacing {
            if text.is_empty() {
                ensure!(frames != Some(0), "{}", if en { "Enter a whole number of frames from 1 to 1,000,000." }
                    else { "1～1,000,000 F の範囲で整数を入力してください。" });
                let label = if en { "Set the duration of each sound for the next line you type." } else { "次に入力する読みの、1 音あたりの長さを指定してください。" };
                return Ok((label.into(), None));
            }
            let prior = self.lyrics.timings.get(&self.actor);
            let mut index = self.lyrics.draft_sound;
            let matched;
            let notes = if let Some(r) = prior.filter(|r| r.text == text) {
                &r.notes
            } else {
                matched = match_notes(self.lyrics.ease_default, text, None, prior, &mut index)?;
                &matched
            };
            let plan = Spacing::for_notes(notes);
            let end = plan.end(self, frames.unwrap_or(1))?;
            // Cache the selected sound once per edit, including the actual
            // lengths of locked notes before it. Painting only reads this.
            let timing = frames.map(|frames| {
                let index = index.min(notes.len() - 1);
                let lo = self.start + notes[..index].iter().map(|n| spaced_length(n, frames)).sum::<u32>();
                SoundTiming { lo, hi: lo + spaced_length(&notes[index], frames), phrase_end: end }
            });
            let mut label = if en { format!("This changes the duration of {} {}.", plan.adjustable, if plan.adjustable == 1 { "sound" } else { "sounds" }) }
                else { format!("{} 音の長さを変更します。", plan.adjustable) };
            if plan.locked != 0 {
                label += &if en { format!(" The duration of {} locked {} stays the same.", plan.locked, if plan.locked == 1 { "sound" } else { "sounds" }) }
                    else { format!("固定した {} 音の長さは変わりません。", plan.locked) };
            }
            if frames.is_some() {
                let title = if en { "End" } else { "終了" };
                label += &format!("　{title}  {} → {} F", self.last.saturating_sub(1), end.saturating_sub(1));
                if end > self.scene.end {
                    label += if en { "    Applying this change will extend the scene." } else { "　確定するとシーンを延長します。" };
                }
            }
            return Ok((label, timing));
        }
        let i = self.lyrics.draft_sound;
        let draft = self.timing_draft(text);
        if let Some(r) = draft.filter(|r| r.moves_tail(i, self.moving_pause_tail())) {
            let Some(frames) = frames else {
                return Ok((if en { "Changing the pause shifts the following sounds and the end of the line." }
                    else { "間の長さを変えると、後ろの音とセリフの終了位置が一緒に移動します。" }.into(), None));
            };
            let delta = r.pause_delta(i, frames, en)?;
            let lo = r.notes[i].lo;
            let end = r.end.saturating_add_signed(delta);
            let title = if en { "Pause" } else { "間" };
            let finish = if en { "End" } else { "終了" };
            let mut label = format!("{title}  {frames} F    {finish}  {} → {} F",
                r.end.saturating_sub(1), end.saturating_sub(1));
            if end > self.scene.end {
                label += if en { "    Applying this change will extend the scene." } else { "　確定するとシーンを延長します。" };
            }
            return Ok((label, Some(SoundTiming { lo, hi: lo + frames, phrase_end: end })));
        }
        let (length, note) = draft.and_then(|r| {
            Some((r.sound_length(i)?, r.notes.get(i)?))
        })
            .context(if en { "Select an unlocked sound." } else { "固定されていない音を選択してください。" })?;
        let max = length.max();
        let Some(frames) = frames else {
            if max == 1 {
                let label = if en { "Only one frame is available for this sound." }
                    else { "この音に割り当てられる長さは1フレームです。" };
                return Ok((label.to_owned(), None));
            }
            return Ok((if en { format!("Choose 1–{max} frames. The length of the line stays the same.") }
                else { format!("1～{max} F で指定できます。セリフ全体の長さは変わりません。") }, None));
        };
        let (lo, hi) = length.shifts(frames).with_context(|| if en {
            format!("Enter a whole number of frames from 1 to {max}. Each adjacent sound needs at least one frame.")
        } else { format!("1～{max} F の範囲で整数を入力してください。隣の音には最低 1 F 必要です。") })?;
        let timing = Some(SoundTiming {
            lo: note.lo.saturating_add_signed(lo),
            hi: note.hi.saturating_add_signed(hi),
            phrase_end: self.last,
        });
        if frames == length.current {
            return Ok((if en { format!("The duration remains {frames} F.") } else { format!("長さは {frames} F のままです。") }, timing));
        }
        let changes = [
            (if en { "Previous" } else { "前の音" }, length.previous, lo),
            (if en { "Selected" } else { "選択音" }, Some(length.current), hi - lo),
            (if en { "Next" } else { "次の音" }, length.next, -hi),
        ];
        let label = changes.into_iter().filter_map(|(name, old, delta)| {
            let old = old?;
            (delta != 0)
                .then(|| format!("{name}  {old} → {} F", old.saturating_add_signed(delta)))
        }).collect::<Vec<_>>().join("　");
        Ok((label, timing))
    }

    pub(crate) fn set_lyric_spacing(&mut self, text: &str, frames: u32) -> Result<u32> {
        ensure!(
            self.current_lyrics().is_none(),
            "口パクの下書きを開いてください"
        );
        ensure!(
            (1..=1_000_000).contains(&frames),
            "1音の長さは 1 ～ 1,000,000 F で指定してください"
        );
        let text = text.trim();
        let prior = self.lyrics.timings.get(&self.actor);
        let mut selected = self.lyrics.draft_sound;
        let mut notes = match_notes(self.lyrics.ease_default, text, None, prior, &mut selected)?;
        self.auto_joins(prior, &mut notes);
        ensure!(!notes.is_empty(), "読みを入力してください");
        let target = Spacing::for_notes(&notes).end(self, frames)?;
        let mut end = self.start;
        for note in &mut notes {
            let len = spaced_length(note, frames);
            note.lo = end;
            end += len;
            note.hi = end;
        }
        debug_assert_eq!(end, target);
        let region = Region {
            actor: self.actor,
            layer: prior.and_then(|r| r.layer), score_timing: prior.is_some_and(|r| r.score_timing),
            start: self.start,
            end,
            text: text.into(),
            gain: prior.map_or(1., |r| r.gain),
            mapping: prior.map(|r| r.mapping.clone()).unwrap_or_default(),
            blends: prior.map(|r| r.blends.clone()).unwrap_or_default(),
            notes,
        };
        // The session restores the playback bounds on cancel. Only placing
        // the phrase should write motion keys or create an undo entry.
        self.last = end;
        let selection = selected.min(region.notes.len() - 1);
        self.lyrics.replace_timing(region);
        self.lyrics.draft_sound = selection;
        self.lyrics.view_first = None;
        self.lyrics.boundaries.clear();
        self.lyrics.pending = None;
        self.cancel_lyric_slider();
        self.lyrics.close_picker();
        Ok(end)
    }

    pub(crate) fn lyric_duration(&self, text: &str) -> Option<u32> {
        let note = self
            .timing_draft(text)?
            .notes
            .get(self.lyrics.draft_sound)?;
        Some(note.hi - note.lo)
    }

    pub(crate) fn set_lyric_duration(&mut self, text: &str, frames: u32) -> Result<()> {
        ensure!(
            self.current_lyrics().is_none(),
            "口パクの下書きを開いてください"
        );
        let ripple = self.moving_pause_tail();
        let draft = self.lyrics.timings.get_mut(&self.actor)
            .filter(|r| r.start == self.start && r.end == self.last && r.text == text.trim())
            .context("読みと区間を反映してから音の長さを指定してください")?;
        let i = self.lyrics.draft_sound;
        if draft.moves_tail(i, ripple) {
            let delta = draft.pause_delta(i, frames, self.english_ui)?;
            if delta == 0 { return Ok(()); }
            draft.stretch_pause(i, delta);
            self.last = draft.end;
            self.lyrics.history.record(i, history::Change::PauseLength(delta));
        } else {
            let start = i.saturating_sub(1);
            let old = (self.lyrics.wide && i < draft.notes.len())
                .then(|| draft.notes[start..(i + 2).min(draft.notes.len())].to_vec());
            draft.set_sound_duration(i, frames)?;
            if let Some(old) = old { self.lyrics.history.record_notes(i, draft, start, old); }
        }
        self.lyrics.pending = None;
        self.cancel_lyric_slider();
        Ok(())
    }

    pub(crate) fn insert_draft_pause(&mut self, text: &str, first: bool) -> Result<String> {
        self.insert_draft_sound(text, first, false)
    }

    pub(crate) fn insert_draft_sound(&mut self, text: &str, first: bool, voiced: bool) -> Result<String> {
        ensure!(self.current_lyrics().is_none(), "口パクの下書きを開いてください");
        let mut next = text.to_owned();
        let base = text.len() - text.trim_start().len();
        let Some(r) = self.timing_draft(text) else {
            ensure!(first, "先に「確定」を押してください");
            next.insert(base, '、');
            self.prepare_draft_timing(&next, false)?;
            self.lyrics.draft_sound = 0;
            return Ok(next);
        };
        let index = if first { 0 } else { self.lyrics.draft_sound };
        let mismatch = "読みの区切りが一致しません。入力欄に「、」を追加してください";
        let tokens = express::tokenize(&r.text)?;
        ensure!(tokens.len() < 100_000, "読みが長すぎます。区間を分けてください");
        ensure!(tokens.iter().map(|(kana, _)| express::sound_key(kana))
            .eq(r.notes.iter().map(|n| express::sound_key(&n.text))), mismatch);
        let spans = express::reading_spans(&r.text, &tokens).context(mismatch)?;
        let span = spans.get(index).context(mismatch)?;
        // Whitespace after a comma is ignored by the parser. Never silently
        // replace the existing gap or move a lock to another sound.
        ensure!(!r.text[span.clone()].trim().is_empty(),
            "選択中の空白はすでに間です。「長さ」で調整できます");
        let kana = if voiced { 'あ' } else { '、' };
        next.insert(base + span.start, kana);

        let ripple = !voiced && self.moving_pause_tail();
        let target = &r.notes[index];
        let frames = target.hi - target.lo;
        let lo = if index == 0 { r.start } else { target.lo };
        ensure!(!ripple || frames <= 1_000_000u32.saturating_sub(r.end), "{}",
            if self.english_ui { "Adding this pause would move the end past 1,000,000 F." }
            else { "間を入れるとセリフの終了位置が 1,000,000 F を超えます" });
        let r = self.lyrics.timings.get_mut(&self.actor).unwrap();
        let before = self.lyrics.wide.then(|| history::Change::Phrase(Box::new(r.clone()), Some(text.into())));
        r.notes.insert(index, Note {
            shape: None, parts: Vec::new(), close: None,
            join: if r.notes.iter().any(|n|n.join==super::Join::Auto) { super::Join::Auto } else { super::Join::Legacy },
            overlap: Default::default(), ease: self.lyrics.ease_default,
            text: kana.to_string(), lo, hi: lo + frames, vowel: voiced.then_some(0),
            level: if voiced { OPEN[0] } else { 0. }, lock: false,
        });
        if ripple {
            r.shift_tail(index + 1, frames as i32);
            self.last = r.end;
        } else if let Err(e) = fit_revision(&mut r.notes, r.start, r.end, index, index + 1) {
            r.notes.remove(index);
            return Err(e);
        }
        r.text.insert(span.start, kana);
        if let Some(before) = before { self.lyrics.history.record(index, before); }
        self.lyrics.draft_sound = index;
        self.lyrics.timing_drag = None;
        if first { self.lyrics.view_first = Some(0); }
        self.finish_draft_pause();
        Ok(next)
    }

    pub(crate) fn remove_draft_pause(&mut self, text: &str) -> Result<String> {
        ensure!(self.current_lyrics().is_none(), "口パクの下書きを開いてください");
        let index = self.lyrics.draft_sound;
        let ripple = self.moving_pause_tail();
        let r = self.lyrics.timings.get_mut(&self.actor)
            .filter(|r| r.text == text.trim() && (r.start, r.end) == (self.start, self.last))
            .context("読みと区間を確認してください")?;
        ensure!(r.notes.len() > 1, "セリフに少なくとも1音残してください");
        let next = r.without_pause(index)?;
        let before = self.lyrics.wide.then(|| history::Change::Phrase(Box::new(r.clone()), Some(text.into())));
        let (lo, hi) = (r.notes[index].lo, r.notes[index].hi);
        // Keep the exact occurrence even between consecutive pauses.
        let selected = if ripple {
            r.shift_tail(index + 1, -((hi - lo) as i32));
            self.last = r.end;
            index.min(r.notes.len() - 2)
        } else if let Some(right) = r.notes.get_mut(index + 1)
            && !right.lock && right.lo == hi
        {
            right.lo = lo;
            index
        } else if index > 0 && !r.notes[index - 1].lock && r.notes[index - 1].hi == lo {
            r.notes[index - 1].hi = hi;
            index - 1
        } else {
            anyhow::bail!("間に隣接する音の固定を解除してください");
        };
        r.notes.remove(index);
        r.text.clone_from(&next);
        if let Some(before) = before { self.lyrics.history.record(index, before); }
        self.lyrics.draft_sound = selected;
        self.finish_draft_pause();
        let mut reading = text.to_owned();
        let start = text.len() - text.trim_start().len();
        reading.replace_range(start..start + text.trim().len(), &next);
        Ok(reading)
    }

    fn finish_draft_pause(&mut self) {
        self.lyrics.pending = None;
        self.lyrics.boundaries.clear();
        self.lyrics.close_picker();
        self.cancel_lyric_slider();
        self.follow_sound_page();
    }

    pub(super) fn edit_draft_note(&mut self, action: Action) -> Result<()> {
        ensure!(
            self.current_lyrics().is_none(),
            "配置前の口パク区間を選択してください"
        );
        let index = self.lyrics.draft_sound;
        let draft = self
            .lyrics
            .timings
            .get_mut(&self.actor)
            .filter(|r| r.start == self.start && r.end == self.last)
            .context("読みと区間を確認してください")?;
        let note = draft.notes.get_mut(index).context("対象の音がありません")?;
        let before = self.lyrics.wide.then(|| note.clone());
        if let Action::Shape(i) = action {
            ensure!(!note.lock, "この音は固定されています");
            let model = &self.scene.actors[self.actor].model;
            let name = &model.morphs.get(i).context("表情を選んでください")?.name;
            ensure!(!name.is_empty() && model.morphs.iter().filter(|m| m.name == *name).count() == 1,
                "この名前では表情を特定できません");
            if !note.is_open() { note.level = 1.; }
            note.shape = Some(name.clone());
            note.parts.clear();
            note.vowel = None;
        } else { note.edit_sound(action)?; }
        if let Some(before) = before && before != *note {
            self.lyrics.history.record(index, history::Change::Notes(index, vec![before]));
        }
        self.lyrics.pending = None;
        self.lyrics.timing_drag = None;
        Ok(())
    }

    pub(super) fn draft_lyric_notes(&self, text: &str, selected: &mut usize) -> Result<Vec<Note>> {
        ensure!(
            self.start < self.last,
            "開始より後の終了フレームを指定してください"
        );
        let prior = self.lyrics.timings.get(&self.actor);
        let mut notes = revise_selected(self.lyrics.ease_default, text, self.start, self.last, prior, selected)?;
        self.auto_joins(prior, &mut notes);
        Ok(notes)
    }

    pub(crate) fn timing_draft(&self, text: &str) -> Option<&Region> {
        self.last_timing().filter(|r| r.text == text.trim())
    }

    pub(crate) fn displayed_phrase(&self, text: &str) -> Option<&Region> {
        let draft = self.timing_draft(text)?;
        Some(self.lyrics.track_preview.as_ref().unwrap_or(draft))
    }

    pub(crate) fn accept_phrase_timing(&mut self, next: Region) {
        (self.start, self.last) = (next.start, next.end);
        self.lyrics.replace_timing(next);
        self.lyrics.pending = None;
        self.lyrics.timing_drag = None;
        self.lyrics.close_picker();
    }

    /// Audition the whole sound with up to half a second on either side.
    /// Only the padding may be trimmed at the scene end, never the sound.
    pub(crate) fn sound_audition_span(&self, text: &str) -> Option<(u32, u32)> {
        self.timing_draft(text)?.audition_span(self)
    }

    pub(crate) fn last_timing(&self) -> Option<&Region> {
        self.lyrics.timings.get(&self.actor)
            .filter(|r| r.start == self.start && r.end == self.last)
    }

    // Keep visible notes under the pointer. Advance the window only as
    // far as needed to expose a neighbour reached from a number field.
    pub(crate) fn focus_draft_sound(&mut self, index: usize) {
        if self.lyrics.wide && let Some(r) = self.last_timing()
            && index < r.notes.len()
        {
            let view = self.timing_window(r);
            let first = view.start.min(index).max((index + 1).saturating_sub(view.len()));
            self.lyrics.view_first = Some(first);
        }
        self.lyrics.selected_join = None;
        self.lyrics.draft_sound = index;
    }

    pub(crate) fn release_reading_lock(&mut self, index: usize) -> Result<()> {
        ensure!(self.current_lyrics().is_none(), "下書きを開いてください");
        let prior = self.last_timing()
            .and_then(|r| r.notes.get(index))
            .context("前の読みを確認してください")?;
        ensure!(prior.lock, "すでに固定を解除しました");
        self.lyrics.draft_sound = index;
        self.edit_draft_note(Action::Lock)
    }

    pub(crate) fn timing_window(&self, r: &Region) -> std::ops::Range<usize> {
        // Freeze the displayed interval for the entire drag. The selected
        // sound changes at mouse-down and must not slide the rail underneath it.
        let count = if self.lyrics.wide { self.lyrics.view_notes.unwrap_or(14) } else { 7 }
            .min(r.notes.len());
        let manual = self.lyrics.wide.then_some(self.lyrics.view_first).flatten();
        let start = self
            .lyrics
            .timing_drag.as_ref()
            .map(|drag| drag.first)
            .or(manual)
            .unwrap_or_else(|| self.lyrics.draft_sound.saturating_sub(count / 2))
            .min(r.notes.len().saturating_sub(count));
        start..(start + count).min(r.notes.len())
    }

    /// Scrolling the strip must not change the selected sound or project clock.
    pub(crate) fn scroll_lyric_window(&mut self, text: &str, by: i32) {
        if !self.lyrics.wide || self.lyrics.timing_drag.is_some() {
            return;
        }
        let Some(r) = self.timing_draft(text) else {
            return;
        };
        let view = self.timing_window(r);
        let last = r.notes.len().saturating_sub(view.len());
        self.lyrics.view_first = Some(view.start.saturating_add_signed(by as isize).min(last));
    }

    pub(crate) fn zoom_selected_sound(&mut self, text: &str, step: i32) {
        let Some(r) = self.timing_draft(text) else { return };
        let view = self.timing_window(r);
        let index = self.lyrics.draft_sound;
        let anchor = if view.contains(&index) {
            let left = r.notes[view.start].lo;
            let width = (r.notes[view.end - 1].hi - left).max(1);
            let n = &r.notes[index];
            ((n.lo - left) as f32 + (n.hi - n.lo) as f32 * 0.5) / width as f32
        } else {
            // Respect an intentional pan away from the selection.
            0.5
        };
        self.zoom_sounds(text, step, anchor);
    }

    pub(crate) fn zoom_sounds(&mut self, text: &str, step: i32, anchor: f32) {
        if self.lyrics.timing_drag.is_some() { return; }
        let Some(r) = self.timing_draft(text) else { return };
        let view = self.timing_window(r);
        let len = r.notes.len();
        if len == 0 { return; }
        let count = match step.cmp(&0) {
            std::cmp::Ordering::Equal => len,
            std::cmp::Ordering::Greater => view.len() * 2 / 3,
            std::cmp::Ordering::Less => (view.len() * 3).div_ceil(2),
        }.clamp(1, len);
        let anchor = anchor.clamp(0., 1.);
        // The rail is proportional to duration. Find the window of whole
        // sounds that keeps the time under the pointer as close as possible.
        let at = |first: usize, end: usize| {
            let lo = r.notes[first].lo;
            lo as f32 + (r.notes[end - 1].hi - lo) as f32 * anchor
        };
        let time = at(view.start, view.end);
        let sound = r.notes.partition_point(|n| n.hi as f32 <= time)
            .clamp(view.start, view.end - 1);
        let earliest = (sound + 1).saturating_sub(count);
        let mut lo = earliest;
        let mut hi = sound.min(len - count);
        while lo < hi {
            let mid = (lo + hi) / 2;
            if at(mid, mid + count) < time { lo = mid + 1; } else { hi = mid; }
        }
        if lo > earliest
            && (at(lo - 1, lo - 1 + count) - time).abs() < (at(lo, lo + count) - time).abs()
        {
            lo -= 1;
        }
        self.lyrics.view_first = Some(lo);
        // The fit command remains in effect when a rest or syllable is added.
        self.lyrics.view_notes = Some(if count == len { usize::MAX } else { count });
    }

    pub(crate) fn timing_span(&self, r: &Region, index: usize) -> (u32, u32) {
        let n = &r.notes[index];
        let Some(drag) = self.lyrics.timing_drag.as_ref().filter(|g| g.actor == self.actor) else {
            return (n.lo, n.hi);
        };
        drag.spans[index]
    }

    pub(crate) fn preview_bounds(&self, r: &Region) -> (u32, u32) {
        let Some(drag) = self.lyrics.timing_drag.as_ref().filter(|g| g.actor == r.actor) else {
            return (r.start, r.end);
        };
        (r.start, drag.end)
    }

    fn start_boundary(&mut self, edge: usize, grab: f32, width: f32, nearest: bool) {
        let Some(r) = self.lyrics.timings.get(&self.actor) else { return };
        let view = if self.timeline.mode == crate::sheet::Mode::Expressions && !self.timeline.expression_detail &&
            !self.timeline.expression_tree { 0..r.notes.len() } else { self.timing_window(r) };
        if edge <= view.start || edge >= view.end || width < 1. { return; }
        let after_pause = r.moves_tail(edge - 1, self.moving_pause_tail());
        let selected = &mut self.lyrics.boundaries;
        if !selected.contains(&edge) { selected.clear(); }
        let tail = selected.is_empty() && after_pause;
        let first = selected.first().copied().unwrap_or(edge);
        let last = selected.last().copied().unwrap_or(edge);
        if first == 0 || last >= r.notes.len() { return; }
        let left: Vec<_> = if tail { vec![edge - 1] } else {
            (0..first).rev().filter(|&i| !r.notes[i].lock).collect()
        };
        let right: Vec<_> = (last..r.notes.len()).filter(|&i| !r.notes[i].lock).collect();
        if left.is_empty() || (!tail && right.is_empty()) { return; }
        let spare = |indices: &[usize]| indices.iter().map(|&i| {
            (r.notes[i].hi - r.notes[i].lo - 1) as i32
        }).sum::<i32>();
        let bounds = (-spare(&left), if tail { 1_000_000 - r.end as i32 } else { spare(&right) });
        let duration = r.notes[view.end - 1].hi - r.notes[view.start].lo;
        self.lyrics.timing_drag = Some(BoundaryDrag {
            actor: self.actor, edge, original: r.notes[edge].lo, grab,
            frames_per_px: duration as f32 / width, first: view.start,
            delta: 0, bounds, left, right, nearest, tail,
            spans: r.notes.iter().map(|n| (n.lo, n.hi)).collect(), end: r.end,
        });
        self.lyrics.draft_sound = if tail { edge - 1 } else { edge };
    }

    fn drag_boundary(&mut self, x: f32, end: bool) -> bool {
        let Some(mut drag) = self.lyrics.timing_drag.take() else { return false };
        let Some(r) = self.lyrics.timings.get_mut(&self.actor) else { return true };
        if drag.actor != self.actor || drag.edge >= r.notes.len()
            || r.notes[drag.edge].lo != drag.original { return true; }
        drag.update(r, drag.delta_at(x));
        if end {
            if drag.delta != 0 {
                let selected = &self.lyrics.boundaries;
                drag.swap(r);
                if self.lyrics.wide {
                    self.lyrics.history.record(self.lyrics.draft_sound, history::Change::Move(drag, selected.clone()));
                }
                (self.start, self.last) = (r.start, r.end);
                self.lyrics.pending = None;
            }
        } else {
            self.lyrics.timing_drag = Some(drag);
        }
        true
    }

    pub(crate) fn prepare_draft_timing(&mut self, text: &str, redistribute: bool) -> Result<usize> {
        ensure!(
            self.current_lyrics().is_none(),
            "配置前の口パク区間を選択してください"
        );
        // Use the same reading as timing_draft, spacing and placement. Leading
        // or trailing whitespace in a pasted line is not a new revision.
        let text = text.trim();
        let mut selected = self.lyrics.draft_sound;
        let prior = self.lyrics.timings.get(&self.actor);
        let mut notes = arranged_notes(self.lyrics.ease_default, text, self.start, self.last, prior, redistribute, &mut selected)?;
        self.auto_joins(prior, &mut notes);
        let count = notes.len();
        ensure!(count > 0, "読みを入力してください");
        let region = Region {
            layer: prior.and_then(|r| r.layer), score_timing: prior.is_some_and(|r| r.score_timing),
            actor: self.actor,
            text: text.into(),
            start: self.start,
            end: self.last,
            notes,
            gain: prior.map_or(1., |r| r.gain),
            mapping: prior.map(|r| r.mapping.clone()).unwrap_or_default(),
            blends: prior.map(|r| r.blends.clone()).unwrap_or_default(),
        };
        self.lyrics.replace_timing(region);
        self.lyrics.pending = None;
        self.lyrics.timing_drag = None;
        self.lyrics.view_first = None;
        self.lyrics.boundaries.clear();
        self.lyrics.close_picker();
        // Follow the matched sound so the next adjustment edits the same
        // occurrence even when kana were inserted on both sides.
        self.lyrics.draft_sound = selected.min(count - 1);
        Ok(count)
    }

    pub(super) fn start_tap_pass(&mut self, count: usize) -> Result<()> {
        ensure!(count >= 2, "タップ入力には2音以上必要です");
        // Each take starts at the first sound, regardless of the selection
        // we will restore if the expression session is cancelled.
        let lyrics = &mut self.lyrics;
        lyrics.draft_sound = 0;
        lyrics.history.recorded_tap = false;
        lyrics.view_first = None;
        lyrics.pending = None;
        lyrics.timing_drag = None;
        lyrics.close_picker();
        Ok(())
    }

    pub(super) fn mark_draft_timing(&mut self, frame: u32) -> Result<bool> {
        let region = self
            .lyrics
            .timings
            .get_mut(&self.actor)
            .context("読みを確認してください")?;
        let i = self.lyrics.draft_sound;
        ensure!(frame < region.end, "口パクの区間が終了しました");
        let before = (self.lyrics.wide && !self.lyrics.history.recorded_tap)
            .then(|| Box::new(region.clone()));
        let next = region.tap_next(i, frame)?;
        if let Some(before) = before && *before != *region {
            self.lyrics.history.record(i, history::Change::Phrase(before, None));
            self.lyrics.history.recorded_tap = true;
        }
        let finished = next + 1 == region.notes.len();
        self.lyrics.draft_sound = next;
        self.follow_sound_page();
        Ok(finished)
    }

    fn tap_feedback(&self, finished: bool) -> String {
        let index = self.lyrics.draft_sound;
        let r = &self.lyrics.timings[&self.actor];
        // A locked sound keeps its length, so the boundary actually used can
        // differ from the instant when the performer pressed Space.
        let frame = r.notes[index].lo;
        let count = r.notes.len();
        match (self.english_ui, finished) {
            (true, true) => format!("The last sound starts at {frame} F. Drag a boundary to fine-tune the timing."),
            (false, true) => format!("最後の音は {frame} F からです。境界をドラッグして微調整できます。"),
            (true, false) => format!("Sound {} / {count}   {frame} F    Press Space for the next sound.", index + 1),
            (false, false) => format!("{} / {count} 音目　{frame} F　Space で次の音に進みます。", index + 1),
        }
    }

    fn follow_sound_page(&mut self) {
        if !self.lyrics.wide {
            return;
        }
        let Some(r) = self.lyrics.timings.get(&self.actor) else {
            return;
        };
        let view = self.timing_window(r);
        let i = self.lyrics.draft_sound;
        let first = if view.contains(&i) && self.lyrics.view_first.is_some() {
            view.start
        } else {
            // Keep one preceding syllable in view as the next page begins.
            i.saturating_sub(usize::from(view.len() > 1))
                .min(r.notes.len().saturating_sub(view.len()))
        };
        self.lyrics.view_first = Some(first);
    }
}

fn tap_frame(d: &Document, origin: f64, elapsed: std::time::Duration, once: Option<u32>) -> u32 {
    let next = (origin + elapsed.as_secs_f64() * d.speed * 30.).round_ties_even() as u64;
    crate::ui::playback_frame(next, d.frame, d.start, once.unwrap_or(d.last), once.is_none() && d.looped).0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sound_field_step_preserves_the_view_and_skips_only_ineligible_sounds() -> Result<()> {
        let mut d = Document::new(crate::scene::blank(), None);
        let text = "あ、いうえお";
        d.lyrics.wide = true;
        d.lyrics.view_notes = Some(3);
        d.set_lyric_spacing(text, 6)?;
        d.lyrics.draft_sound = 2;
        d.edit_draft_note(Action::Lock)?;
        let r = d.timing_draft(text).unwrap().clone();
        assert_eq!(r.next_editable_sound(0, false, false, false), Some(1));
        assert_eq!(r.next_editable_sound(0, true, false, false), Some(3));
        assert_eq!(r.next_editable_sound(3, true, true, false), Some(0));
        assert_eq!(r.next_editable_sound(5, true, false, false), None);
        assert_eq!(r.next_editable_sound(0, false, true, false), None);
        d.focus_draft_sound(0);
        assert_eq!(d.timing_window(&r), 0..3);
        d.focus_draft_sound(1);
        assert_eq!(d.timing_window(&r), 0..3);
        d.focus_draft_sound(3);
        assert_eq!(d.timing_window(&r), 1..4);
        assert!(d.set_lyric_number(Field::Percent, 150.).is_err());
        assert!(parse_opening("99.9999999", false).is_err());
        assert_eq!(parse_opening("100.0", false)?, 100);
        assert_eq!(d.timing_draft(text), Some(&r));
        Ok(())
    }

    #[test]
    fn sound_audition_uses_the_current_draft_and_trims_only_context() -> Result<()> {
        let mut d = Document::new(crate::scene::blank(), None);
        d.scene.end = 140;
        d.lyrics.wide = true;
        d.start = 7;
        let text = "きゃー、いうえ";
        d.set_lyric_spacing(text, 20)?;
        let original = d.last_timing().unwrap().clone();
        for (i, expected) in [(0, (7, 42)), (1, (12, 62)), (2, (32, 82)), (4, (72, 107))] {
            d.lyrics.draft_sound = i;
            assert_eq!(d.sound_audition_span(text), Some(expected));
        }
        d.lyrics.draft_sound = 2;
        assert_eq!(d.sound_audition_span("別の読み"), None);
        d.scene.end = 70;
        assert_eq!(d.sound_audition_span(text), Some((32, 70)));
        d.scene.end = 66;
        assert_eq!(d.sound_audition_span(text), None);
        assert_eq!(d.last_timing(), Some(&original));
        assert_eq!((d.start, d.last), (7, 107));
        assert!(d.undo.is_empty());
        Ok(())
    }

    #[test]
    fn ripple_pause_preserves_gaps_locked_notes_and_draft_history() -> Result<()> {
        let mut d = Document::new(crate::scene::blank(), None);
        d.start = 12;
        d.lyrics.wide = true;
        let source = "  あいう  ";
        d.set_lyric_spacing(source, 6)?;
        let r = d.lyrics.timings.get_mut(&d.actor).unwrap();
        r.score_timing = true;
        r.notes[0].hi -= 1;
        r.notes[0].lock = true;
        r.notes[1].lock = true;
        r.notes[1].level = 0.32;
        let original = r.clone();
        assert!(!d.moving_pause_tail());
        d.lyrics.ripple_pauses = true;
        let leading = d.insert_draft_pause(source, true)?;
        assert_eq!(leading, "  、あいう  ");
        assert_eq!((d.start, d.last, d.lyric_duration(&leading)), (12, 35, Some(5)));
        assert_eq!(d.remove_draft_pause(&leading)?, source);
        assert_eq!(d.last_timing(), Some(&original));

        d.lyrics.draft_sound = 1;
        let mut reading = d.insert_draft_pause(source, false)?;
        assert_eq!(reading, "  あ、いう  ");
        let inserted = d.last_timing().unwrap().clone();
        assert_eq!(inserted.next_editable_sound(0, false, false, true), Some(1));
        assert!(inserted.sound_length(1).is_none());
        let (_, timing) = d.sound_time_hint(&reading, false, Some(10))?;
        assert_eq!(timing, Some(SoundTiming { lo: 18, hi: 28, phrase_end: 40 }));
        assert!(d.set_lyric_duration(&reading, 0).is_err());
        assert!(d.set_lyric_duration(&reading, 1_000_000).is_err());
        assert_eq!(d.last_timing(), Some(&inserted));
        d.set_lyric_duration(&reading, 10)?;
        let stretched = d.last_timing().unwrap().clone();
        assert_eq!(stretched.end, 40);
        assert_eq!((stretched.notes[2].lo, stretched.notes[2].hi), (28, 34));
        let mut gain = 1.;
        d.swap_draft_edit(&mut reading, &mut gain, false);
        assert_eq!(d.last_timing(), Some(&inserted));
        d.swap_draft_edit(&mut reading, &mut gain, true);
        assert_eq!(d.last_timing(), Some(&stretched));
        d.start_boundary(2, 0., 280., false);
        assert!(d.drag_boundary(-30., true));
        assert_eq!((d.last, d.lyric_duration(&reading)), (37, Some(7)));
        assert_eq!(d.remove_draft_pause(&reading)?, source);
        assert_eq!(d.last_timing(), Some(&original));
        assert!(d.undo.is_empty() && d.lyrics.regions.is_empty());
        Ok(())
    }

    #[test]
    fn insert_draft_pause_preserves_spelling_locks_and_exact_occurrence() -> Result<()> {
        let mut d = Document::new(crate::scene::blank(), None);
        d.lyrics.wide = true;
        (d.start, d.last) = (10, 70);
        let source = "  ｷﾞｬｰ　 あ､  き\u{3099}ゃ  ";
        d.prepare_draft_timing(source, false)?;
        d.lyrics.draft_sound = 3;
        d.edit_draft_note(Action::Lock)?;
        let original = d.last_timing().unwrap().clone();
        let with = d.insert_draft_pause(source, false)?;
        assert_eq!(with, "  ｷﾞｬｰ　 あ、､  き\u{3099}ゃ  ");
        let r = d.timing_draft(&with).unwrap();
        assert!(r.notes[3].is_pause() && !r.notes[3].lock);
        assert_eq!(&r.notes[4..], &original.notes[3..]);
        assert_eq!(d.remove_draft_pause(&with)?, source);
        assert_eq!(d.last_timing(), Some(&original));
        let leading = d.insert_draft_pause(source, true)?;
        assert_eq!(leading, "  、ｷﾞｬｰ　 あ､  き\u{3099}ゃ  ");
        assert_eq!(d.remove_draft_pause(&leading)?, source);
        assert_eq!(d.last_timing(), Some(&original));
        Ok(())
    }

    #[test]
    fn insert_draft_pause_does_not_overwrite_a_space_or_a_full_range() -> Result<()> {
        let mut d = Document::new(crate::scene::blank(), None);
        (d.start, d.last) = (0, 3);
        d.prepare_draft_timing("あ い", false)?;
        let original = d.last_timing().unwrap().clone();
        d.lyrics.draft_sound = 1;
        assert!(d.insert_draft_pause("あ い", false).is_err());
        d.lyrics.draft_sound = 2;
        assert!(d.insert_draft_pause("あ い", false).is_err());
        assert_eq!(d.last_timing(), Some(&original));
        assert_eq!(d.lyrics.draft_sound, 2);
        Ok(())
    }

    #[test]
    fn remove_draft_pause_restores_timing_without_losing_other_edits() -> Result<()> {
        let mut d = Document::new(crate::scene::blank(), None);
        d.lyrics.wide = true;
        (d.start, d.last) = (0, 60);
        d.prepare_draft_timing("きみがすき", false)?;
        d.lyrics.draft_sound = 1;
        d.set_lyric_duration("きみがすき", 14)?;
        d.edit_draft_note(Action::Lock)?;
        d.lyrics.draft_sound = 3;
        d.edit_draft_note(Action::LevelPreset(Some(35)))?;
        let original = d.last_timing().unwrap().clone();
        d.prepare_draft_timing("きみが、 すき", false)?;
        d.lyrics.draft_sound = 3;
        d.set_lyric_duration("きみが、 すき", 4)?;
        d.lyrics.boundaries.insert(4);
        let text = d.remove_draft_pause("きみが、 すき")?;
        assert_eq!(text, "きみがすき");
        assert_eq!(d.timing_draft(&text), Some(&original));
        assert_eq!(d.lyrics.draft_sound, 3);
        assert!(d.lyrics.boundaries.is_empty());
        assert!(d.undo.is_empty() && d.lyrics.regions.is_empty());
        Ok(())
    }

    #[test]
    fn remove_draft_pause_targets_one_rest_and_respects_locks() -> Result<()> {
        let mut d = Document::new(crate::scene::blank(), None);
        (d.start, d.last) = (0, 40);
        d.prepare_draft_timing("あ、、い", false)?;
        d.lyrics.draft_sound = 2;
        d.edit_draft_note(Action::Lock)?;
        let original = d.last_timing().unwrap().clone();
        assert!(d.remove_draft_pause("あ、、い").is_err());
        assert_eq!(d.last_timing(), Some(&original));
        d.lyrics.draft_sound = 1;
        assert_eq!(d.remove_draft_pause("あ、、い")?, "あ、い");
        let notes = &d.last_timing().unwrap().notes;
        assert_eq!(notes[0].hi, 20);
        assert_eq!(&notes[1..], &original.notes[2..]);
        assert_eq!(d.lyrics.draft_sound, 0);
        Ok(())
    }

    #[test]
    fn remove_draft_pause_preserves_spelling_and_protects_closed_syllables() -> Result<()> {
        let mut d = Document::new(crate::scene::blank(), None);
        (d.start, d.last) = (0, 80);
        let input = "ｷﾞｬん  す　 きっ";
        d.prepare_draft_timing(input, false)?;
        d.lyrics.draft_sound = 1;
        assert!(d.remove_draft_pause(input).is_err());
        d.lyrics.draft_sound = 3;
        assert_eq!(d.remove_draft_pause(input)?, "ｷﾞｬん  すきっ");
        d.lyrics.draft_sound = 4;
        assert!(d.remove_draft_pause("ｷﾞｬん  すきっ").is_err());
        Ok(())
    }

    #[test]
    fn long_phrase_scroll_and_follow_leave_note_timing_intact() -> Result<()> {
        let mut d = Document::new(crate::scene::blank(), None);
        let text = "あいうえおかきくけこさしすせそたちつてとなにぬねのはひふへほ";
        d.lyrics.wide = true;
        d.start = 0;
        d.set_lyric_spacing(text, 3)?;
        let original = d.timing_draft(text).unwrap().clone();
        let frame = d.frame;
        d.scroll_lyric_window(text, 13);
        assert_eq!(d.timing_window(&original), 13..27);
        d.scroll_lyric_window(text, 999);
        assert_eq!(d.timing_window(&original), 16..30);
        assert_eq!((d.frame, d.lyrics.draft_sound), (frame, 0));
        d.follow_sound_page();
        assert_eq!(d.timing_window(&original), 0..14);
        d.lyrics.draft_sound = 13;
        d.follow_sound_page();
        assert_eq!(d.timing_window(&original), 0..14);
        d.lyrics.draft_sound = 14;
        d.follow_sound_page();
        assert_eq!(d.timing_window(&original), 13..27);
        assert_eq!(d.timing_draft(text), Some(&original));
        assert!(d.undo.is_empty());
        Ok(())
    }

    #[test]
    fn sound_length_preview_and_commit_preserve_both_score_gaps() -> Result<()> {
        let mut d = Document::new(crate::scene::blank(), None);
        let text = "あいう";
        d.start = 10;
        d.set_lyric_spacing(text, 6)?;
        d.lyrics.draft_sound = 1;
        let r = d.lyrics.timings.get_mut(&d.actor).unwrap();
        r.score_timing = true;
        r.notes[0].hi -= 2;
        r.notes[2].lo += 1;
        let plan = r.sound_length(1).unwrap();
        assert_eq!(plan.max(), 13);
        assert_eq!(plan.shifts(13), Some((-3, 4)));
        let original = r.clone();
        assert!(d.sound_time_hint(text, false, Some(14)).is_err());
        assert!(d.set_lyric_duration(text, 14).is_err());
        assert_eq!(d.timing_draft(text), Some(&original));
        let (hint, timing) = d.sound_time_hint(text, false, Some(13))?;
        assert_eq!(timing, Some(SoundTiming { lo: 13, hi: 26, phrase_end: 28 }));
        assert!(hint.contains("4 → 1 F") && hint.contains("5 → 1 F"));
        d.set_lyric_duration(text, 13)?;
        let r = d.timing_draft(text).unwrap();
        assert_eq!(r.notes.iter().map(|n| (n.lo, n.hi)).collect::<Vec<_>>(), [(10, 11), (13, 26), (27, 28)]);
        assert_eq!((r.start, r.end, r.score_timing), (10, 28, true));
        Ok(())
    }

    #[test]
    fn sound_spacing_preview_counts_locked_and_contracted_sounds() -> Result<()> {
        let mut d = Document::new(crate::scene::blank(), None);
        d.scene.end = 36;
        d.start = 10;
        let text = "きゃく、は";
        d.set_lyric_spacing(text, 5)?;
        d.lyrics.draft_sound = 1;
        d.edit_draft_note(Action::Lock)?;
        let (preview, timing) = d.sound_time_hint(text, true, Some(7))?;
        assert_eq!(timing, Some(SoundTiming { lo: 17, hi: 22, phrase_end: 36 }));
        assert!(preview.contains("3 音") && preview.contains("1 音") && preview.contains("29 → 35 F"));
        assert!(d.sound_time_hint(text, true, Some(8)).is_err());
        assert!(d.set_lyric_spacing(text, 8).is_err());
        assert_eq!(d.last, 30);
        d.lyrics.wide = true;
        let (preview, timing) = d.sound_time_hint(text, true, Some(8))?;
        let timing = timing.unwrap();
        assert_eq!(timing, SoundTiming { lo: 18, hi: 23, phrase_end: 39 });
        assert_eq!(timing.audition(&d), Some((10, 36)));
        assert!(preview.contains("29 → 38 F") && preview.contains("延長"));
        assert_eq!(d.set_lyric_spacing(text, 8)?, 39);
        assert_eq!(d.lyric_duration(text), Some(5));
        assert_eq!(d.sound_audition_span(text), timing.audition(&d));
        d.lyrics.draft_sound = 3;
        let (_, last) = d.sound_time_hint(text, true, Some(8))?;
        assert_eq!(last.unwrap().audition(&d), None);
        let (_, shortened) = d.sound_time_hint(text, true, Some(7))?;
        assert_eq!(shortened.unwrap().audition(&d), Some((14, 36)));
        assert_eq!(d.scene.end, 36);
        Ok(())
    }

    #[test]
    fn draft_spacing_and_duration_keep_locks_and_reject_overflow_without_writes() -> Result<()> {
        let mut scene = crate::scene::blank();
        scene.end = 70;
        let mut d = Document::new(scene, None);
        d.start = 8;
        d.last = 9;
        // きゃ is one sound. The old one-frame range is not a constraint.
        assert_eq!(d.set_lyric_spacing("きゃいう", 5)?, 23);
        d.lyrics.draft_sound = 1;
        d.set_lyric_duration("きゃいう", 7)?;
        assert_eq!(d.lyric_duration("きゃいう"), Some(7));
        d.edit_draft_note(Action::LevelPreset(Some(30)))?;
        d.edit_draft_note(Action::Lock)?;
        let text = "きゃいうえ";
        assert_eq!(d.set_lyric_spacing(text, 4)?, 27);
        assert!(d.set_lyric_duration(text, 5).is_err());
        d.lyrics.draft_sound = 3;
        d.set_lyric_duration(text, 6)?;
        let before = d.timing_draft(text).unwrap().clone();
        assert_eq!(
            before
                .notes
                .iter()
                .map(|n| (n.lo, n.hi))
                .collect::<Vec<_>>(),
            [(8, 12), (12, 19), (19, 21), (21, 27)]
        );
        assert!(before.notes[1].lock && before.notes[1].level == 0.3);
        assert!(d.set_lyric_spacing(text, 20).is_err());
        assert!(d.set_lyric_duration(text, 8).is_err());
        assert_eq!(d.timing_draft(text), Some(&before));
        assert_eq!((d.start, d.last, d.scene.end), (8, 27, 70));
        assert!(d.undo.is_empty() && d.lyrics.regions.is_empty());
        Ok(())
    }

    #[test]
    fn draft_and_placed_division_keep_the_same_locked_sound_and_vowel_weights() -> Result<()> {
        let mut d = Document::new(crate::scene::blank(), None);
        (d.start, d.last) = (5, 17);
        d.prepare_draft_timing("あいう", false)?;
        d.lyrics.draft_sound = 1;
        d.edit_draft_note(Action::Vowel(1))?;
        d.edit_draft_note(Action::LevelPreset(Some(30)))?;
        d.edit_draft_note(Action::Lock)?;
        let mut placed = d.timing_draft("あいう").unwrap().clone();
        let text = "あーいう";
        let mut selected = 1;
        placed.arrange_reading(text.into(), 5, 17, true, &mut selected)?;
        d.prepare_draft_timing(text, true)?;
        let draft = d.timing_draft(text).unwrap();
        assert_eq!(draft, &placed);
        assert_eq!(draft.notes.iter().map(|n| (n.lo, n.hi)).collect::<Vec<_>>(),
            [(5, 10), (10, 14), (14, 17)]);
        let n = &draft.notes[1];
        assert!(n.lock && n.vowel == Some(2) && n.level == 0.3);
        assert_eq!((selected, d.lyrics.draft_sound), (1, 1));
        assert!(d.undo.is_empty());
        Ok(())
    }

    #[test]
    fn draft_resize_matches_added_sound_before_dividing_locked_notes() -> Result<()> {
        let mut d = Document::new(crate::scene::blank(), None);
        (d.start, d.last) = (0, 10);
        d.prepare_draft_timing("あい", false)?;
        for (i, percent) in [(0, 30), (1, 65)] {
            d.lyrics.draft_sound = i;
            d.edit_draft_note(Action::Vowel(2))?;
            d.edit_draft_note(Action::LevelPreset(Some(percent)))?;
            d.edit_draft_note(Action::Lock)?;
        }
        let before = d.timing_draft("あい").unwrap().clone();
        assert!(before.notes.iter().all(|n| n.lock && n.hi - n.lo == 5));
        d.last = 9;
        assert!(d.prepare_draft_timing("あいう", false).is_err());
        assert_eq!(d.lyrics.timings.get(&d.actor), Some(&before));
        assert_eq!(d.lyrics.draft_sound, 1);

        d.last = 15;
        assert_eq!(d.prepare_draft_timing("あいう", false)?, 3);
        let revised = d.timing_draft("あいう").unwrap();
        assert_eq!(&revised.notes[..2], before.notes.as_slice());
        let added = &revised.notes[2];
        assert_eq!(
            (added.text.as_str(), added.lo, added.hi, added.lock),
            ("う", 10, 15, false)
        );
        assert!(d.undo.is_empty() && d.lyrics.regions.is_empty());
        Ok(())
    }

    #[test]
    fn kana_revision_follows_the_edited_occurrence_through_both_sides() -> Result<()> {
        let mut d = Document::new(crate::scene::blank(), None);
        d.last = 120;
        d.prepare_draft_timing("あいいう", false)?;
        d.lyrics.draft_sound = 1;
        d.edit_draft_note(Action::LevelPreset(Some(24)))?;
        d.lyrics.draft_sound = 2;
        d.edit_draft_note(Action::LevelPreset(Some(77)))?;
        d.edit_draft_note(Action::Vowel(2))?;
        d.prepare_draft_timing("さかイいえ", false)?;
        assert_eq!(d.lyrics.draft_sound, 3);
        let notes = &d.timing_draft("さかイいえ").unwrap().notes;
        assert_eq!(notes[2].level, 0.24);
        assert_eq!((notes[3].level, notes[3].vowel), (0.77, Some(3)));
        d.edit_draft_note(Action::LevelPreset(Some(58)))?;
        let notes = &d.timing_draft("さかイいえ").unwrap().notes;
        assert_eq!((notes[2].level, notes[3].level), (0.24, 0.58));
        assert!(d.undo.is_empty());
        Ok(())
    }

    #[test]
    fn pasted_line_with_padding_has_an_editable_timing() -> Result<()> {
        let mut d = Document::new(crate::scene::blank(), None);
        d.last = 120;
        let input = "　あ い　\r\n";
        assert_eq!(d.prepare_draft_timing(input, false)?, 3);
        d.edit_draft_note(Action::LevelPreset(Some(50)))?;
        let r = d.timing_draft(input).unwrap();
        assert_eq!(r.text, "あ い");
        assert_eq!(r.notes[0].level, 0.5);
        assert_eq!(r.notes[1].vowel, None);
        assert_eq!(d.timing_draft("あ い"), Some(r));
        Ok(())
    }

    #[test]
    fn reading_lock_retries_only_the_conflicting_sound_without_placing_keys() -> Result<()> {
        let mut d = Document::new(crate::scene::blank(), None);
        d.last = 120;
        d.prepare_draft_timing("あいう", false)?;
        d.edit_draft_note(Action::Lock)?;
        d.lyrics.draft_sound = 1;
        d.edit_draft_note(Action::LevelPreset(Some(37)))?;
        d.edit_draft_note(Action::Lock)?;
        let prior = d.last_timing().unwrap().clone();
        let error = d.prepare_draft_timing("あえう", false).unwrap_err();
        let blocked = error.downcast_ref::<LockedSound>().unwrap().index;
        assert_eq!(blocked, 1);
        assert_eq!(d.last_timing(), Some(&prior));
        assert!(d.timing_draft("あえう").is_none());
        assert!(d.release_reading_lock(2).is_err());
        d.release_reading_lock(blocked)?;
        d.prepare_draft_timing("あえう", false)?;
        let notes = &d.timing_draft("あえう").unwrap().notes;
        assert_eq!(notes[0], prior.notes[0]);
        assert_eq!(notes[2], prior.notes[2]);
        let n = &notes[1];
        assert_eq!((n.lo, n.hi, n.vowel, n.level, n.lock), (40, 80, Some(3), 0.37, false));
        assert!(d.undo.is_empty() && d.lyrics.regions.is_empty());
        Ok(())
    }

    #[test]
    fn kana_revision_normalizes_voicing_and_keeps_a_locked_middle_sound() -> Result<()> {
        let mut d = Document::new(crate::scene::blank(), None);
        d.last = 120;
        let before = "あｷﾞｬう";
        d.prepare_draft_timing(before, false)?;
        d.lyrics.draft_sound = 1;
        d.edit_draft_note(Action::LevelPreset(Some(37)))?;
        d.edit_draft_note(Action::Lock)?;
        assert_eq!(d.timing_draft(before).unwrap().notes[1].text, "ギャ");
        let revised = "さかき\u{3099}ゃえ";
        d.prepare_draft_timing(revised, false)?;
        assert_eq!(d.lyrics.draft_sound, 2);
        let note = &d.timing_draft(revised).unwrap().notes[2];
        assert!(note.lock);
        assert_eq!((note.hi - note.lo, note.level, note.vowel), (40, 0.37, Some(0)));
        assert!(d.prepare_draft_timing("さかぴゃえ", false).is_err());
        assert_eq!(d.lyrics.draft_sound, 2);
        assert!(d.timing_draft(revised).unwrap().notes[2].lock);
        assert_eq!(crate::express::sound_key("きﾞゃ"), "ぎゃ");
        assert_eq!(crate::express::sound_key("ﾊﾟｰ"), "ぱー");
        assert!(d.undo.is_empty());
        Ok(())
    }

    #[test]
    fn editing_kana_keeps_the_selected_sound_and_its_opening() -> Result<()> {
        let mut d = Document::new(crate::scene::blank(), None);
        d.start = 0;
        d.last = 120;
        d.prepare_draft_timing("あいう", false)?;
        d.lyrics.draft_sound = 2;
        d.edit_draft_note(Action::LevelPreset(Some(30)))?;
        d.prepare_draft_timing("かあいう", false)?;
        assert_eq!(d.lyrics.draft_sound, 3);
        let notes = &d.timing_draft("かあいう").unwrap().notes;
        assert_eq!(notes[3].text, "う");
        assert!((notes[3].level - 0.30).abs() < 0.001);
        let untouched = notes[..3].to_vec();
        d.edit_draft_note(Action::LevelPreset(Some(75)))?;
        let notes = &d.timing_draft("かあいう").unwrap().notes;
        assert_eq!(&notes[..3], untouched.as_slice());
        assert!((notes[3].level - 0.75).abs() < 0.001);
        d.last = 100;
        d.prepare_draft_timing("あいう", false)?;
        assert_eq!(d.lyrics.draft_sound, 2);
        d.prepare_draft_timing("あい", false)?;
        assert_eq!(d.lyrics.draft_sound, 1);
        assert!(d.undo.is_empty() && d.lyrics.regions.is_empty());
        Ok(())
    }

    #[test]
    fn draft_sound_edits_survive_redistribution_without_keys() -> Result<()> {
        use Action::*;
        let mut d = Document::new(crate::scene::blank(), None);
        d.start = 10;
        d.last = 100;
        let text = "あいう";
        d.prepare_draft_timing(text, false)?;
        d.mark_draft_timing(32)?;
        d.mark_draft_timing(52)?;
        d.lyrics.draft_sound = 1;
        d.edit_draft_note(Vowel(-2))?;
        assert!(d.edit_draft_note(Level(0.05)).is_err());
        d.edit_draft_note(Vowel(3))?;
        d.edit_draft_note(LevelPreset(Some(30)))?;
        d.edit_draft_note(Level(0.05))?;
        d.edit_draft_note(Lock)?;
        assert!(d.edit_draft_note(Vowel(1)).is_err());
        assert!(d.edit_draft_note(LevelPreset(None)).is_err());
        d.prepare_draft_timing(text, true)?;
        let notes = d.draft_lyric_notes(text, &mut 1)?;
        assert_eq!(d.lyrics.draft_sound, 1);
        assert_eq!(
            notes.iter().map(|n| (n.lo, n.hi)).collect::<Vec<_>>(),
            [(10, 45), (45, 65), (65, 100)]
        );
        assert!(notes[1].lock && notes[1].vowel == Some(2));
        assert!((notes[1].level - 0.35).abs() < 1e-6);
        assert!(d.undo.is_empty() && d.lyrics.regions.is_empty());
        Ok(())
    }

    #[test]
    fn zoom_keeps_long_sound_under_pointer() -> Result<()> {
        let mut d = Document::new(crate::scene::blank(), None);
        d.lyrics.wide = true;
        (d.start, d.last) = (0, 100);
        let text = "あいうえ";
        d.prepare_draft_timing(text, false)?;
        let r = d.lyrics.timings.get_mut(&d.actor).unwrap();
        for (n, (lo, hi)) in r.notes.iter_mut().zip([(0, 85), (85, 90), (90, 95), (95, 100)]) {
            (n.lo, n.hi) = (lo, hi);
        }
        d.zoom_sounds(text, 1, 0.75);
        assert_eq!(d.timing_window(d.last_timing().unwrap()), 0..2);
        d.zoom_sounds(text, 1, 0.75);
        assert_eq!(d.timing_window(d.last_timing().unwrap()), 0..1);
        d.zoom_sounds(text, 0, 0.);
        d.zoom_sounds(text, 1, 0.99);
        assert_eq!(d.timing_window(d.last_timing().unwrap()), 2..4);
        Ok(())
    }
    #[test]
    fn draft_history_reverses_the_selected_edges_and_both_ripple_directions() -> Result<()> {
        let mut d = Document::new(crate::scene::blank(), None);
        d.lyrics.wide = true;
        d.start = 20;
        let mut text = String::from("あ、いう");
        let mut gain = 0.85;
        d.set_lyric_spacing(&text, 10)?;
        let mut states = vec![d.last_timing().unwrap().clone()];
        d.lyrics.boundaries = [1, 2].into();
        for (edge, x, width, ripple) in [(1, 40., 400., false), (2, -50., 400., true),
                                         (1, 30., 350., true), (3, 20., 320., false)] {
            d.start_boundary(edge, 0., width, ripple);
            assert!(d.drag_boundary(x * 0.5, false));
            assert!(d.drag_boundary(x, true));
            states.push(d.last_timing().unwrap().clone());
        }
        for r in states[..4].iter().rev() {
            d.swap_draft_edit(&mut text, &mut gain, false);
            assert_eq!(d.timing_draft(&text), Some(r));
        }
        assert_eq!(d.lyrics.boundaries, [1, 2].into());
        for r in &states[1..] {
            d.swap_draft_edit(&mut text, &mut gain, true);
            assert_eq!(d.timing_draft(&text), Some(r));
        }
        assert!(d.undo.is_empty() && d.redo.is_empty());
        Ok(())
    }

    #[test]
    fn phrase_group_moves_keep_span_and_compress_nearest_first() -> Result<()> {
        let mut d = Document::new(crate::scene::blank(), None);
        let text = "あ、いう";
        d.lyrics.wide = true;
        d.start = 20;
        d.set_lyric_spacing(text, 10)?;
        d.lyrics.boundaries = [1, 2].into();
        d.start_boundary(1, 0., 400., false);
        d.drag_boundary(160., false);
        let r = d.timing_draft(text).unwrap();
        assert_eq!(d.timing_span(r, 1), (46, 56));
        assert_eq!(r.notes[1].lo, 30);
        d.drag_boundary(40., true);
        let r = d.timing_draft(text).unwrap();
        assert_eq!((r.notes[1].lo, r.notes[1].hi), (34, 44));
        d.start_boundary(2, 0., 400., true);
        d.drag_boundary(-50., true);
        let r = d.timing_draft(text).unwrap();
        assert_eq!((d.start, d.last), (20, 60));
        assert_eq!((r.notes[1].lo, r.notes[1].hi), (29, 39));
        assert_eq!((r.notes[3].lo, r.notes[3].hi), (52, 60));
        d.lyrics.boundaries.clear();
        d.start_boundary(1, 0., 400., true);
        d.drag_boundary(180., true);
        let r = d.timing_draft(text).unwrap();
        assert_eq!(r.notes.iter().map(|n| n.hi - n.lo).collect::<Vec<_>>(), [27, 1, 4, 8]);
        d.lyrics.draft_sound = 1;
        d.edit_draft_note(Action::Lock)?;
        d.start_boundary(1, 0., 400., false);
        assert!(d.drag_boundary(500., true));
        assert_eq!(d.last_timing().unwrap().notes[0].hi, 57);
        let prior = d.timing_draft(text).unwrap().clone();
        d.zoom_sounds(text, 1, 1.);
        assert_eq!(d.timing_window(&prior), 2..4);
        d.zoom_sounds(text, 0, 0.5);
        assert_eq!(d.timing_window(&prior), 0..4);
        assert_eq!(d.timing_draft(text), Some(&prior));
        d.prepare_draft_timing("、あ、いう", false)?;
        assert_eq!(d.timing_window(d.last_timing().unwrap()), 0..5);
        Ok(())
    }

    #[test]
    fn boundary_drag_is_even_clamped_and_cancelable() -> Result<()> {
        let mut d = Document::new(crate::scene::blank(), None);
        d.start = 10;
        d.last = 100;
        d.prepare_draft_timing("あいう", false)?;
        d.start_boundary(1, 60., 180., false);
        assert!(d.drag_boundary(90., false));
        let r = d.timing_draft("あいう").unwrap();
        assert_eq!(d.timing_span(r, 1), (55, 77));
        assert_eq!(r.notes[1].lo, 40);
        d.cancel_lyric_slider();
        assert_eq!(
            d.timing_span(d.timing_draft("あいう").unwrap(), 1),
            (40, 70)
        );
        d.start_boundary(1, 60., 180., false);
        assert!(d.drag_boundary(400., true));
        let n = d.draft_lyric_notes("あいう", &mut 1)?;
        assert_eq!(
            n.iter().map(|v| (v.lo, v.hi)).collect::<Vec<_>>(),
            [(10, 98), (98, 99), (99, 100)]
        );
        assert!(d.undo.is_empty() && d.lyrics.regions.is_empty());
        Ok(())
    }

    #[test]
    fn locked_tap_feedback_reports_the_applied_boundary_at_playback_speed() -> Result<()> {
        use std::time::Duration;
        let mut d = Document::new(crate::scene::blank(), None);
        (d.start, d.last) = (10, 40);
        d.prepare_draft_timing("あいう", false)?;
        let r = d.lyrics.timings.get_mut(&d.actor).unwrap();
        r.notes[0].lock = true;
        r.notes[0].level = 0.35;
        let elapsed = Duration::from_millis(400);
        d.speed = 0.5;
        let early = tap_frame(&d, 10., elapsed, Some(40));
        assert_eq!(early, 16);
        assert!(d.mark_draft_timing(40).is_err());
        assert_eq!(d.lyrics.draft_sound, 0);
        assert!(!d.mark_draft_timing(early)?);
        assert!(d.tap_feedback(false).contains("20 F"));
        d.speed = 2.;
        let late = tap_frame(&d, 10., elapsed, Some(40));
        assert_eq!(late, 34);
        assert!(d.mark_draft_timing(late)?);
        assert!(d.tap_feedback(true).contains("34 F"));
        let r = d.timing_draft("あいう").unwrap();
        assert_eq!(r.notes[0].level, 0.35);
        assert_eq!((r.notes[1].lo, r.notes[1].hi, r.notes[2].hi), (20, 34, 40));
        d.looped = true;
        let second_pass = Duration::from_millis(600);
        assert_eq!(tap_frame(&d, 10., second_pass, None), 15);
        assert_eq!(tap_frame(&d, 10., second_pass, Some(40)), 40);
        Ok(())
    }

    #[test]
    fn taps_are_drafts_until_commit_and_keep_corrected_times() -> Result<()> {
        let mut s = crate::scene::blank();
        s.actors.push(crate::motion::Actor {
            model: crate::model::Model {
                morphs: ["あ", "い", "う"]
                    .map(|name| crate::model::Morph {
                        name: name.into(),
                        ..Default::default()
                    })
                    .to_vec(),
                ..Default::default()
            },
            motion: Default::default(),
            accessory: vec![],
        });
        let mut d = Document::new(s, None);
        d.start = 16;
        d.last = 90;
        let text = "あいう";
        d.prepare_draft_timing(text, false)?;
        assert!(d.mark_draft_timing(16).is_err());
        assert!(!d.mark_draft_timing(24)?);
        assert!(d.mark_draft_timing(69)?);
        assert!(d.undo.is_empty() && d.lyrics.regions.is_empty());
        assert!(d.scene.actors[0].motion.faces.is_empty());
        d.prepare_draft_timing(text, false)?;
        let notes = d.draft_lyric_notes(text, &mut 0)?;
        assert_eq!(
            notes.iter().map(|n| (n.lo, n.hi)).collect::<Vec<_>>(),
            [(16, 24), (24, 69), (69, 90)]
        );
        let r = Region {
            layer: None, score_timing: false, blends: Default::default(),
            start: 16,
            end: 90,
            text: text.into(),
            actor: 0,
            notes,
            gain: 1.,
            mapping: d.new_lyric_mapping()?,
        };
        place(&mut d, None, r)?;
        assert!(
            d.scene.actors[0].motion.faces["い"]
                .iter()
                .any(|k| k.frame == 26 && k.value > 0.)
        );
        assert!(
            d.scene.actors[0].motion.faces["う"]
                .iter()
                .any(|k| k.frame == 71 && k.value > 0.)
        );
        d.history(false);
        assert!(d.lyrics.regions.is_empty());
        Ok(())
    }
}
