//! Editable pronunciation regions. The motion stays usable as ordinary VMD keys.
use crate::{edit::Document, express, motion::FaceKey};
use anyhow::{Context as _, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::Path, sync::Arc};

#[path = "mouth_map.rs"]
pub(crate) mod mouth;
#[path = "lip_timing.rs"]
mod timing;
#[path = "dialogue.rs"]
pub(crate) mod studio;
#[path = "voicevox.rs"]
pub(crate) mod voicevox;
#[path = "lip_history.rs"]
mod history;
#[path = "lip_overlap.rs"]
pub(crate) mod overlap;
#[path = "mouth_contour.rs"]
mod contour;
pub(crate) use contour::Join;

const VOWELS: [&str; 5] = ["あ", "い", "う", "え", "お"];
const OPEN: [f32; 5] = [0.8, 0.55, 0.4, 0.7, 0.65];

/// Stored phrase and sound ranges are half-open. Show the last included frame
/// in text, just like the End field. Drag handles still sit on the boundaries.
pub(crate) fn frame_span(start: u32, end: u32) -> String {
    format!("{start} – {} F", end.saturating_sub(1).max(start))
}

fn opening_error(en: bool) -> &'static str {
    if en { "Enter a whole number from 0 to 100 for the mouth opening percentage." }
    else { "口の開きは 0～100% の範囲で整数を入力してください。" }
}

pub(crate) fn parse_opening(text: &str, en: bool) -> Result<u8> {
    crate::studio::frame_in_range(text, 100, en).map(|n| n as u8)
        .map_err(|_| anyhow::Error::msg(opening_error(en)))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScoreOrigin {
    Song,
    FirstNote,
}

impl ScoreOrigin {
    fn shift(self, first: u32, anchor: i64) -> i64 {
        match self {
            Self::Song => anchor,
            Self::FirstNote => anchor - i64::from(first),
        }
    }

    /// Preview the onset and release without allocating a second set of keys.
    pub(crate) fn note_range(self, part: &crate::vsq::Part, anchor: i64) -> Option<(i64, i64)> {
        let first = part.notes.first()?.start;
        let last = part.notes.last()?.start;
        let shift = self.shift(first, anchor);
        // As in place_score, only the first note per quantized onset is kept.
        let end = part.notes[part.notes.partition_point(|n| n.start < last)].end;
        Some((i64::from(first) + shift, i64::from(end) + shift))
    }
}

fn place_score(part: &crate::vsq::Part, frame: i64, origin: ScoreOrigin) -> Result<Vec<Note>> {
    let first = part.notes.first().context("ノートがありません")?;
    let shift = origin.shift(first.start, frame);
    // Shift the already quantized endpoints by the same amount, preserving
    // both the note lengths and any rests even across tempo changes.
    let place = |f: u32| {
        u32::try_from(shift + i64::from(f))
            .ok()
            .filter(|&at| at <= 1_000_000)
            .context("音符がシーンの範囲外です。開始位置を確認してください")
    };
    let mut notes: Vec<Note> = Vec::with_capacity(part.notes.len());
    for v in &part.notes {
        let (lo, hi) = (place(v.start)?, place(v.end)?);
        ensure!(lo < hi, "歌唱データの音符の長さを確認してください");
        if let Some(prev) = notes.last_mut() {
            if prev.lo == lo {
                continue;
            }
            prev.hi = prev.hi.min(lo);
        }
        notes.push(Note {
            shape: None, parts: Vec::new(), close: None, join: Default::default(), overlap: Default::default(), ease: [0; 2],
            text: v.lyric.clone(),
            lo,
            hi,
            vowel: v.vowel,
            // The VSQ volume is the peak specified by the user. Kana phrases
            // continue to use the individual vowel defaults.
            level: v.vowel.map_or(0., |i| if part.talk.is_some() { OPEN[i] } else { 1. }),
            lock: false,
        });
    }
    Ok(notes)
}

/// A single sound auditioned at its peak, independent of the timeline frame.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Audition {
    pub syllable: String,
    pub morph: String,
    pub(crate) parts: mouth::Blend,
    pub weight: f32,
    pub vowel: Option<usize>,
}
#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
pub struct Note {
    pub text: String,
    pub lo: u32,
    pub hi: u32,
    pub vowel: Option<usize>,
    /// An explicit model morph supersedes the kana assignment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shape: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) parts: mouth::Blend,
    /// Release start as a percentage of the interval from peak to last held frame.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub close: Option<u8>,
    #[serde(default, skip_serializing_if = "linear_pair")]
    pub ease: [u8; 2],
    /// Shape of the transition from the preceding sound. Old files keep their original envelope.
    #[serde(default, skip_serializing_if = "Join::legacy")]
    pub(crate) join: Join,
    /// Extra attack and release frames per assigned morph. The sound itself never moves.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) overlap: BTreeMap<String, [u32; 2]>,
    pub level: f32,
    pub lock: bool,
}
#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
pub struct Region {
    /// None marks legacy phrases written directly to the motion.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<bool>,
    /// Older projects and kana input use the in-note attack.
    #[serde(default)]
    pub score_timing: bool,
    pub actor: usize,
    pub start: u32,
    pub end: u32,
    pub text: String,
    pub gain: f32,
    pub notes: Vec<Note>,
    pub mapping: [String; 5],
    #[serde(default, skip_serializing_if = "mouth::empty")]
    pub(crate) blends: mouth::Mixes,
}
fn linear_pair(pair: &[u8; 2]) -> bool { *pair == [0; 2] }

pub(crate) fn ease_weight(kind: u8, t: f32) -> f32 {
    let tools = &crate::ui::ease_library::CURVE_TOOLS;
    crate::scene::ease(tools.get(kind as usize).unwrap_or(&tools[0]).shape, t)
}

impl Note {
    pub(crate) fn morph<'a>(&'a self, mapping: &'a [String; 5]) -> Option<&'a String> {
        self.shape.as_ref().or_else(|| self.vowel.and_then(|v| mapping.get(v)))
    }
    pub(crate) fn is_open(&self) -> bool { self.shape.is_some() || self.vowel.is_some() }
    pub(crate) fn release(peak: u32, hi: u32, close: Option<u8>) -> u32 {
        let Some(pct) = close else { return hi.saturating_sub(2).max(peak) };
        peak + (hi.saturating_sub(peak + 1) * u32::from(pct.min(100)) + 50) / 100
    }
}
#[path = "lyric_layers.rs"]
mod layers;
pub(crate) use layers::{Layer, refresh_layers};
#[path = "lyric_session.rs"]
pub(crate) mod session;
#[path = "lyric_preview.rs"]
mod preview;

// The detailed waveform keeps its original time axis until the user lets go.
// A drag on the upper track instead previews the newly selected span below.
#[derive(Clone, Copy)]
pub(crate) enum TrackSelection {
    Track((u32, u32)),
    Wave((u32, u32)),
}

#[derive(Default)]
pub struct Store {
    pub(crate) ease_default: [u8; 2],
    pub(crate) split_mouth: bool,
    overlap_drag: Option<overlap::Drag>,
    history: history::History,
    pub(crate) mixing: bool,
    pub(crate) paused: BTreeMap<usize, Vec<session::Paused>>,
    // UI state only. A placed dialogue track is never a pending draft.
    phrase_views: BTreeMap<usize, session::PhraseView>,
    // Keys-only registration leaves the reading in the editor for reuse.
    keyed_readings: BTreeMap<usize, u64>,
    pub(crate) wide: bool,
    pub(crate) ripple_pauses: bool,
    pub(crate) view_first: Option<usize>,
    pub(crate) view_notes: Option<usize>,
    pub(crate) boundaries: std::collections::BTreeSet<usize>,
    pub(crate) selected_join: Option<(usize, u32)>,
    pub(crate) track_selection: Option<TrackSelection>,
    pub(crate) track_preview: Option<Region>,
    // Only automatic detection is cached. Manual assignments stay live.
    detected_vowels: Option<DetectedVowels>,
    pub regions: Vec<Region>,
    pub(crate) mouths: BTreeMap<usize, mouth::Profile>,
    pub(crate) mouth_query: String,
    mouth_edits: BTreeMap<u64, mouth::Change>,
    pending: Option<Replacement>,
    edits: BTreeMap<u64, (usize, Option<Region>, Option<Region>)>,
    // Drafts belong to the document and actor, not to any placed phrase.
    // None uses detection; Some("") means the user explicitly chose no morph.
    draft_mappings: BTreeMap<usize, [Option<String>; 5]>,
    pub picker: Option<usize>,
    picker_actor: Option<usize>,
    pub(crate) picker_order: Vec<usize>,
    pub selected: usize,
    pub(crate) draft_sound: usize,
    timings: BTreeMap<usize, Region>,
    timing_drag: Option<timing::BoundaryDrag>,
    pub active: Option<usize>,
    // Text in the side panel can outlive the selection (e.g. after a
    // clip move). Only carry edits made for the selected actor and phrase.
    pub(crate) reading_owner: Option<(usize, usize)>,
    pub score: Arc<[crate::vsq::Part]>,
    score_job: Option<Arc<()>>,
    score_path: Option<std::path::PathBuf>,
    score_version: u64,
    pub score_offset: i32,
    pub score_keys_only: bool,
    pub track: usize,
    // Edit the endpoints as a pair. They may temporarily cross while the
    // user is typing a later start before changing the end.
    range: Option<(usize, u32, u32)>,
    slider: Option<Slider>,
}
struct Replacement {
    version: u64,
    region: Region,
    count: usize,
    keys_only: bool,
    score: Option<ScoreOrigin>,
}
#[derive(Clone, Copy, PartialEq)]
enum Handle {
    Opening,
    Release,
    Join(u8),
}
#[derive(Clone, Copy)]
struct Slider {
    actor: usize,
    region: Option<usize>,
    note: usize,
    version: u64,
    origin: f32,
    vertical: bool,
    handle: Handle,
    width: f32,
    percent: u8,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    ScoreOffset,
    RegionStart,
    RegionEnd,
    Begin,
    Finish,
    Percent,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Make,
    KeysOnly,
    ConfirmReplace,
    CancelReplace,
    Audition(usize),
    Select(usize),
    Release(Option<u8>),
    Ease([u8; 2]),
    Shape(usize),
    Level(f32),
    LevelPreset(Option<u8>),
    ApplyRange,
    Shift(i32),
    MoveEnd(i32),
    Lock,
    Vowel(i32),
    Bind,
    PickNew(usize),
    BindNew(usize),
    ClearNew(usize),
    ResetNew,
    Load(usize),
    Import(ScoreOrigin),
    ScoreKeysOnly,
    Part(i32),
    AtCursor,
    New,
    Gain(f32),
    Divide,
    Tap,
    Listen,
    TapStart,
    TapMark,
    RedistributeDraft,
    ShowTiming,
}
impl Store {
    pub(crate) fn set_score(&mut self, scores: Vec<crate::vsq::Part>, path:&Path) -> Result<()> {
        ensure!(!scores.is_empty(), "読み込める歌唱トラックがありません");
        self.pending = None;
        self.score_job = None;
        self.score = scores.into();
        self.score_path = Some(path.to_owned());
        self.score_version = self.score_version.wrapping_add(1);
        self.score_offset = 0;
        self.score_keys_only = false;
        self.track = 0;
        Ok(())
    }
    fn close_picker(&mut self) {
        self.picker = None;
        self.picker_actor = None;
        self.picker_order.clear();
    }

