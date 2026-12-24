//! Undo inside the expression timeline is local to a single draft. The
//! scene still gets just one edit when the phrase is placed.
use super::{Document, Note, Region, Store};
use std::collections::VecDeque;
use std::mem::swap;

#[derive(Default)]
pub(super) struct History {
    past: VecDeque<Entry>,
    future: VecDeque<Entry>,
    pub(super) recorded_tap: bool,
}

struct Entry {
    sound: usize,
    edit: Change,
}

pub(super) enum Change {
    Move(super::timing::BoundaryDrag, std::collections::BTreeSet<usize>),
    PauseLength(i32),
    Notes(usize, Vec<Note>),
    // Some(reading) retains the exact input, including outer whitespace.
    Phrase(Box<Region>, Option<String>),
    Mapping(Box<Option<[Option<String>; 5]>>),
    Gain(f32),
}

impl Change {
    fn size(&self) -> usize {
        match self {
            Self::Notes(_, notes) => notes.len(),
            Self::Move(drag, _) => drag.cost(),
            Self::Phrase(r, _) => r.notes.len(),
            _ => 1,
        }
    }
}

impl History {
    fn next_edit(&self, redo: bool) -> Option<&Entry> {
        if redo { self.future.back() } else { self.past.back() }
    }

    pub(super) fn record(&mut self, sound: usize, edit: Change) {
        self.future.clear();
        self.recorded_tap = false;
        Self::push(&mut self.past, Entry { sound, edit });
    }

    fn push(stack: &mut VecDeque<Entry>, entry: Entry) {
        // Bound both short gestures and repeated revisions of very long text.
        stack.push_back(entry);
        let mut notes = stack.iter().map(|e| e.edit.size()).sum::<usize>();
        while stack.len() > 1 && (notes > 100_000 || stack.len() > crate::edit::HISTORY_LIMIT) {
            notes -= stack.pop_front().unwrap().edit.size();
        }
    }

    pub(super) fn record_notes(&mut self, sound: usize, r: &Region, start: usize, old: Vec<Note>) {
        if old != r.notes[start..start + old.len()] {
            self.record(sound, Change::Notes(start, old));
        }
    }
}

impl Store {
    pub(super) fn replace_timing(&mut self, r: Region) {
        let actor = r.actor;
        let old = self.timings.insert(actor, r);
        if !self.wide { return; }
        if let Some(old) = old {
            let new = &self.timings[&actor];
            if old != *new {
                let reading = (old.text != new.text).then(|| old.text.clone());
                self.history.record(self.draft_sound, Change::Phrase(Box::new(old), reading));
            }
        }
    }
}

