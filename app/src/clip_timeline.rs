//! Display order is independent of source clip/lane indices. Preserve those
//! indices so one drag of a single row always edits the complete clip.
use super::{Action, Document, FaceKey, Lane, MAX, Region};
use anyhow::{Context as _, Result, ensure};
use std::{collections::BTreeMap, sync::Arc};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Item {
    pub index: usize,
    pub lane: usize,
}

pub(crate) struct Row {
    pub group: &'static str,
    pub name: String,
    pub items: Vec<Item>,
}

// Row order and lane indices do not depend on the playhead or on selection.
// Reuse them for drawing, scrolling and hit testing throughout a revision.
#[derive(Clone, Copy, PartialEq, Eq)]
struct RowKey {
    actor: usize,
    version: u64,
    count: usize,
    english_ui: bool,
    english_names: bool,
}

#[derive(Default)]
pub(crate) struct RowCache(std::sync::Mutex<Option<(RowKey, Arc<[Row]>)>>);

pub(crate) fn rows(d: &Document) -> Arc<[Row]> {
    let key = RowKey {
        actor: d.actor, version: d.version, count: d.clips.len(),
        english_ui: d.english_ui, english_names: d.english_names,
    };
    let mut cache = d.timeline.clip_rows.0.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((known, rows)) = cache.as_ref() && *known == key {
        return rows.clone();
    }
    let rows: Arc<[Row]> = build_rows(d).into();
    *cache = Some((key, rows.clone()));
    rows
}

fn build_rows(d: &Document) -> Vec<Row> {
    let Some(actor) = d.scene.actors.get(d.actor) else {
        return vec![];
    };
    let mut by_name = BTreeMap::new();
    let mut rows = Vec::<(u8, Row)>::new();
    let labels = if d.english_ui {
        ["Eye", "Brow", "Cheek", "Mouth", "Morph", "Bone"]
    } else {
        ["目", "眉", "頬", "口", "表情", "ボーン"]
    };
    for (index, clip) in d.clips.iter().enumerate() {
        if clip.actor != d.actor || clip.lyrics.is_some() {
            continue;
        }
        for (lane, track) in clip.lanes.iter().enumerate() {
            let bone = matches!(track, Lane::Bone { .. });
            let name = track.name();
            let slot = by_name.entry((bone, name)).or_insert_with(|| {
                let kind = if bone {
                    5
                } else if name.contains('頬') {
                    2
                } else {
                    match actor
                        .model
                        .morphs
                        .iter()
                        .find(|m| m.name == name)
                        .map(|m| m.panel)
                    {
                        Some(2) => 0,
                        Some(1) => 1,
                        Some(3) => 3,
                        None if name.contains('眉') || name.contains("困る") => 1,
                        None if name.contains('目')
                            || name.contains("まばたき")
                            || name.contains("ウィンク")
                            || name == "笑い" =>
                        {
                            0
                        }
                        _ => 4,
                    }
                };
                let slot = rows.len();
                rows.push((
                    kind as u8,
                    Row {
                        group: labels[kind],
                        name: d.display_target(&track.target(d.actor)),
                        items: Vec::new(),
                    },
                ));
                slot
            });
            rows[*slot].1.items.push(Item { index, lane });
        }
    }
    rows.sort_by_key(|(kind, _)| *kind);
    rows.into_iter().map(|(_, row)| row).collect()
}

impl Document {
    // Reopen the selected placement only. A different actor's clip or a
    // pending draft must not replace the user's current work.
    fn reopen_clip_for_edit(&mut self) -> Result<bool> {
        self.allow_track_edit()?;
        let clip = self.clip_state.current
            .and_then(|index| self.clips.get(index))
            .filter(|clip| clip.actor == self.actor)
            .context("編集するクリップを選択してください")?;
        ensure!(clip.lyrics.is_none(), "口パクの区間を選択してください");
        ensure!(clip.lanes.get(self.clip_state.selected_lane).is_some(), "クリップの行が見つかりません");
        if !clip.envelope {
            return Ok(false);
        }
        let in_range = (clip.start..=clip.end()).contains(&self.frame);
        self.clip_action_inner(Action::Compose(super::composer::Command::FullPeak))?;
        self.timeline.mode = crate::sheet::Mode::Expressions;
        self.lyrics.mixing = true;
        self.clip_state.audition.lens = super::audition::Lens::Face;
        if in_range {
            self.sync_mix_frame();
        }
        Ok(true)
    }