    pub(crate) fn detach_actor(&mut self, removed: usize) {
        self.close_picker();
        self.timing_drag = None;
        self.overlap_drag = None;
        self.pending = None;
        self.detach_paused_phrases(removed);
        self.mouths = std::mem::take(&mut self.mouths).into_iter()
            .filter(|(actor, _)| *actor != removed)
            .map(|(actor, profile)| (actor - usize::from(actor > removed), profile)).collect();
        self.keyed_readings = std::mem::take(&mut self.keyed_readings)
            .into_iter()
            .filter(|(actor, _)| *actor != removed)
            .map(|(actor, signature)| (if actor > removed { actor - 1 } else { actor }, signature))
            .collect();
        self.timings = std::mem::take(&mut self.timings)
            .into_values()
            .filter(|region| region.actor != removed)
            .map(|mut region| {
                if region.actor > removed {
                    region.actor -= 1;
                }
                (region.actor, region)
            })
            .collect();
        self.draft_mappings = std::mem::take(&mut self.draft_mappings)
            .into_iter()
            .filter(|(actor, _)| *actor != removed)
            .map(|(actor, slots)| (if actor > removed { actor - 1 } else { actor }, slots))
            .collect();
    }

    pub fn restore(&mut self, version: u64, redo: bool) {
        self.close_picker();
        self.range = None;
        self.slider = None;
        self.overlap_drag = None;
        if let Some(change) = self.mouth_edits.get(&version) {
            change.restore(&mut self.regions, &mut self.mouths, redo);
        }
        if let Some((index, before, after)) = self.edits.get(&version) {
            let (from, to) = if redo { (before, after) } else { (after, before) };
            match (from, to) {
                (None, Some(r)) => {
                    self.phrase_views.retain(|&slot, _| slot < *index);
                    self.regions.insert(*index, r.clone());
                }
                (Some(_), Some(r)) => self.regions[*index] = r.clone(),
                (Some(_), None) => {
                    self.phrase_views.retain(|&slot, _| slot < *index);
                    self.regions.remove(*index);
                }
                _ => return,
            }
            self.active = to.as_ref().map(|_| *index);
            self.selected = self
                .active
                .map_or(0, |i| self.selected.min(self.regions[i].notes.len() - 1));
        }
    }
}
impl Document {
    pub(crate) fn lyric_replacement(&self) -> Option<(usize, bool)> {
        let pending = self.lyrics.pending.as_ref()?;
        (pending.version == self.changed
            && pending.region.actor == self.actor
            && (pending.score.is_some() || self.current_lyrics().is_none()))
        .then_some((pending.count, pending.keys_only))
    }

    #[cfg(test)]
    fn confirm_lyric_write(&mut self, region: &Region, only: bool, confirm: bool) -> Result<bool> {
        self.confirm_phrase(region, only, confirm, &region.curves())
    }

    fn confirm_phrase(
        &mut self,
        region: &Region,
        only: bool,
        confirm: bool,
        channels: &Lanes,
    ) -> Result<bool> {
        let pending = self.lyrics.pending.take();
        for clip in self.clips.iter().filter(|c| c.actor == region.actor) {
            for lane in &clip.lanes {
                if let crate::clips::Lane::Face { name, keys } = lane
                    && let Some(row) = channels.get(name)
                    && let (Some(first), Some(last)) = (keys.first(), keys.last())
                {
                    let (lo, hi) = lane_extent(row);
                    ensure!(
                        clip.start + first.frame > hi || clip.start + last.frame < lo,
                        "「{name}」に別のクリップがあります。先にキーに変換してください"
                    );
                }
            }
        }
        let actor = self
            .scene
            .actors
            .get(region.actor)
            .context("モデルを選択してください")?;
        let count = channels
            .iter()
            .filter_map(|(name, row)| Some((actor.motion.faces.get(name)?, lane_extent(row))))
            .map(|(keys, (lo, hi))| {
                keys.partition_point(|k| k.frame <= hi) - keys.partition_point(|k| k.frame < lo)
            })
            .sum::<usize>();
        if confirm {
            ensure!(
                pending.is_some_and(|p| p.version == self.changed
                    && p.region == *region
                    && p.count == count
                    && p.keys_only == only),
                "読みまたは配置条件が変わりました。登録内容を確認してください"
            );
        } else if count > 0 {
            self.lyrics.pending = Some(Replacement {
                version: self.changed,
                region: region.clone(),
                count,
                keys_only: only,
                score: None,
            });
            return Ok(false);
        }
        Ok(true)
    }

    pub(crate) fn lyric_picker(&self) -> Option<usize> {
        self.lyrics.picker.filter(|&lane| {
            lane < VOWELS.len()
                && self.lyrics.picker_actor == Some(self.actor)
                && self.current_lyrics().is_none()
        })
    }

    pub(crate) fn new_lyric_mapping(&self) -> Result<[String; 5]> {
        self.resolve_lyric_mapping().map(|(names, _)| names)
    }
    pub(crate) fn resolve_lyric_mapping(&self) -> Result<([String; 5], [bool; 5])> {
        let (mut names, mut ambiguous) = vowel_matches(self)?;
        self.apply_mouth_defaults(&mut names, &mut ambiguous);
        if let Some(slots) = self.lyrics.draft_mappings.get(&self.actor) {
            let morphs = &self.scene.actors[self.actor].model.morphs;
            for (i, (name, choice)) in names.iter_mut().zip(slots).enumerate() {
                if let Some(choice) = choice {
                    // Relinking a model can remove a draft's chosen morph.
                    name.clear();
                    ambiguous[i] = false;
                    if !choice.is_empty() && morphs.iter().any(|m| m.name == *choice) {
                        name.push_str(choice);
                    }
                }
            }
        }
        Ok((names, ambiguous))
    }

    fn score_mapping(&self, notes: &[Note]) -> Result<[String; 5]> {
        let (names, ambiguous) = self.resolve_lyric_mapping()?;
        for i in notes.iter().filter_map(|note| note.vowel) {
            ensure!(
                !ambiguous[i],
                "「{}」の候補が複数あります。表情を選ぶか、割り当てを解除してください",
                VOWELS[i]
            );
        }
        Ok(names)
    }

    pub(crate) fn audition(
        &self,
        text: &str,
        notes: &[(String, Option<usize>)],
        gain: f32,
        typed_opening: Option<u8>,
    ) -> Option<Audition> {
        let sound = |n: &Note, mapping: &[String; 5], scale: f32, prior: Option<&Region>| {
            let morph = n.morph(mapping)
                .cloned()
                .unwrap_or_default();
            Audition {
                syllable: n.text.clone(),
                parts: n.blend(&self.mouth_blends(prior, mapping)).clone(),
                weight: if morph.is_empty() {
                    0.
                } else {
                    let slider = self.lyrics.slider
                        .filter(|s| s.handle == Handle::Opening && s.actor == self.actor && s.version == self.version);
                    let opening = typed_opening.or_else(|| slider.map(|s| s.percent))
                        .map_or(n.level, |p| f32::from(p) / 100.);
                    (opening * scale).clamp(0., 1.)
                },
                morph,
                vowel: n.vowel,
            }
        };
        if let Some((_, r)) = self.current_lyrics() {
            let i = self.lyrics.selected.min(r.notes.len().saturating_sub(1));
            return Some(sound(r.notes.get(i)?, &r.mapping, r.gain, Some(r)));
        }
        // Picking a different morph should immediately audition the chosen vowel,
        // even before the lyric has been entered.
        let (text, vowel) = if let Some(v) = self.lyric_picker() {
            (VOWELS[v].to_owned(), Some(v))
        } else if let Some(r) = self.timing_draft(text) {
            let i = self.lyrics.draft_sound.min(r.notes.len().saturating_sub(1));
            return Some(sound(
                r.notes.get(i)?,
                &self.new_lyric_mapping().ok()?,
                gain, r.layer.map(|_| r),
            ));
        } else {
            let i = self.lyrics.draft_sound.min(notes.len().checked_sub(1)?);
            notes[i].clone()
        };
        let n = Note {
            shape: None, parts: Vec::new(), close: None, join: Default::default(), overlap: Default::default(), ease: [0; 2],
            text,
            vowel,
            level: vowel.map_or(0., |v| OPEN[v]),
            lo: 0,
            hi: 0,
            lock: false,
        };
        Some(sound(&n, &self.new_lyric_mapping().ok()?, gain, None))
    }

    fn mapping_for_new_notes(&self, notes: &[Note]) -> Result<[String; 5]> {
        let names = self.new_lyric_mapping()?;
        let missing = VOWELS
            .iter()
            .enumerate()
            .filter_map(|(lane, vowel)| {
                (names[lane].is_empty() && notes.iter().any(|note| note.vowel == Some(lane)))
                    .then_some(*vowel)
            })
            .collect::<Vec<_>>();
        ensure!(
            missing.is_empty(),
            "「{}」に使う表情を割り当ててください",
            missing.join("・")
        );
        Ok(names)
    }