impl Document {
    pub(super) fn swap_draft_edit(&mut self, text: &mut String, gain: &mut f32, redo: bool) {
        let store = &mut self.lyrics;
        let h = &mut store.history;
        let (from, to) = if redo { (&mut h.future, &mut h.past) } else { (&mut h.past, &mut h.future) };
        let Some(mut entry) = from.pop_back() else { return };
        store.boundaries.clear();
        match &mut entry.edit {
            Change::Move(drag, edges) => {
                let Some(r) = store.timings.get_mut(&self.actor) else {
                    store.history = History::default();
                    return;
                };
                drag.swap(r);
                (self.start, self.last) = (r.start, r.end);
                store.boundaries.clone_from(edges);
            }
            Change::PauseLength(delta) => {
                let Some(r) = store.timings.get_mut(&self.actor).filter(|r| entry.sound < r.notes.len()) else {
                    store.history = History::default();
                    return;
                };
                *delta = -*delta;
                r.stretch_pause(entry.sound, *delta);
                self.last = r.end;
            }
            Change::Notes(start, prior) => {
                let Some(notes) = store.timings.get_mut(&self.actor)
                    .and_then(|r| r.notes.get_mut(*start..*start + prior.len())) else {
                    store.history = History::default();
                    return;
                };
                notes.swap_with_slice(prior);
            }
            Change::Phrase(prior, raw) => {
                let Some(current) = store.timings.get_mut(&self.actor) else {
                    store.history = History::default();
                    return;
                };
                // Model slots can change while a tab is inactive.
                prior.actor = self.actor;
                swap(current, prior.as_mut());
                (self.start, self.last) = (current.start, current.end);
                if let Some(raw) = raw { swap(text, raw); }
            }
            Change::Mapping(prior) => {
                let current = store.draft_mappings.remove(&self.actor);
                if let Some(values) = prior.take() { store.draft_mappings.insert(self.actor, values); }
                **prior = current;
            }
            Change::Gain(prior) => swap(gain, prior),
        }
        if let Some(r) = store.timings.get(&self.actor) {
            store.draft_sound = entry.sound.min(r.notes.len().saturating_sub(1));
            if let Some(first) = store.view_first
                && !(first..first + store.view_notes.unwrap_or(14)).contains(&store.draft_sound)
            {
                store.view_first = None;
            }
        }
        History::push(to, entry);
        h.recorded_tap = false;
        store.pending = None;
        store.close_picker();
        self.cancel_lyric_slider();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lip::{Action, Field};

    #[test]
    fn draft_history_tracks_time_edits_without_copying_unrelated_sounds() -> anyhow::Result<()> {
        let mut d = Document::new(crate::scene::blank(), None);
        d.lyrics.wide = true;
        let mut text = "あいうえお".repeat(400);
        let mut gain = 0.85;
        d.start = 0;
        d.set_lyric_spacing(&text, 6)?;
        d.lyrics.draft_sound = 1000;
        let original = d.last_timing().unwrap().clone();
        d.set_lyric_duration(&text, 7)?;
        d.set_lyric_number(Field::Begin, 6001.)?;
        d.edit_draft_note(Action::LevelPreset(Some(42)))?;
        d.edit_draft_note(Action::Lock)?;
        assert!(d.edit_draft_note(Action::LevelPreset(Some(75))).is_err());
        let h = &d.lyrics.history;
        assert_eq!(h.past.iter().map(|e| e.edit.size()).collect::<Vec<_>>(), [3, 2, 1, 1]);
        let last = d.last_timing().unwrap().clone();
        d.lyrics.view_first = Some(0);
        for _ in 0..4 { d.swap_draft_edit(&mut text, &mut gain, false); }
        assert!(d.timing_window(&original).contains(&1000));
        assert_eq!(d.timing_draft(&text), Some(&original));
        for _ in 0..4 { d.swap_draft_edit(&mut text, &mut gain, true); }
        assert_eq!(d.timing_draft(&text), Some(&last));
        d.set_lyric_spacing(&text, 8)?;
        d.swap_draft_edit(&mut text, &mut gain, false);
        assert_eq!(d.timing_draft(&text), Some(&last));
        assert_eq!((d.start, d.last), (0, 12_000));
        assert!(d.undo.is_empty() && d.redo.is_empty());
        Ok(())
    }

    #[test]
    fn draft_history_groups_a_tap_take_and_bounds_the_stack() -> anyhow::Result<()> {
        let mut d = Document::new(crate::scene::blank(), None);
        d.lyrics.wide = true;
        let mut text = String::from("あいうえ");
        let mut gain = 0.85;
        d.start = 0;
        d.set_lyric_spacing(&text, 10)?;
        let original = d.last_timing().unwrap().clone();
        d.start_tap_pass(4)?;
        d.mark_draft_timing(12)?;
        d.mark_draft_timing(25)?;
        let after = d.last_timing().unwrap().clone();
        assert_eq!(d.lyrics.history.past.len(), 1);
        d.swap_draft_edit(&mut text, &mut gain, false);
        assert_eq!(d.timing_draft(&text), Some(&original));
        d.swap_draft_edit(&mut text, &mut gain, true);
        assert_eq!(d.timing_draft(&text), Some(&after));
        for _ in 0..110 { d.edit_draft_note(Action::Lock)?; }
        assert_eq!(d.lyrics.history.past.len(), crate::edit::HISTORY_LIMIT);
        Ok(())
    }
}