    fn allow_track_edit(&self) -> Result<()> {
        ensure!(
            self.draft_count() == 0,
            "未登録のポーズを登録するか破棄してください"
        );
        ensure!(
            !self.has_clip_draft(),
            "編集中のクリップを反映するか「戻す」で取り消してください"
        );
        Ok(())
    }
    pub(crate) fn clip_pick_blocker(&self) -> Option<&'static str> {
        if self.draft_count() != 0 {
            return Some(if self.english_ui { "Key or discard pending edits first." }
                else { "未登録の変更を登録または破棄してください" });
        }
        // An untouched library preview can be replaced, just as in the clip list.
        self.clip_switch_hint(self.english_ui)
    }

    // Walk the displayed rows, not the source lane order. Prefer another
    // lane of this placement, then the interval nearest the playhead.
    pub(crate) fn adjacent_clip_track(&self, down: bool) -> Result<(Item, String)> {
        if let Some(reason) = self.clip_pick_blocker() { anyhow::bail!("{reason}"); }
        let tracks = rows(self);
        let current = self.clip_state.current.map(|index| Item {
            index, lane: self.clip_state.selected_lane,
        });
        let (item, row) = current.and_then(|item| {
            tracks.iter().position(|row| row.items.contains(&item)).map(|i| (item, i))
        }).context(if self.english_ui { "Select a clip bar first." } else { "クリップの帯を選択してください。" })?;
        let next = row.checked_add_signed(if down { 1 } else { -1 }).and_then(|i| tracks.get(i));
        let (track, target) = next.and_then(|track| {
            track.items.iter().min_by_key(|candidate| {
                let clip = &self.clips[candidate.index];
                let distance = clip.start.saturating_sub(self.frame).max(self.frame.saturating_sub(clip.end()));
                (candidate.index != item.index, distance, clip.start.abs_diff(self.frame), clip.start)
            }).map(|&target| (track, target))
        }).context(match (self.english_ui, down) {
            (false, true) => "一番下の行です。", (false, false) => "一番上の行です。",
            (true, true) => "Already on the last row.", (true, false) => "Already on the first row.",
        })?;
        let clip = &self.clips[target.index];
        Ok((target, format!("{}    {}    {} – {} F", track.name, clip.name, clip.start, clip.end())))
    }

    pub(crate) fn pick_clip_track(&mut self, item: Item, edit: Option<u32>) -> Result<()> {
        if let Some(reason) = self.clip_pick_blocker() { anyhow::bail!("{reason}"); }
        let clip = self
            .clips
            .get(item.index)
            .filter(|c| c.actor == self.actor)
            .context("対象モデルのクリップを選択してください")?;
        let lane = clip
            .lanes
            .get(item.lane)
            .context("クリップの行が見つかりません")?;
        let selected = edit
            .and_then(|frame| {
                let local = frame.saturating_sub(clip.start);
                (0..lane.len()).min_by_key(|&i| lane.frame(i).unwrap_or_default().abs_diff(local))
            })
            .unwrap_or(0);
        let open = clip.envelope && edit.is_some();
        self.select_clip(item.index)?;
        let s = &mut self.clip_state;
        s.shelf.open = false;
        s.shelf.cancel_preview();
        s.selected_lane = item.lane;
        s.selected_key = selected;
        s.composer.open = open;
        Ok(())
    }
    // Called only at mouse-up. A rejected stretch or target collision does
    // not alter the source keys, clip metadata, or motion history.
    pub(crate) fn retime_clip_track(&mut self, item: Item, start: u32, end: u32) -> Result<()> {
        self.allow_track_edit()?;
        ensure!(
            self.clip_state.current == Some(item.index)
                && self.clip_state.selected_lane == item.lane,
            "クリップの選択が変わりました"
        );
        let clip = self
            .clips
            .get(item.index)
            .filter(|c| c.actor == self.actor)
            .context("クリップが見つかりません")?;
        if (clip.start, clip.end()) == (start, end) {
            return Ok(());
        }
        ensure!(
            start <= end && end <= MAX,
            "クリップの範囲を確認してください"
        );
        let mut next = clip.clone();
        // Resize at zero to allow a leftward stretch near the timeline limit.
        if end - start != next.duration {
            next.reposition(0, next.actor)?;
            next.resize(end - start, self.clip_state.hold_only)?;
        }
        next.reposition(start, next.actor)?;
        if !self.write_clips(
            vec![(item.index, Some(next.clone()))],
            Action::TrackEdit,
            false,
            false,
        )? {
            self.clip_state.draft = Some(next);
        }
        Ok(())
    }
    /// A lyric region backed by a studio clip has a single source of undo.
    /// Updating the bare keys first would silently detach its owning clip.
    pub(crate) fn update_lyric_clip(&mut self, index: usize, next: &Region) -> Result<bool> {
        let old = self
            .lyrics
            .regions
            .get(index)
            .context("口パク区間がありません")?;
        let Some((clip_index, source)) = self
            .clips
            .iter()
            .enumerate()
            .find(|(_, c)| c.lyrics.as_ref() == Some(old))
        else {
            return Ok(false);
        };
        self.allow_track_edit()?;
        ensure!(
            next.actor == self.actor
                && old.actor == next.actor
                && next.end > next.start
                && !next.notes.is_empty()
                && next.end <= MAX,
            "口パクの対象と範囲を確認してください"
        );
        let mut clip = source.clone();
        let changed_duration = clip.duration != next.end - next.start;
        if changed_duration {
            // The speech editor already computed the corrected onset times.
            // Rebuild from those timings rather than rescaling mouth keys.
            let duration = next.end - next.start;
            clip.anchor = ((clip.anchor as u64 * duration as u64 + clip.duration as u64 / 2)
                / u64::from(clip.duration.max(1))) as u32;
            clip.duration = duration;
            clip.start = next.start;
        } else {
            clip.reposition(next.start, next.actor)?;
        }
        clip.set_gain(next.gain);
        if changed_duration || clip.lyrics.as_ref() != Some(next) {
            let mut unscaled = next.clone();
            unscaled.gain = 1.;
            ensure!(
                unscaled.notes.iter().all(|n| n.lo >= next.start
                    && n.hi > n.lo
                    && n.hi <= next.end
                    && n.vowel.is_none_or(|i| i < 5)),
                "口パクの発音時刻を確認してください"
            );
            let lanes = unscaled
                .curves()
                .into_iter()
                .map(|(name, row)| Lane::Face {
                    name,
                    keys: row
                        .into_iter()
                        .map(|(at, value)| FaceKey {
                            frame: at - next.start,
                            value,
                        })
                        .collect(),
                })
                .collect::<Vec<_>>();
            ensure!(!lanes.is_empty(), "発音に対応する表情を確認してください");
            if clip.name == old.text.trim() {
                clip.name = next.text.trim().to_owned();
            }
            clip.text = next.text.clone();
            clip.lyrics = Some(next.clone());
            clip.lanes = lanes;
        }
        let selected = self.lyrics.selected;
        if !self.write_clips(
            vec![(clip_index, Some(clip))],
            Action::TrackEdit,
            false,
            false,
        )? {
            self.clip_state.conflict = None;
            anyhow::bail!("移動先の口パクに既存キーがあります。重ならない位置を指定してください");
        }
        self.lyrics.active = Some(index);
        self.lyrics.selected = selected.min(next.notes.len() - 1);
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        clips::StudioClip,
        lip::Note,
        model::{Model, Morph},
        motion::{Actor, Motion},
    };

    fn sample() -> (Document, StudioClip) {
        let mut model = Model::default();
        model.morphs.push(Morph {
            name: "あ".into(),
            panel: 3,
            ..Default::default()
        });
        let region = Region {
            layer: None, score_timing: false, blends: Default::default(),
            actor: 0,
            start: 10,
            end: 20,
            text: "あ".into(),
            gain: 1.,
            notes: vec![Note {
                shape: None, parts: Vec::new(), close: None, join: Default::default(), overlap: Default::default(), ease: [0; 2],
                text: "あ".into(),
                lo: 10,
                hi: 20,
                vowel: Some(0),
                level: 0.8,
                lock: false,
            }],
            mapping: ["あ", "", "", "", ""].map(str::to_owned),
        };
        let mut motion = Motion::default();
        let keys = region.curves()["あ"]
            .iter()
            .map(|(&frame, &value)| FaceKey { frame, value })
            .collect::<Vec<_>>();
        motion.faces.insert("あ".into(), keys.clone());
        let mut scene = crate::scene::blank();
        scene.actors.push(Actor {
            model,
            motion,
            accessory: vec![],
        });
        let clip = StudioClip {
            layer: None,
            actor: 0,
            name: "歌".into(),
            id: "a".into(),
            link: Some("origin".into()),
            start: 10,
            duration: 10,
            anchor: 2,
            gain: 1.,
            envelope: false,
            text: "あ".into(),
            lanes: vec![Lane::Face {
                name: "あ".into(),
                keys: keys
                    .into_iter()
                    .map(|mut k| {
                        k.frame -= 10;
                        k
                    })
                    .collect(),
            }],
            lyrics: Some(region),
        };
        (Document::new(scene, None), clip)
    }

    #[test]
    fn numeric_lyric_position_keeps_keys_and_moves_notes_together() -> Result<()> {
        use crate::clips::{Action::SetClip, ClipField};
        let (mut d, clip) = sample();
        d.lyrics.regions.push(clip.lyrics.clone().unwrap());
        d.clips.push(clip.clone());
        d.clip_action_inner(Action::Select(0))?;
        d.clip_action_inner(SetClip(ClipField::Position, 107.))?;
        let translated = d.clip_state.draft.clone().unwrap();
        assert_eq!((translated.start, translated.end()), (107, 117));
        assert_eq!(translated.lanes, clip.lanes);
        assert_eq!(translated.link, clip.link);
        assert_eq!(translated.anchor, clip.anchor);
        let region = translated.lyrics.as_ref().unwrap();
        assert_eq!((region.notes[0].lo, region.notes[0].hi), (107, 117));
        for (field, invalid) in [
            (ClipField::Position, 1_000_000.), (ClipField::Position, 2.5),
            (ClipField::Duration, 0.), (ClipField::Duration, -1.),
        ] {
            assert!(d.clip_action_inner(SetClip(field, invalid)).is_err());
            assert_eq!(d.clip_state.draft.as_ref(), Some(&translated));
        }
        d.clip_action_inner(SetClip(ClipField::Duration, 20.))?;
        assert_eq!(d.clips, [clip.clone()]);
        d.clip_action_inner(Action::Edit)?;
        assert_eq!((d.clips[0].start, d.clips[0].end()), (107, 127));
        assert_eq!(d.lyrics.regions[0].notes[0].hi, 127);
        d.history(false);
        assert_eq!(d.lyrics.regions[0].notes[0].hi, 20);
        assert_eq!(d.clips, [clip]);
        Ok(())
    }

    #[test]
    fn clip_rows_reused_on_playback_and_rebuilt_on_edits() {
        let (mut d, mut clip) = sample();
        clip.lyrics = None;
        d.clips.push(clip);
        let first = rows(&d);
        assert_eq!(first[0].group, "口");
        d.seek(18);
        d.clip_state.current = Some(0);
        assert!(Arc::ptr_eq(&first, &rows(&d)));
        d.english_ui = true;
        let translated = rows(&d);
        assert_eq!(translated[0].group, "Mouth");
        assert!(!Arc::ptr_eq(&translated, &first));
        d.english_names = true;
        assert!(!Arc::ptr_eq(&translated, &rows(&d)));
        d.clips[0].lanes.clear();
        d.version += 1;
        assert!(rows(&d).is_empty());
        d.clips[0].lanes.push(Lane::Face { name: "あ".into(), keys: Vec::new() });
        d.version += 1;
        assert_eq!(rows(&d)[0].items[0], Item { index: 0, lane: 0 });
    }

    #[test]
    fn reopen_placed_clip_preserves_position_and_protects_draft() -> Result<()> {
        let (mut d, mut clip) = sample();
        d.timeline.mode = crate::sheet::Mode::Clips;
        d.seek(16);
        clip.lyrics = None;
        clip.envelope = true;
        clip.lanes = vec![Lane::Face {
            name: "あ".into(),
            keys: vec![
                FaceKey { frame: 0, value: 0. },
                FaceKey { frame: 2, value: 0.8 },
                FaceKey { frame: 10, value: 0. },
            ],
        }];
        d.clips.push(clip.clone());
        let item = Item { index: 0, lane: 0 };
        d.pick_clip_track(item, None)?;
        assert!(d.reopen_clip_for_edit()?);
        assert!(d.previewing_expression_mix());
        assert_eq!(d.clip_state.current, Some(0));
        assert_eq!(d.clip_state.preview, Some(6));
        assert_eq!(d.frame, 16);
        assert_eq!(d.clips, [clip]);
        assert!(d.undo.is_empty());
        d.clip_action_inner(Action::Gain(-5))?;
        assert!(d.reopen_clip_for_edit().is_err());
        assert!(d.has_clip_draft());
        d.clips[0].envelope = false;
        d.clip_action_inner(Action::Reset)?;
        assert!(!d.reopen_clip_for_edit()?);
        Ok(())
    }

    #[test]
    fn manual_mouth_adjustment_preserves_lyrics_and_retimes_with_phrase() -> Result<()> {
        let (mut d, clip) = sample();
        let region = clip.lyrics.clone().unwrap();
        d.lyrics.regions.push(region.clone());
        d.clips.push(clip.clone());
        d.choose(crate::track::Target::Face(0, "あ".into()));
        d.seek(15);
        d.key(0.42);
        assert_eq!(d.lyrics.regions, [region.clone()]);
        assert!(d.clips.is_empty());
        d.history(false);
        assert_eq!(d.clips, [clip]);
        d.history(true);
        assert_eq!(d.lyrics.regions, [region]);
        d.set_lyric_range(0, 30, 40)?;
        assert_eq!(
            (d.lyrics.regions[0].start, d.lyrics.regions[0].end),
            (30, 40)
        );
        assert!(
            d.scene.actors[0].motion.faces["あ"]
                .iter()
                .any(|k| k.frame == 35 && k.value == 0.42)
        );
        Ok(())
    }

    #[test]
    fn studio_track_conflict_waits_for_permission_and_cancels_cleanly() -> Result<()> {
        let (mut d, mut clip) = sample();
        clip.lyrics = None;
        d.clips.push(clip);
        d.scene.actors[0]
            .motion
            .faces
            .get_mut("あ")
            .unwrap()
            .push(FaceKey {
                frame: 45,
                value: 0.2,
            });
        let original = d.scene.actors[0].motion.faces.clone();
        let item = Item { index: 0, lane: 0 };
        d.pick_clip_track(item, None)?;
        d.retime_clip_track(item, 40, 50)?;
        assert_eq!(d.clip_state.conflict.as_ref().unwrap().count, 1);
        assert_eq!(d.clips[0].start, 10);
        assert_eq!(d.scene.actors[0].motion.faces, original);
        d.clip_action_inner(Action::Cancel)?;
        assert!(!d.has_clip_draft());
        assert!(d.undo.is_empty());
        d.retime_clip_track(item, 40, 50)?;
        d.clip_action_inner(Action::Confirm)?;
        assert_eq!(d.clips[0].start, 40);
        assert_eq!(d.undo.len(), 1);
        d.history(false);
        assert_eq!(d.clips[0].start, 10);
        assert_eq!(d.scene.actors[0].motion.faces, original);
        Ok(())
    }

    #[test]
    fn studio_track_lyric_timing_and_link_share_one_undo() -> Result<()> {
        let (mut d, clip) = sample();
        let old = clip.lyrics.clone().unwrap();
        let mut another = old.clone();
        another.start = 80;
        another.end = 90;
        another.notes[0].lo = 80;
        another.notes[0].hi = 90;
        d.lyrics.regions = vec![old.clone(), another.clone()];
        d.clips.push(clip.clone());
        assert!(rows(&d).is_empty());
        d.choose(crate::track::Target::Bone(0, "右腕".into()));
        assert_eq!(d.axis, 5);
        let mut next = old.clone();
        next.start = 40;
        next.end = 60;
        next.notes[0].lo = 40;
        next.notes[0].hi = 60;
        next.notes[0].level = 0.6;
        assert!(d.update_lyric_clip(0, &next)?);
        assert_eq!(d.lyrics.active, Some(0));
        assert_eq!(d.lyrics.regions, [next.clone(), another.clone()]);
        assert_eq!(d.clips[0].lyrics.as_ref(), Some(&next));
        assert_eq!(d.clips[0].link, clip.link);
        assert_eq!(d.clips[0].anchor, 4);
        let keys = &d.scene.actors[0].motion.faces["あ"];
        assert_eq!((keys[1].frame, keys[1].value), (42, 0.6));
        assert_eq!(d.undo.len(), 1);
        d.timeline.mode = crate::sheet::Mode::Clips;
        d.graph.left = 9.25;
        d.graph.span = 61.5;
        d.history(false);
        assert_eq!(d.clips[0], clip);
        assert!(d.axis < d.target.labels().len());
        assert!(!d.display_axis(&d.target, d.axis).is_empty());
        assert_eq!((d.graph.left, d.graph.span), (9.25, 61.5));
        assert_eq!(d.lyrics.active, Some(0));
        assert_eq!(d.lyrics.regions, [old, another]);
        d.history(true);
        assert_eq!(d.lyrics.active, Some(0));
        assert_eq!((d.graph.left, d.graph.span), (9.25, 61.5));
        assert_eq!(d.clips[0].lyrics.as_ref(), Some(&next));
        Ok(())
    }
}