    fn edit_new_lyric_mapping(&mut self, action: Action) -> Result<()> {
        ensure!(
            self.current_lyrics().is_none(),
            "新規の口パク区間を選択してください"
        );
        let model = &self
            .scene
            .actors
            .get(self.actor)
            .context("モデルを選択してください")?
            .model;
        let (lane, value) = match action {
            Action::PickNew(lane) => {
                ensure!(lane < VOWELS.len(), "母音を選択してください");
                if self.lyric_picker() == Some(lane) {
                    self.lyrics.close_picker();
                } else {
                    self.lyrics.picker = Some(lane);
                    self.lyrics.picker_actor = Some(self.actor);
                    // Keep the PMD/PMX index for binding and show the mouth
                    // group first. Build this once for the open picker.
                    let order = &mut self.lyrics.picker_order;
                    order.clear();
                    for mouth in [true, false] {
                        order.extend(
                            model
                                .morphs
                                .iter()
                                .enumerate()
                                .filter_map(|(id, m)| ((m.panel == 3) == mouth).then_some(id)),
                        );
                    }
                }
                return Ok(());
            }
            Action::ResetNew => {
                if let Some(prior) = self.lyrics.draft_mappings.remove(&self.actor)
                    && self.lyrics.wide
                {
                    self.lyrics.history.record(self.lyrics.draft_sound, history::Change::Mapping(Box::new(Some(prior))));
                }
                self.lyrics.close_picker();
                return Ok(());
            }
            Action::ClearNew(lane) => {
                ensure!(lane < VOWELS.len(), "母音を選択してください");
                (lane, String::new())
            }
            Action::BindNew(index) => {
                let lane = self
                    .lyric_picker()
                    .context("割り当てる母音を選択してください")?;
                let morph = model.morphs.get(index).context("表情を選択してください")?;
                ensure!(
                    !morph.name.trim().is_empty(),
                    "名前のない表情は指定できません"
                );
                ensure!(
                    model.morphs.iter().filter(|m| m.name == morph.name).count() == 1,
                    "同名の表情が複数あるため割り当てられません"
                );
                (lane, morph.name.clone())
            }
            _ => anyhow::bail!("母音の割り当て操作を確認してください"),
        };
        if self.lyrics.wide {
            let prior = self.lyrics.draft_mappings.get(&self.actor);
            if prior.and_then(|p| p[lane].as_ref()) != Some(&value) {
                self.lyrics.history.record(self.lyrics.draft_sound, history::Change::Mapping(Box::new(prior.cloned())));
            }
        }
        self.lyrics.draft_mappings.entry(self.actor).or_default()[lane] = Some(value);
        self.lyrics.close_picker();
        Ok(())
    }

    pub(crate) fn expression_view(&self) -> bool {
        self.timeline.mode == crate::sheet::Mode::Expressions
    }

    pub(crate) fn preview_close(&self, index: usize, note: &Note) -> Option<u8> {
        self.lyrics.slider.filter(|s| s.handle == Handle::Release && s.actor == self.actor && s.note == index
            && s.version == self.version).map(|s| s.percent).or(note.close)
    }

    pub(crate) fn dragging_lyric_slider(&self) -> bool {
        self.lyrics.timing_drag.is_some() || self.lyrics.slider.is_some() || self.lyrics.overlap_drag.is_some()
    }

    pub(crate) fn cancel_lyric_slider(&mut self) {
        self.lyrics.timing_drag = None;
        self.lyrics.slider = None;
        self.lyrics.overlap_drag = None;
    }
    pub(crate) fn set_lyric_boundary(
        &mut self,
        region: usize,
        right_note: usize,
        frame: u32,
    ) -> Result<()> {
        let mut r = self.lyric_region(region)?.clone();
        ensure!(
            right_note > 0 && right_note < r.notes.len(),
            "区間の端は移動できません"
        );
        let frame = frame.clamp(r.notes[right_note - 1].lo + 1, r.notes[right_note].hi - 1);
        r.shift_boundary(right_note, frame)?;
        if r != self.lyrics.regions[region] {
            place(self, Some(region), r)?;
        }
        Ok(())
    }
    pub(crate) fn set_lyric_range(&mut self, region: usize, start: u32, end: u32) -> Result<()> {
        let mut r = self.lyric_region(region)?.clone();
        if (r.start, r.end) == (start, end) {
            return Ok(());
        }
        r.retime(start, end)?;
        place(self, Some(region), r)?;
        self.lyrics.range = None;
        Ok(())
    }
    fn lyric_region(&self, region: usize) -> Result<&Region> {
        self.lyrics
            .regions
            .get(region)
            .filter(|r| r.actor == self.actor)
            .context("対象モデルの口パク区間を選択してください")
    }
    fn lyric_range(&self, index: usize, r: &Region) -> (u32, u32) {
        self.lyrics
            .range
            .filter(|(i, _, _)| *i == index)
            .map_or((r.start, r.end), |(_, a, b)| (a, b))
    }
    pub(crate) fn pending_lyric_edit(&self, text: &str) -> bool {
        self.current_lyrics().is_some_and(|(i, r)| {
            (self.lyrics.reading_owner == Some((r.actor, i)) && text.trim() != r.text)
                || self.lyric_range(i, r) != (r.start, r.end)
        })
    }
    fn lyric_note(&self) -> Option<(Option<usize>, &Region, usize)> {
        let (region, r, i) = if let Some((id, r)) = self.current_lyrics() {
            (Some(id), r, self.lyrics.selected)
        } else {
            (
                None,
                self.lyrics.timings.get(&self.actor)?,
                self.lyrics.draft_sound,
            )
        };
        Some((region, r, i.min(r.notes.len().checked_sub(1)?)))
    }
    pub(crate) fn lyric_value(&self, field: Field) -> f32 {
        if field == Field::ScoreOffset {
            return self.lyrics.score_offset as f32;
        }
        let Some((i, r, j)) = self.lyric_note() else {
            return 0.;
        };
        let n = &r.notes[j];
        match field {
            Field::ScoreOffset => unreachable!(),
            Field::RegionStart => i.map_or(r.start, |id| self.lyric_range(id, r).0) as f32,
            Field::RegionEnd => i.map_or(r.end, |id| self.lyric_range(id, r).1) as f32,
            Field::Begin if i.is_none() => self.timing_span(r, j).0 as f32,
            Field::Finish if i.is_none() => self.timing_span(r, j).1 as f32,
            Field::Begin => n.lo as f32,
            Field::Finish => n.hi as f32,
            Field::Percent => self
                .lyrics
                .slider
                .filter(|s| {
                    s.actor == self.actor
                        && s.region == i
                        && s.handle == Handle::Opening && s.note == j
                        && s.version == self.version
                })
                .map_or_else(
                    || {
                        if n.is_open() {
                            (n.level * 100.).round()
                        } else {
                            0.
                        }
                    },
                    |s| s.percent as f32,
                ),
        }
    }
    pub(crate) fn set_lyric_number(&mut self, field: Field, value: f32) -> Result<()> {
        if field == Field::Percent {
            ensure!((0. ..=100.).contains(&value) && value.fract() == 0., "{}", opening_error(self.english_ui));
        }
        ensure!(
            value.is_finite() && value.fract() == 0.,
            "整数を指定してください"
        );
        if field == Field::ScoreOffset {
            ensure!(
                value.abs() <= 1_000_000.,
                "歌唱データのずれは ±1,000,000 F 以内です"
            );
            self.lyrics.score_offset = value as i32;
            self.lyrics.pending = None;
            return Ok(());
        }
        let (id, r, j) = self.lyric_note().context("口パク区間を選択してください")?;
        let Some(i) = id else {
            if field == Field::Percent {
                return self
                    .edit_draft_note(Action::LevelPreset(Some(value as u8)));
            }
            ensure!(
                matches!(field, Field::Begin | Field::Finish)
                    && (0.0..=1_000_000.).contains(&value),
                "音の境界を確認してください"
            );
            if field == Field::Finish && r.moves_tail(j, self.moving_pause_tail()) {
                let frames = r.pause_length_to(j, value as u32, self.english_ui)?;
                let text = r.text.clone();
                return self.set_lyric_duration(&text, frames);
            }
            let draft = self
                .lyrics
                .timings
                .get_mut(&self.actor)
                .context("読みを確認してください")?;
            let edge = j + usize::from(field == Field::Finish);
            let start = edge.saturating_sub(1);
            let old = self.lyrics.wide.then(|| draft.notes[start..(edge + 1).min(draft.notes.len())].to_vec());
            draft.shift_boundary(edge, value as u32)?;
            if let Some(old) = old { self.lyrics.history.record_notes(j, draft, start, old); }
            self.lyrics.pending = None;
            return Ok(());
        };
        if field == Field::Percent {
            let n = &r.notes[j];
            ensure!(!n.lock, "開きを変更するには、この音の固定を解除してください");
            ensure!(n.is_open(), "口を閉じる音は、開きを変更できません");
            let level = value / 100.;
            if n.level == level {
                return Ok(());
            }
            let mut edited = r.clone();
            edited.notes[j].level = level;
            place(self, Some(i), edited)?;
            return Ok(());
        }
        ensure!(
            (0.0..=1_000_000.).contains(&value),
            "0 ～ 1,000,000 F の範囲で指定してください"
        );
        let f = value as u32;
        if matches!(field, Field::RegionStart | Field::RegionEnd) {
            let (a, b) = self.lyric_range(i, r);
            self.lyrics.range = Some(if field == Field::RegionStart {
                (i, f, b)
            } else {
                (i, a, f)
            });
            return Ok(());
        }
        self.set_lyric_boundary(i, j + usize::from(field == Field::Finish), f)
    }
    pub fn current_lyrics(&self) -> Option<(usize, &Region)> {
        self.lyrics.active.and_then(|i| {
            self.lyrics
                .regions
                .get(i)
                .filter(|r| r.actor == self.actor)
                .map(|r| (i, r))
        })
    }
}
pub fn validate(d: &Document) -> Result<()> {
    mouth::validate(d)?;
    for r in &d.lyrics.regions {
        ensure!(
            r.actor < d.scene.actors.len()
                && r.end <= 1_000_000
                && r.end > r.start
                && r.gain.is_finite()
                && !r.notes.is_empty(),
            "口パク範囲が不正です"
        );
        let mut t = r.start;
        for n in &r.notes {
            ensure!(
                n.lo >= t
                    && n.hi <= r.end
                    && n.hi > n.lo
                    && n.vowel.is_none_or(|v| v < 5)
                    && n.close.is_none_or(|p| p <= 100) && n.ease.iter().all(|&k| k < 4)
                    && !matches!(n.join, Join::Fixed(p) if p > 100)
                    && n.overlap.iter().all(|(name, pair)| !name.is_empty() && pair.iter().all(|&f| f <= 1_000_000))
                    && n.shape.as_ref().is_none_or(|s| !s.is_empty())
                    && n.level.is_finite(),
                "発音時刻を確認してください"
            );
            t = n.hi;
        }
    }
    Ok(())
}
pub(crate) fn mapping(d: &Document) -> Result<[String; 5]> {
    vowel_matches(d).map(|(names, _)| names)
}

