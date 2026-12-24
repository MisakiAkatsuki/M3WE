//! Completed sound edits update a project-owned region. Invalid and in-progress
//! input stays in the editor until it can safely replace the same source.
use super::Region;

// Stash a draft on its document and actor when another editor needs the
// playback range. Never let its timing leak into another scene or a save.
#[derive(Default)]
pub(crate) struct Paused {
    history: super::history::History,
    pub(crate) source: Option<Region>,
    panel_text: String,
    panel_range: Option<(usize, u32, u32)>,
    draft: Option<Region>,
    selected: usize,
    page: Option<usize>,
    zoom: Option<usize>,
    pub(crate) text: String,
    gain: f32,
    spacing: Option<u32>,
    pub(crate) bounds: (u32, u32),
    mapping: Option<[Option<String>; 5]>,
    // While paused the contents are immutable, even if the actor is renumbered.
    modified: std::sync::OnceLock<bool>,
    source_slot: Option<usize>,
    resume_over: Option<usize>,
}

impl super::Store {
    pub(super) fn detach_paused_phrases(&mut self, removed: usize) {
        // Called before retaining regions. Both model slots and region indices
        // in a paused session refer to the old order.
        let mut next = 0;
        let slots: Vec<_> = self.regions.iter().map(|r| {
            (r.actor != removed).then(|| { next += 1; next - 1 })
        }).collect();
        let slot = |i: usize| slots.get(i).copied().flatten();
        let range = |(i, a, b)| slot(i).map(|n| (n, a, b));
        self.phrase_views.clear();
        self.range = self.range.and_then(range);
        self.reading_owner = self.reading_owner.and_then(|(actor, i)| {
            (actor != removed).then_some((actor - usize::from(actor > removed), slot(i)?))
        });
        self.paused = std::mem::take(&mut self.paused).into_iter()
            .filter(|(actor, _)| *actor != removed)
            .map(|(actor, mut drafts)| {
                let actor = actor - usize::from(actor > removed);
                for p in &mut drafts {
                    if let Some(r) = &mut p.source { r.actor = actor; }
                    if let Some(r) = &mut p.draft { r.actor = actor; }
                    p.panel_range = p.panel_range.and_then(range);
                    p.source_slot = p.source_slot.and_then(slot);
                    p.resume_over = p.resume_over.and_then(slot);
                }
                (actor, drafts)
            }).collect();
    }
}

// Slots can be reused after a clip edit. Only recall the cursor when
// the model, reading and timing still identify the same phrase.
pub(super) struct PhraseView {
    identity: u64,
    position: SoundView,
}

struct SoundView {
    selected: usize,
    first: Option<usize>,
    zoom: Option<usize>,
}