struct DetectedVowels {
    actor: usize,
    model: usize,
    count: usize,
    version: u64,
    result: ([String; 5], [bool; 5]),
}

impl Document {
    fn cache_detected_vowels(&mut self) {
        self.lyrics.detected_vowels = None;
        let Some(model) = self.scene.actors.get(self.actor).map(|a| &a.model) else {return;};
        if let Ok(result) = vowel_matches(self) {
            self.lyrics.detected_vowels = Some(DetectedVowels {
                actor:self.actor,model:model.morphs.as_ptr() as usize,
                count:model.morphs.len(),version:self.version,result,
            });
        }
    }
}

fn vowel_matches(d: &Document) -> Result<([String; 5], [bool; 5])> {
    let model = &d
        .scene
        .actors
        .get(d.actor)
        .context("モデルを選択してください")?
        .model;
    if d.lyrics.wide
        && let Some(cache) = &d.lyrics.detected_vowels
        && (cache.actor,cache.version,cache.model,cache.count)
            == (d.actor,d.version,model.morphs.as_ptr() as usize,model.morphs.len())
    {
        return Ok(cache.result.clone());
    }
    // Match on the original PMM morph name, but keep the unique editor
    // name for applying a user's explicit assignment.
    let mut matched = [None; 5];
    let mut ambiguous = [false; 5];
    let mut fallback = [None; 5];
    let normalizer = icu_normalizer::ComposingNormalizer::new_nfkc();
    for (index, morph) in model.morphs.iter().enumerate() {
        let raw = model.face_source(index).trim();
        if raw.len() > 6 {
            continue;
        }
        let mut letters = normalizer.normalize_iter(raw.chars());
        let lane = match letters.next() {
            Some('あ' | 'ア' | 'a' | 'A') => 0,
            Some('い' | 'イ' | 'i' | 'I') => 1,
            Some('う' | 'ウ' | 'u' | 'U') => 2,
            Some('え' | 'エ' | 'e' | 'E') => 3,
            Some('お' | 'オ' | 'o' | 'O') => 4,
            _ => continue,
        };
        match letters.next() {
            None => {
                ambiguous[lane] |= matched[lane].replace(&morph.name).is_some();
            }
            Some('ー') if letters.next().is_none() => fallback[lane] = Some(&morph.name),
            _ => {}
        }
    }
    let names = std::array::from_fn(|lane| {
        if ambiguous[lane] {
            String::new()
        } else {
            matched[lane]
                .or(fallback[lane])
                .cloned()
                .unwrap_or_default()
        }
    });
    Ok((names, ambiguous))
}
fn spread(notes: &mut [Note], lo: u32, hi: u32) -> Result<()> {
    let units = |note: &Note| {
        1 + note
            .text
            .chars()
            .filter(|c| "ー-−〜~～".contains(*c))
            .count() as u64
    };
    let total = notes.iter().filter(|n| !n.lock).map(units).sum::<u64>();
    let count = notes.iter().filter(|n| !n.lock).count() as u64;
    let fixed = notes
        .iter()
        .filter(|n| n.lock)
        .map(|n| u64::from(n.hi - n.lo))
        .sum::<u64>();
    ensure!(
        hi >= lo
            && u64::from(hi - lo) >= count + fixed
            && (count > 0 || u64::from(hi - lo) == fixed),
        "一音に 1 F 以上必要です。範囲を広げるか音の固定を解除してください"
    );
    let extra = u64::from(hi - lo) - count - fixed;
    let mut used = 0;
    let mut previous = 0;
    let mut cursor = lo;
    for note in notes {
        let length = if note.lock {
            note.hi - note.lo
        } else {
            used += units(note);
            let bonus = (extra as f64 * used as f64 / total as f64).round_ties_even() as u32;
            let length = 1 + bonus - previous;
            previous = bonus;
            length
        };
        note.lo = cursor;
        cursor += length;
        note.hi = cursor;
    }
    Ok(())
}
pub(crate) fn revision(text: &str, lo: u32, hi: u32, prior: Option<&Region>) -> Result<Vec<Note>> {
    revise_selected([0; 2], text, lo, hi, prior, &mut 0)
}

fn revise_selected(
    ease: [u8; 2],
    text: &str,
    lo: u32,
    hi: u32,
    prior: Option<&Region>,
    selected: &mut usize,
) -> Result<Vec<Note>> {
    if let Some(r) = prior
        && (lo, hi) != (r.start, r.end)
    {
        let mut moved = r.clone();
        if text != r.text {
            // Match corrections before resizing so a new sound can use the
            // extra frames even when every existing sound is locked.
            let same_length = hi.checked_sub(lo) == Some(r.end - r.start);
            let interval = same_length.then_some((r.start, r.end));
            moved.notes = match_notes(ease, text, interval, prior, selected)?;
        }
        moved.retime(lo, hi)?;
        return Ok(moved.notes);
    }
    match_notes(ease, text, Some((lo, hi)), prior, selected)
}

#[derive(Debug)]
pub(crate) struct LockedSound {
    pub index: usize,
    label: String,
}

impl std::fmt::Display for LockedSound {
    fn fmt(&self, fmt: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(fmt, "{}音目「{}」の固定を解除してから読みを変更してください", self.index + 1, self.label)
    }
}

impl std::error::Error for LockedSound {}

// A fixed spacing determines the end of the phrase *after* matching restored
// locks and individual levels. It need not fit the previous playback range.
fn match_notes(
    ease: [u8; 2],
    text: &str,
    interval: Option<(u32, u32)>,
    prior: Option<&Region>,
    selected: &mut usize,
) -> Result<Vec<Note>> {
    let (lo, hi) = interval.unwrap_or_default();
    // Existing projects can contain explicitly timed separate long notes,
    // including VSQ syllables. Changing only gain must preserve those notes.
    if let Some(r) =
        prior.filter(|r| r.text == text && interval.is_none_or(|s| s == (r.start, r.end)))
    {
        return Ok(r.notes.clone());
    }
    let mut result: Vec<_> = express::tokenize(text)?
        .into_iter()
        .map(|(text, vowel)| Note {
            shape: None, parts: Vec::new(), close: None,
            join: if prior.is_some_and(|r| r.notes.iter().any(|n| n.join==Join::Auto)) {
                Join::Auto
            } else { Join::Legacy },
            overlap: Default::default(), ease,
            text,
            lo,
            hi,
            vowel,
            level: vowel.map_or(0., |v| OPEN[v]),
            lock: false,
        })
        .collect();
    let Some(prev) = prior else {
        if interval.is_some() {
            spread(&mut result, lo, hi)?;
        }
        return Ok(result);
    };
    let old = &prev.notes;
    let locked = |index: usize| LockedSound {
        index,
        label: if old[index].text.trim().is_empty() { "休み".into() } else { old[index].text.clone() },
    };
    // Compare normalized kana, including old half-width spellings and
    // FrameWeave's 休, while retaining the displayed text of a saved note.
    use crate::express::sound_key as token;
    if result.len() == old.len() {
        for (i, (now, was)) in result.iter_mut().zip(old).enumerate() {
            if token(&now.text) == token(&was.text) {
                *now = was.clone();
                continue;
            }
            if was.lock { return Err(locked(i).into()); }
            now.lo = was.lo;
            now.hi = was.hi;
            now.close = was.close;
            now.join = was.join;
            now.ease = was.ease;
            now.overlap.clone_from(&was.overlap);
            // Follow the new vowel's normal opening when replacing an untouched
            // sound (e.g. い 55% -> え 70%). Keep an explicit level adjustment.
            if let Some(&normal) = was.vowel.and_then(|v| OPEN.get(v))
                && now.vowel.is_some()
                && (was.level - normal).abs() > f32::EPSILON
            {
                now.level = was.level;
            }
        }
        return Ok(result);
    }
    let was_tokens: Vec<_> = old.iter().map(|n| token(&n.text)).collect();
    let prefix = was_tokens
        .iter()
        .zip(&result)
        .take_while(|(a, b)| **a == token(&b.text))
        .count();
    let suffix = was_tokens
        .iter()
        .rev()
        .zip(result.iter().rev())
        .take_while(|(a, b)| **a == token(&b.text))
        .count()
        .min(old.len().min(result.len()) - prefix);
    let end = result.len() - suffix;
    result[..prefix].clone_from_slice(&old[..prefix]);
    result[end..].clone_from_slice(&old[old.len() - suffix..]);

    // Several words may be edited at once. Reserve locked syllables in order
    // before matching repeated kana, so each correction is reused only once.
    let mut free = BTreeMap::<&str, std::collections::VecDeque<usize>>::new();
    // If the text changes on both sides of the active sound, the sound can
    // move even when it belongs to neither the common prefix nor the suffix.
    // Follow the same occurrence whose opening and shape were recovered.
    let active = *selected;
    let mut matched = None;
    let mut candidates = prefix..end;
    for i in prefix..old.len() - suffix {
        let was = &old[i];
        if was.lock {
            let slot = candidates
                .find(|&j| token(&result[j].text) == was_tokens[i])
                .ok_or_else(|| locked(i))?;
            result[slot] = was.clone();
            if i == active {
                matched = Some(slot);
            }
        } else {
            free.entry(was_tokens[i].as_ref())
                .or_default()
                .push_back(i);
        }
    }
    for (slot, now) in result[prefix..end].iter_mut().enumerate() {
        if !now.lock
            && let Some(index) = free
                .get_mut(token(&now.text).as_ref())
                .and_then(|q| q.pop_front())
        {
            *now = old[index].clone();
            if index == active {
                matched = Some(prefix + slot);
            }
        }
    }

    let from_end = old.len().saturating_sub(active);
    if (1..=suffix).contains(&from_end) {
        *selected = result.len() - from_end;
    } else if let Some(slot) = matched {
        *selected = slot;
    }
    if interval.is_none() {
        return Ok(result);
    }
    fit_revision(&mut result, lo, hi, prefix, end)?;
    Ok(result)
}

// Explicit pause insertion already knows the changed range. Re-matching
// identical punctuation by prefix would move the edit past a locked pause.
fn fit_revision(result: &mut [Note], lo: u32, hi: u32, prefix: usize, end: usize) -> Result<()> {
    // Keep both unchanged ends at their current lengths whenever possible.
    // Insertion and deletion can require borrowing time across a locked note.
    let mut left = prefix;
    let mut right = end;
    let mut fixed = 0u64;
    let mut needed = 0u64;
    let include = |n: &Note, fixed: &mut u64, needed: &mut u64| {
        if n.lock {
            *fixed += u64::from(n.hi - n.lo)
        } else {
            *needed += 1
        }
    };
    for n in &result[left..right] {
        include(n, &mut fixed, &mut needed);
    }
    let mut take_right = true;
    loop {
        let a = if left == 0 { lo } else { result[left - 1].hi };
        let b = result.get(right).map_or(hi, |n| n.lo);
        let room = u64::from(b.saturating_sub(a));
        if room >= fixed + needed && (needed > 0 || room == fixed) {
            spread(&mut result[left..right], a, b)?;
            break;
        }
        if right < result.len() && (take_right || left == 0) {
            include(&result[right], &mut fixed, &mut needed);
            right += 1;
            take_right = false;
        } else if left > 0 {
            left -= 1;
            include(&result[left], &mut fixed, &mut needed);
            take_right = true;
        } else {
            anyhow::bail!("固定した音を避けて配置できません。音の固定か範囲を確認してください")
        }
    }
    Ok(())
}
pub(crate) type Lanes = BTreeMap<String, BTreeMap<u32, f32>>;
fn lane_extent(row: &BTreeMap<u32, f32>) -> (u32, u32) {
    (
        *row.first_key_value().unwrap().0,
        *row.last_key_value().unwrap().0,
    )
}

fn arranged_notes(
    ease: [u8; 2],
    text: &str,
    start: u32,
    end: u32,
    prior: Option<&Region>,
    divide: bool,
    selected: &mut usize,
) -> Result<Vec<Note>> {
    ensure!(
        start < end && end <= 1_000_000,
        "開始より後の終了を 1,000,000 F 以内で指定してください"
    );
    if !divide {
        return revise_selected(ease, text, start, end, prior, selected);
    }
    // Match the corrected reading before allocating the range once.
    let mut notes = match_notes(ease, text, None, prior, selected)?;
    spread(&mut notes, start, end)?;
    Ok(notes)
}

impl Region {
    fn arrange_reading(
        &mut self,
        text: String,
        start: u32,
        end: u32,
        divide: bool,
        selected: &mut usize,
    ) -> Result<()> {
        let mut index = *selected;
        let notes = arranged_notes([0; 2], &text, start, end, Some(self), divide, &mut index)?;
        *selected = index.min(notes.len().saturating_sub(1));
        self.text = text;
        self.notes = notes;
        self.start = start;
        self.end = end;
        Ok(())
    }

    fn retime(&mut self, start: u32, end: u32) -> Result<()> {
        ensure!(
            start < end && end <= 1_000_000,
            "開始より後の終了を 1,000,000 F 以内で指定してください"
        );
        if self.end - self.start == end - start {
            // Moving a whole phrase keeps manual boundaries and VSQ rests.
            for n in &mut self.notes {
                n.lo = start + (n.lo - self.start);
                n.hi = start + (n.hi - self.start);
            }
        } else {
            spread(&mut self.notes, start, end)?;
        }
        self.start = start;
        self.end = end;
        Ok(())
    }
    fn transfer_frame(&self, next: &Region, frame: u32) -> u32 {
        if (self.start, self.end) == (next.start, next.end) {
            return frame;
        }
        if self.end - self.start == next.end - next.start {
            return next.start + (frame - self.start);
        }
        let map = |a: u32, b: u32, x: u32, y: u32| {
            x + ((frame - a) as f64 * (y - x) as f64 / (b - a) as f64).round_ties_even() as u32
        };
        if self.notes.len() == next.notes.len() {
            let i = self.notes.partition_point(|n| n.hi <= frame);
            if let Some(old) = self.notes.get(i).filter(|n| n.lo <= frame) {
                let new = &next.notes[i];
                // Peaks and holds have fixed ramps. A hand-edited peak at
                // +2 F must still replace the generated peak after resize.
                let old_peak = old.lo
                    + if self.score_timing {
                        0
                    } else {
                        ((old.hi - old.lo) / 2).min(2)
                    };
                let new_peak = new.lo
                    + if next.score_timing {
                        0
                    } else {
                        ((new.hi - new.lo) / 2).min(2)
                    };
                if frame == old_peak && frame != old.lo {
                    return new_peak;
                }
                if old.hi > old_peak + 2 && frame == old.hi - 2 {
                    return new_peak.max(new.hi.saturating_sub(2));
                }
                return map(old.lo, old.hi, new.lo, new.hi);
            }
        }
        map(self.start, self.end, next.start, next.end)
    }
    fn score_curves(&self) -> Lanes {
        // Coalesce adjacent syllables on the same morph before generating
        // the two-frame attack and release. Never close a sustained vowel.
        let mut groups = BTreeMap::<&str, Vec<(u32, u32, f32, Option<u8>)>>::new();
        for (n, name, weight) in self.weighted_sounds() {
            let spans = groups.entry(name).or_default();
            let level = (self.gain * n.level).clamp(0., 1.) * weight;
            if let Some((_, end, strength, None)) = spans.last_mut()
                && n.close.is_none()
                && n.lo <= *end
                && *strength == level
            {
                *end = (*end).max(n.hi);
            } else {
                spans.push((n.lo, n.hi, level, n.close));
            }
        }
        groups
            .into_iter()
            .map(|(name, spans)| {
                let mut row = BTreeMap::new();
                let mut floor = self.start;
                for (lo, hi, level, close) in spans {
                    row.insert(floor.max(lo.saturating_sub(2)), 0.);
                    row.insert(lo, level);
                    row.insert(Note::release(lo, hi, close), level);
                    row.insert(hi, 0.);
                    floor = hi;
                }
                (name.to_owned(), row)
            })
            .collect()
    }

    pub(crate) fn curves(&self) -> Lanes {
        self.mouth_curves().0
    }
    fn plain_curves(&self) -> Lanes {
        if self.score_timing {
            return self.score_curves();
        }
        let mut out = Lanes::new();
        for (n, name, weight) in self.weighted_sounds() {
            let row = out
                .entry(name.clone())
                .or_insert_with(|| BTreeMap::from([(self.start, 0.), (self.end, 0.)]));
            let level = (self.gain * n.level).clamp(0., 1.) * weight;
            let peak = n.lo + ((n.hi - n.lo) / 2).min(2);
            row.insert(n.lo, 0.);
            row.insert(peak, level);
            row.insert(Note::release(peak, n.hi, n.close), level);
            row.insert(n.hi, 0.);
        }
        out
    }
    pub(crate) fn shift_boundary(&mut self, idx: usize, frame: u32) -> Result<()> {
        ensure!(
            idx > 0 && idx < self.notes.len(),
            "区間の端は移動できません"
        );
        let (a, b) = self.notes.split_at_mut(idx);
        let prev = &mut a[idx - 1];
        let next = &mut b[0];
        ensure!(!prev.lock && !next.lock, "隣接する音が固定されています");
        ensure!(frame > prev.lo && frame < next.hi, "隣の音に重なります");
        prev.hi = frame;
        next.lo = frame;
        Ok(())
    }
    // Keep completed taps intact. In the remaining phrase, a lock preserves
    // duration and expression, so even a locked next sound can follow the tap.
    fn tap_next(&mut self, selected: usize, frame: u32) -> Result<usize> {
        let next = selected + 1;
        ensure!(
            next < self.notes.len(),
            "最後の音は区間の終わりまで続きます"
        );
        let current = &self.notes[selected];
        ensure!(frame > current.lo, "一音に 1 F 以上必要です");
        let frame = if current.lock { current.hi } else { frame };
        spread(&mut self.notes[next..], frame, self.end)?;
        self.notes[selected].hi = frame;
        Ok(next)
    }
}
fn place(d: &mut Document, idx: Option<usize>, r: Region) -> Result<usize> {
    write_phrase(d, idx, r, false)
}
fn write_phrase(d: &mut Document, idx: Option<usize>, r: Region, keys_only: bool) -> Result<usize> {
    let channels = r.curves();
    write_prepared_phrase(d, idx, r, keys_only, channels)
}
fn write_prepared_phrase(
    d: &mut Document,
    idx: Option<usize>,
    r: Region,
    keys_only: bool,
    channels: Lanes,
) -> Result<usize> {
    let view = (d.graph.left, d.graph.span);
    let result = place_inner(d, idx, r, keys_only, channels);
    if d.timeline.mode == crate::sheet::Mode::Clips {
        (d.graph.left, d.graph.span) = view;
    }
    result
}
fn place_inner(
    d: &mut Document,
    idx: Option<usize>,
    r: Region,
    keys_only: bool,
    mut generated: Lanes,
) -> Result<usize> {
    ensure!(
        !keys_only || idx.is_none(),
        "既存の口パクは表情エディターで編集してください"
    );
    ensure!(
        r.actor == d.actor && !r.notes.is_empty(),
        "対象モデルを確認してください"
    );
    if r.layer.is_some() && !keys_only {
        let i = d.set_phrase_layer(idx, Some(r))?;
        d.lyrics.active = Some(i);
        return Ok(0);
    }
    let prev = idx.and_then(|i| d.lyrics.regions.get(i)).cloned();
    if prev.as_ref() == Some(&r) {
        return Ok(0);
    }
    ensure!(
        !d.lyrics
            .regions
            .iter()
            .enumerate()
            .any(|(i, v)| Some(i) != idx
                && v.actor == r.actor
                && v.start < r.end
                && v.end > r.start),
        "既存の口パクと重なります。区間を開いて編集してください"
    );
    // An all-closed reading can be edited before choosing a shape. It must
    // never erase an existing phrase just by replacing its text. Explicitly
    // closing the last open note of the same phrase remains available.
    if generated.is_empty() {
        ensure!(r.notes.iter().all(|n| !n.is_open()), "モデルに対応する母音がありません");
        ensure!(
            prev.as_ref().is_some_and(|old| old.text == r.text),
            if d.english_ui {
                "Choose a vowel shape for at least one sound before placing the phrase."
            } else {
                "配置するには、少なくとも 1 音に「あ・い・う・え・お」のいずれかを割り当ててください。"
            }
        );
    }
    if let Some(i) = idx
        && d.update_lyric_clip(i, &r)?
    {
        return Ok(0);
    }
    let old = prev.as_ref().map(Region::curves).unwrap_or_default();
    let a = &d.scene.actors[d.actor];
    let mut kept = 0;
    let (lo, hi) = prev.as_ref().map_or((r.start, r.end), |p| {
        (p.start.min(r.start), p.end.max(r.end))
    });
    // Merge the old and new spans, retaining unrelated keys in the gap.
    // Only manual edits inside the old phrase travel with a moved phrase.
    if let Some(previous) = &prev {
        let mut shared = Vec::new();
        for (i, other) in d.lyrics.regions.iter().enumerate() {
            if Some(i) != idx && other.actor == r.actor {
                if other.end == previous.start {
                    shared.push(previous.start)
                }
                if other.start == previous.end {
                    shared.push(previous.end)
                }
            }
        }
        for name in old.keys() {
            generated.entry(name.clone()).or_default();
        }
        let empty = BTreeMap::new();
        for (name, next) in &mut generated {
            let mut manual = BTreeMap::<u32, f32>::new();
            let was = old.get(name).unwrap_or(&empty);
            let current = a.motion.faces.get(name).map_or(&[][..], Vec::as_slice);
            for (f, v) in was {
                let mapped = previous.transfer_frame(&r, *f);
                if let Ok(i) = current.binary_search_by_key(f, |k| k.frame) {
                    if (current[i].value - v).abs() > 1e-6 {
                        let prior = manual.insert(mapped, current[i].value);
                        ensure!(
                            prior.is_none_or(|v| v == current[i].value),
                            "手直ししたキーが {mapped} F で重なります。区間を広げてください"
                        );
                        kept += 1;
                    }
                } else {
                    next.remove(&mapped);
                    kept += 1;
                }
            }
            let first = current.partition_point(|k| k.frame < lo);
            for k in current[first..].iter().take_while(|k| k.frame <= hi) {
                if shared.contains(&k.frame) {
                    next.insert(k.frame, k.value);
                }
                if was.contains_key(&k.frame) {
                    continue;
                }
                let moved = !was.is_empty()
                    && (previous.start..=previous.end).contains(&k.frame)
                    && (!previous.score_timing || {
                        let (a, b) = lane_extent(was);
                        (a..=b).contains(&k.frame)
                    });
                let dest = if moved {
                    previous.transfer_frame(&r, k.frame)
                } else {
                    k.frame
                };
                if !moved && !(r.start..=r.end).contains(&dest) {
                    next.insert(dest, k.value);
                    continue;
                }
                let prior = manual.insert(dest, k.value);
                ensure!(
                    prior.is_none_or(|v| v == k.value),
                    "手直ししたキーが {dest} F で重なります。区間を変更してください"
                );
                kept += 1;
            }
            next.extend(manual);
        }
    }
    let lanes: Vec<_> = generated
        .into_iter()
        .map(|(name, values)| {
            (
                name,
                values
                    .into_iter()
                    .map(|(frame, value)| FaceKey { frame, value })
                    .collect(),
            )
        })
        .collect();
    if lanes.is_empty() {
        // The phrase now contains only closures, e.g. lock or duration edits.
        let before = d.snapshot();
        d.extend(hi);
        d.commit(before);
    } else {
        d.write_expressions(lanes, lo, hi, prev.is_none() && r.score_timing)?;
        d.sel.retain(|f| (r.start..=r.end).contains(f));
    }
    if keys_only {
        d.lyrics.active = None;
        return Ok(0);
    }
    let index = idx.unwrap_or(d.lyrics.regions.len());
    if idx.is_some() {
        d.lyrics.regions[index] = r.clone()
    } else {
        d.lyrics.regions.push(r.clone());
    }
    d.lyrics.edits.insert(d.changed, (index, prev, Some(r)));
    d.lyrics.active = Some(index);
    while d.lyrics.edits.len() > crate::edit::HISTORY_LIMIT {
        d.lyrics.edits.pop_first();
    }
    Ok(kept)
}
#[cfg(test)]
mod tests {
    #[test]
    fn frame_span_counts_the_first_and_last_sound_frames() {
        assert_eq!(super::frame_span(0, 1), "0 – 0 F");
        assert_eq!(super::frame_span(12, 72), "12 – 71 F");
        assert_eq!(super::frame_span(32, 52), "32 – 51 F");
    }

    use super::*;

    #[test]
    fn vsq_normalizes_vowel_names_and_waits_for_ambiguous_mapping() -> Result<()> {
        let mut scene = crate::scene::blank();
        let mut model = crate::model::Model::default();
        model.morphs = ["あ", "Ａ", "ｲ", "ウ", " e ", "Ｏ"]
            .map(|name| crate::model::Morph {
                name: name.to_string(),
                ..Default::default()
            })
            .to_vec();
        scene.actors.push(crate::motion::Actor {
            model,
            motion: Default::default(),
            accessory: vec![],
        });
        let mut d = Document::new(scene, None);
        let notes = revision("あ", 0, 12, None)?;
        assert!(d.score_mapping(&notes).is_err());
        assert_eq!(d.new_lyric_mapping()?, ["", "ｲ", "ウ", " e ", "Ｏ"]);
        d.edit_new_lyric_mapping(Action::PickNew(0))?;
        d.edit_new_lyric_mapping(Action::BindNew(1))?;
        assert_eq!(d.score_mapping(&notes)?[0], "Ａ");
        d.edit_new_lyric_mapping(Action::ClearNew(0))?;
        assert!(d.score_mapping(&notes)?[0].is_empty());
        Ok(())
    }

    #[test]
    fn vsq_places_first_note_or_song_at_playhead_without_changing_rests() -> Result<()> {
        let note = |start, end| crate::vsq::Note {
            start,
            end,
            lyric: "あ".into(),
            vowel: Some(0),
        };
        let part = crate::vsq::Part {
            name: "main".into(),
            talk: None,
            notes: vec![note(60, 75), note(91, 108)],
        };
        let span = |notes: Vec<Note>| notes.into_iter().map(|n| (n.lo, n.hi)).collect::<Vec<_>>();
        assert_eq!(
            span(place_score(&part, 12, ScoreOrigin::Song)?),
            [(72, 87), (103, 120)]
        );
        assert_eq!(
            span(place_score(&part, 12, ScoreOrigin::FirstNote)?),
            [(12, 27), (43, 60)]
        );
        assert_eq!(place_score(&part, 0, ScoreOrigin::FirstNote)?[0].lo, 0);
        assert_eq!(place_score(&part, -60, ScoreOrigin::Song)?[0].lo, 0);
        assert!(place_score(&part, -61, ScoreOrigin::Song).is_err());
        assert_eq!(ScoreOrigin::Song.note_range(&part, -60), Some((0, 48)));
        assert_eq!(ScoreOrigin::FirstNote.note_range(&part, 9), Some((9, 57)));
        assert!(place_score(&part, 999_952, ScoreOrigin::FirstNote).is_ok());
        assert!(place_score(&part, 999_953, ScoreOrigin::FirstNote).is_err());
        assert_eq!(part.notes[0].start, 60);
        Ok(())
    }

    #[test]
    fn vsq_attacks_on_beat_joins_vowels_and_overwrites_only_each_lane_span() -> Result<()> {
        let mut scene = crate::scene::blank();
        let mut actor = crate::motion::Actor {
            model: crate::model::Model {
                morphs: ["あ", "い"]
                    .map(|name| crate::model::Morph {
                        name: name.into(),
                        ..Default::default()
                    })
                    .to_vec(),
                ..Default::default()
            },
            motion: Default::default(),
            accessory: vec![],
        };
        let key = |frame| FaceKey { frame, value: 0.23 };
        actor
            .motion
            .faces
            .insert("あ".into(), vec![key(58), key(95)]);
        actor
            .motion
            .faces
            .insert("い".into(), vec![key(61), key(100)]);
        let before = actor.motion.faces.clone();
        scene.actors.push(actor);
        let mut d = Document::new(scene, None);
        let note = |start, end, vowel: usize| crate::vsq::Note {
            start,
            end,
            lyric: VOWELS[vowel].into(),
            vowel: Some(vowel),
        };
        let part = crate::vsq::Part {
            name: "lead".into(),
            talk: None,
            notes: vec![note(60, 66, 0), note(66, 75, 0), note(90, 101, 1)],
        };
        let r = Region {
            layer: None, score_timing: true, blends: Default::default(),
            actor: 0,
            start: 58,
            end: 101,
            text: "ああい".into(),
            gain: 0.85,
            notes: place_score(&part, 0, ScoreOrigin::Song)?,
            mapping: d.new_lyric_mapping()?,
        };
        let restored: Region = serde_json::from_str(&serde_json::to_string(&r)?)?;
        assert_eq!(restored, r);
        let rows = restored.curves();
        assert_eq!(
            rows["あ"],
            BTreeMap::from([(58, 0.), (60, 0.85), (73, 0.85), (75, 0.)])
        );
        assert_eq!(
            rows["い"],
            BTreeMap::from([(88, 0.), (90, 0.85), (99, 0.85), (101, 0.)])
        );
        assert!(!d.confirm_lyric_write(&r, false, false)?);
        assert_eq!(d.lyric_replacement(), Some((2, false)));
        assert!(d.confirm_lyric_write(&r, false, true)?);
        write_phrase(&mut d, None, r, false)?;
        let tracks = &d.scene.actors[0].motion.faces;
        assert_eq!(tracks["あ"].last(), Some(&key(95)));
        assert_eq!(tracks["い"].first(), Some(&key(61)));
        d.history(false);
        assert_eq!(d.scene.actors[0].motion.faces, before);
        Ok(())
    }

    #[test]
    fn lyric_keys_only_preserves_blinks_and_checks_before_overwrite() -> Result<()> {
        let mut scene = crate::scene::blank();
        let mut actor = crate::motion::Actor {
            model: crate::model::Model {
                morphs: ["あ", "まばたき"]
                    .map(|name| crate::model::Morph {
                        name: name.into(),
                        ..Default::default()
                    })
                    .to_vec(),
                ..Default::default()
            },
            motion: Default::default(),
            accessory: vec![],
        };
        let key = |frame| FaceKey { frame, value: 0.23 };
        actor
            .motion
            .faces
            .insert("あ".into(), vec![key(5), key(12), key(31)]);
        actor.motion.faces.insert("まばたき".into(), vec![key(15)]);
        scene.actors.push(actor);
        let mut d = Document::new(scene, None);
        let r = Region {
            layer: None, score_timing: false, blends: Default::default(),
            actor: 0,
            start: 10,
            end: 30,
            text: "あ".into(),
            gain: 0.5,
            mapping: d.new_lyric_mapping()?,
            notes: revision("あ", 10, 30, None)?,
        };
        assert!(!d.confirm_lyric_write(&r, true, false)?);
        assert_eq!(d.lyric_replacement(), Some((1, true)));
        assert!(d.undo.is_empty());
        assert_eq!(d.scene.actors[0].motion.faces["あ"][1], key(12));
        let mut modified = r.clone();
        modified.gain = 1.;
        assert!(d.confirm_lyric_write(&modified, true, true).is_err());
        assert!(!d.confirm_lyric_write(&r, true, false)?);
        assert!(d.confirm_lyric_write(&r, true, true)?);
        write_phrase(&mut d, None, r, true)?;
        assert!(d.lyrics.regions.is_empty() && d.lyrics.edits.is_empty() && d.clips.is_empty());
        let faces = &d.scene.actors[0].motion.faces;
        assert_eq!(faces["まばたき"], [key(15)]);
        assert_eq!(faces["あ"].first(), Some(&key(5)));
        assert_eq!(faces["あ"].last(), Some(&key(31)));
        assert!(faces["あ"].contains(&FaceKey {
            frame: 12,
            value: 0.4
        }));
        d.history(false);
        assert_eq!(
            d.scene.actors[0].motion.faces["あ"],
            [key(5), key(12), key(31)]
        );
        d.history(true);
        assert!(d.lyrics.regions.is_empty());
        assert!(d.scene.actors[0].motion.faces["あ"].contains(&FaceKey {
            frame: 12,
            value: 0.4
        }));
        Ok(())
    }
    #[test]
    fn new_lyric_vowels_bind_before_placement_and_stay_with_the_actor() -> Result<()> {
        use Action::*;
        let mut scene = crate::scene::blank();
        for names in [["広く", "細く"], ["あ", "細く"]] {
            scene.actors.push(crate::motion::Actor {
                model: crate::model::Model {
                    morphs: names
                        .into_iter()
                        .map(|name| crate::model::Morph {
                            name: name.into(),
                            ..Default::default()
                        })
                        .collect(),
                    ..Default::default()
                },
                motion: Default::default(),
                accessory: vec![],
            });
        }
        let mut d = Document::new(scene, None);
        let notes = revision("あい", 10, 30, None)?;
        let before = d.changed;
        assert!(d.new_lyric_mapping()?.iter().all(String::is_empty));
        assert!(
            d.mapping_for_new_notes(&notes)
                .unwrap_err()
                .to_string()
                .contains("「あ・い」")
        );
        d.edit_new_lyric_mapping(PickNew(0))?;
        d.actor = 1;
        assert!(d.lyric_picker().is_none());
        assert!(d.edit_new_lyric_mapping(BindNew(1)).is_err());
        assert_eq!(d.new_lyric_mapping()?[0], "あ");
        d.edit_new_lyric_mapping(ClearNew(0))?;
        assert_eq!(d.new_lyric_mapping()?[0], "");
        d.edit_new_lyric_mapping(ResetNew)?;
        assert_eq!(d.new_lyric_mapping()?[0], "あ");

        d.actor = 0;
        d.edit_new_lyric_mapping(PickNew(0))?;
        d.edit_new_lyric_mapping(BindNew(0))?;
        assert!(
            d.mapping_for_new_notes(&notes)
                .unwrap_err()
                .to_string()
                .contains("「い」")
        );
        d.edit_new_lyric_mapping(PickNew(1))?;
        d.edit_new_lyric_mapping(BindNew(1))?;
        assert!(d.lyric_picker().is_none() && d.undo.is_empty());
        d.lyrics.draft_sound = 1;
        let tokens = express::tokenize("あい")?;
        let sound = d.audition("あい", &tokens, 0.45, None).unwrap();
        assert_eq!(sound.morph, "細く");
        assert_eq!(sound.weight, OPEN[1] * 0.45);
        assert_eq!(d.audition("あい", &tokens, 0.45, Some(80)).unwrap().weight, 0.8 * 0.45);
        let rest = d.audition("あん", &express::tokenize("あん")?, 1., None).unwrap();
        assert_eq!(rest.weight, 0.);
        assert!(rest.morph.is_empty());
        assert!(d.undo.is_empty() && d.scene.actors[0].motion.faces.is_empty());
        assert_eq!(d.changed, before);
        let region = Region {
            layer: None, score_timing: false, blends: Default::default(),
            actor: 0,
            start: 10,
            end: 30,
            text: "あい".into(),
            gain: 1.,
            mapping: d.mapping_for_new_notes(&notes)?,
            notes,
        };
        place(&mut d, None, region.clone())?;
        let sound = d.audition("あい", &tokens, 0.45, None).unwrap();
        assert_eq!(sound.morph, "広く");
        assert_eq!(sound.weight, OPEN[0]);
        let faces = &d.scene.actors[0].motion.faces;
        assert!(faces["広く"].iter().any(|k| k.value > 0.));
        assert!(faces["細く"].iter().any(|k| k.value > 0.));
        assert!(d.edit_new_lyric_mapping(ResetNew).is_err());
        d.actor = 1;
        d.edit_new_lyric_mapping(PickNew(0))?;
        d.edit_new_lyric_mapping(BindNew(1))?;
        assert_eq!(d.new_lyric_mapping()?[0], "細く");
        assert_eq!(d.lyrics.regions, [region.clone()]);
        d.actor = 0;
        d.history(false);
        assert!(d.lyrics.regions.is_empty());
        assert_eq!(d.new_lyric_mapping()?[0], "広く");
        d.history(true);
        assert_eq!(d.lyrics.regions, [region]);
        Ok(())
    }

    #[test]
    fn arrange_reading_applies_kana_and_range_together() -> Result<()> {
        let original = Region {
            layer: None, score_timing: false, blends: Default::default(),
            actor: 0,
            start: 10,
            end: 40,
            text: "あいう".into(),
            gain: 0.8,
            notes: revision("あいう", 10, 40, None)?,
            mapping: VOWELS.map(str::to_string),
        };
        for divide in [false, true] {
            let mut r = original.clone();
            r.notes[1].lock = true;
            r.notes[1].level = 0.3;
            let mut selected = 2;
            let before = r.clone();
            assert!(r.arrange_reading("あえいう".into(), 10, 15, divide, &mut selected).is_err());
            assert!(r == before);
            assert_eq!(selected, 2);
            r.arrange_reading("あえいう".into(), 10, 60, divide, &mut selected)?;
            assert_eq!(r.text, "あえいう");
            assert_eq!((r.start, r.end, r.notes.len(), selected), (10, 60, 4, 3));
            assert_eq!((r.notes[0].lo, r.notes[3].hi), (10, 60));
            assert!(r.notes[2].lock);
            assert_eq!(r.notes[2].hi - r.notes[2].lo, 10);
            assert_eq!((r.gain, r.notes[2].level), (0.8, 0.3));
            assert_eq!(r.mapping, original.mapping);
        }
        Ok(())
    }

    #[test]
    fn closed_reading_allows_shape_assignment_before_placement() -> Result<()> {
        let mut scene = crate::scene::blank();
        let mut model = crate::model::Model::default();
        model.morphs.push(crate::model::Morph { name: "う".into(), ..Default::default() });
        scene.actors.push(crate::motion::Actor {
            model, motion: Default::default(), accessory: vec![],
        });
        let mut d = Document::new(scene, None);
        (d.start, d.last) = (10, 25);
        assert!(express::sounds("ん").is_err());
        assert!(express::tokenize("  ").is_err());
        assert!(express::tokenize("んー").is_err());
        d.prepare_draft_timing("ん", false)?;
        let closed = d.timing_draft("ん").unwrap().clone();
        assert!(closed.curves().is_empty());
        assert!(place(&mut d, None, closed.clone()).is_err());
        assert!(d.lyrics.regions.is_empty());
        d.edit_draft_note(Action::Vowel(-3))?;
        let mut assigned = d.timing_draft("ん").unwrap().clone();
        assigned.mapping[2] = "う".into();
        assert_eq!(assigned.curves()["う"][&12], 0.4);
        assigned.text = "う".into();
        assigned.notes[0].text = "う".into();
        place(&mut d, None, assigned.clone())?;
        let version = d.changed;
        assert!(place(&mut d, Some(0), closed).is_err());
        assert_eq!(d.changed, version);
        assert!(d.lyrics.regions == [assigned]);
        assert!(d.scene.actors[0].motion.faces["う"].iter()
            .any(|k| k.frame == 12 && k.value == 0.4));
        Ok(())
    }

    #[test]
    fn replaced_kana_uses_new_opening_but_keeps_timing_and_edited_amounts() -> Result<()> {
        let mut r = Region {
            layer: None, score_timing: false, blends: Default::default(),
            actor: 0,
            start: 0,
            end: 300,
            text: "あいう".into(),
            gain: 0.85,
            notes: revision("あいう", 0, 300, None)?,
            mapping: VOWELS.map(str::to_string),
        };
        r.shift_boundary(1, 95)?;
        r.shift_boundary(2, 208)?;
        r.notes[0].lock = true;
        r.notes[2].level = 0.33;
        let mut selected = 1;
        let mut edited = r.clone();
        edited.arrange_reading("あえう".into(), 0, 300, false, &mut selected)?;
        assert_eq!(edited.notes[0], r.notes[0]);
        assert_eq!(edited.notes[2], r.notes[2]);
        let sound = &edited.notes[selected];
        assert_eq!((sound.lo, sound.hi, sound.vowel, sound.level), (95, 208, Some(3), 0.70));
        assert!((edited.curves()["え"][&97] - 0.595).abs() < 1e-6);
        assert!(!edited.curves().contains_key("い"));
        r.notes[1].level = 0.37;
        let mut manual = r.clone();
        manual.arrange_reading("あえう".into(), 0, 300, false, &mut selected)?;
        assert_eq!(manual.notes[1].level, 0.37);
        r.notes[1].lock = true;
        assert!(revision("あえう", 0, 300, Some(&r)).is_err());
        Ok(())
    }

    #[test]
    fn wpf_lyric_changes_reuse_locks_levels_and_tail_selection() -> Result<()> {
        let mut region = Region {
            layer: None, score_timing: false, blends: Default::default(),
            actor: 0,
            start: 20,
            end: 80,
            text: "あイイえお".into(),
            gain: 1.,
            notes: revision("あイイえお", 20, 80, None)?,
            mapping: VOWELS.map(str::to_string),
        };
        // FrameWeave keeps the katakana in the saved sound labels.
        region.notes[1].text = "イ".into();
        region.notes[1].lock = true;
        region.notes[1].level = 0.31;
        region.notes[2].level = 0.79;
        region.notes[2].vowel = Some(3);
        let mut selected = 4;
        let edited = revise_selected([0; 2], "かイイイさお", 20, 80, Some(&region), &mut selected)?;
        assert_eq!(selected, 5);
        assert_eq!(edited[5], region.notes[4]);
        assert!(edited[1].lock);
        assert_eq!(edited[1].hi - edited[1].lo, 12);
        assert_eq!(edited[1].level, 0.31);
        assert_eq!((edited[2].level, edited[2].vowel), (0.79, Some(3)));
        assert_eq!(edited[3].level, OPEN[1]);
        assert!(edited.windows(2).all(|w| w[0].hi == w[1].lo));
        assert!(revision("かお", 20, 80, Some(&region)).is_err());
        Ok(())
    }

    #[test]
    fn wpf_lyric_insertion_next_to_locked_rest_keeps_lengths() -> Result<()> {
        let mut r = Region {
            layer: None, score_timing: false, blends: Default::default(),
            actor: 0,
            start: 15,
            end: 55,
            text: "あ いお".into(),
            gain: 1.,
            notes: revision("あ いお", 15, 55, None)?,
            mapping: VOWELS.map(str::to_string),
        };
        r.notes[1].text = "休".into();
        r.notes[1].lock = true;
        r.notes[2].lock = true;
        let notes = revision("あ ういお", 15, 55, Some(&r))?;
        assert_eq!(notes[0], r.notes[0]);
        assert_eq!(notes[1], r.notes[1]);
        assert_eq!((notes[2].lo, notes[2].hi), (35, 40));
        assert!(notes[3].lock);
        assert_eq!((notes[3].lo, notes[3].hi), (40, 50));
        assert_eq!((notes[4].lo, notes[4].hi), (50, 55));
        Ok(())
    }
    #[test]
    fn lyric_fields_link_boundaries_and_move_corrections_in_one_edit() -> Result<()> {
        let mut scene = crate::scene::blank();
        scene.actors.push(crate::motion::Actor {
            model: crate::model::Model {
                morphs: vec![crate::model::Morph {
                    name: "あ".into(),
                    ..Default::default()
                }],
                ..Default::default()
            },
            motion: Default::default(),
            accessory: vec![],
        });
        let mut d = Document::new(scene, None);
        let r = Region {
            layer: None, score_timing: false, blends: Default::default(),
            actor: 0,
            start: 10,
            end: 40,
            text: "あああ".into(),
            gain: 1.,
            notes: revision("あああ", 10, 40, None)?,
            mapping: mapping(&d)?,
        };
        place(&mut d, None, r)?;
        d.lyrics.selected = 1;
        d.set_lyric_number(Field::Begin, 24.)?;
        d.set_lyric_number(Field::Finish, 31.)?;
        d.set_lyric_number(Field::Percent, 37.)?;
        let mut r = d.lyrics.regions[0].clone();
        assert_eq!(
            (r.notes[0].hi, r.notes[2].lo, r.notes[1].level),
            (24, 31, 0.37)
        );
        r.notes[1].lock = true;
        place(&mut d, Some(0), r.clone())?;
        let depth = d.undo.len();
        assert!(d.set_lyric_boundary(0, 1, 25).is_err());
        let row = d.scene.actors[0].motion.faces.get_mut("あ").unwrap();
        row.iter_mut().find(|k| k.frame == 29).unwrap().value = 0.39;
        row.push(FaceKey {
            frame: 65,
            value: 0.1,
        });
        let before = row.clone();
        d.set_lyric_range(0, 90, 120)?;
        assert_eq!(d.undo.len(), depth + 1);
        let moved = &d.lyrics.regions[0].notes[1];
        assert_eq!((moved.lo, moved.hi, moved.level), (104, 111, 0.37));
        let keys = &d.scene.actors[0].motion.faces["あ"];
        assert_eq!(keys.first().unwrap().frame, 65);
        assert!(keys.iter().any(|k| k.frame == 109 && k.value == 0.39));
        d.history(false);
        assert_eq!(d.lyrics.regions[0], r);
        assert_eq!(d.scene.actors[0].motion.faces["あ"], before);
        d.history(true);
        d.set_lyric_range(0, 90, 125)?;
        let resized = &d.lyrics.regions[0].notes;
        assert_eq!(resized[1].hi - resized[1].lo, 7);
        assert_eq!(resized[2].hi, 125);
        assert!(d.set_lyric_range(0, 90, 98).is_err());
        Ok(())
    }
    #[test]
    fn tapping_before_locked_sound_preserves_duration_and_opening() -> Result<()> {
        let text = "あいう";
        let mut r = Region {
            layer: None, score_timing: false, blends: Default::default(),
            actor: 0,
            start: 0,
            end: 30,
            text: text.into(),
            gain: 1.,
            notes: revision(text, 0, 30, None)?,
            mapping: VOWELS.map(str::to_string),
        };
        r.notes[1].lock = true;
        r.notes[1].level = 0.35;
        let before = r.notes.clone();
        assert!(r.tap_next(0, 20).is_err());
        assert_eq!(r.notes, before);
        assert_eq!(r.tap_next(0, 8)?, 1);
        assert_eq!(r.notes.iter().map(|n| (n.lo, n.hi)).collect::<Vec<_>>(),
                   [(0, 8), (8, 18), (18, 30)]);
        assert!(r.notes[1].lock);
        assert_eq!(r.notes[1].level, 0.35);
        assert_eq!(r.tap_next(1, 15)?, 2);
        assert_eq!(r.notes[1].hi, 18);
        Ok(())
    }
    #[test]
    fn studio_lyrics_sustain_and_taps_keep_the_previous_correction() -> Result<()> {
        let text = "あーいうえお";
        let mut region = Region {
            layer: None, score_timing: false, blends: Default::default(),
            actor: 0,
            start: 10,
            end: 45,
            text: text.into(),
            gain: 1.,
            notes: revision(text, 10, 45, None)?,
            mapping: VOWELS.map(str::to_string),
        };
        assert_eq!(region.notes.len(), 5);
        assert_eq!(region.notes[0].text, "あー");
        assert_eq!(region.notes[0].hi, 21);
        assert_eq!(region.curves()["あ"][&19], OPEN[0]);
        region.notes[1].level = 0.25;
        region.notes[4].lock = true;
        let locked = region.notes[4].clone();
        // Deliberately later than the next sound's old end (27 F).
        assert_eq!(region.tap_next(0, 30)?, 1);
        assert_eq!(region.notes[1].lo, 30);
        assert_eq!(region.notes[1].level, 0.25);
        assert_eq!(region.tap_next(1, 31)?, 2);
        assert_eq!(region.notes[1].hi, 31);
        assert_eq!(region.notes[4], locked);
        let saved = region.clone();
        assert!(region.tap_next(2, 39).is_err());
        assert_eq!(region, saved);
        assert_eq!(revision(text, 10, 45, Some(&region))?, region.notes);
        Ok(())
    }
    #[test]
    #[ignore = "local motion scene"]
    fn vocal_note_overlay_history() -> Result<()> {
        let Some(path) = std::env::var_os("M3WE_TEST_SCENE") else {
            return Ok(());
        };
        let mut d = Document::open(Path::new(&path))?;
        let map = mapping(&d)?;
        let text = "いちねん";
        let r = Region {
            layer: None, score_timing: false, blends: Default::default(),
            actor: d.actor,
            start: 10,
            end: 70,
            text: text.into(),
            gain: 1.,
            notes: revision(text, 10, 70, None)?,
            mapping: map,
        };
        let face = r.mapping[1].clone();
        ensure!(!face.is_empty(), "母音いがありません");
        let other = d.scene.actors[d.actor]
            .motion
            .faces
            .get("まばたき")
            .cloned();
        place(&mut d, None, r.clone())?;
        d.choose(crate::track::Target::Face(d.actor, face.clone()));
        d.seek(14);
        d.key(0.27);
        let mut edit = r.clone();
        edit.notes[1].level = 0.72;
        edit.shift_boundary(2, 38)?;
        place(&mut d, Some(0), edit.clone())?;
        assert_eq!(
            d.scene.actors[d.actor].motion.faces[&face]
                .iter()
                .find(|k| k.frame == 14)
                .unwrap()
                .value,
            0.27
        );
        assert_eq!(
            serde_json::to_vec(&other)?,
            serde_json::to_vec(&d.scene.actors[d.actor].motion.faces.get("まばたき"))?
        );
        d.history(false);
        assert_eq!(d.lyrics.regions[0], r);
        d.history(true);
        assert_eq!(d.lyrics.regions[0], edit);
        Ok(())
    }
}
