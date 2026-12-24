//! The four controls are derived from the actual clip keys. Saved and
//! imported envelopes therefore stay editable without a second data model.
use super::{Document, FaceKey, Lane, MAX, StudioClip, Target, id};
use anyhow::{Context as _, Result, ensure};
use std::{cell::RefCell, collections::HashSet, sync::Arc};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Start,
    End,
    Weight,
    Delay,
    Rise,
    Fall,
}

pub(crate) fn weight_label(percent: f32) -> String {
    format!("{percent:.4}")
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned()
}

impl Field {
    fn bounds(self, value: f32, (start, end): (u32, u32)) -> Result<(u32, u32)> {
        self.validate(value)?;
        let (start, end) = if self == Field::Start {
            (value as u32, end)
        } else {
            (start, value as u32)
        };
        ensure!(
            end.saturating_sub(start) >= 2 && end <= MAX,
            "区間は 2 F 以上必要です。後ろに移動するときは終了を先に指定してください"
        );
        Ok((start, end))
    }

    fn validate(self, value: f32) -> Result<()> {
        if self == Field::Weight {
            ensure!(
                (0. ..=100.).contains(&value),
                "強度は 0 ～ 100 % で指定してください"
            );
        } else {
            let min = if matches!(self, Field::Rise | Field::Fall) {
                1
            } else {
                0
            };
            ensure!(
                value.fract() == 0. && (min as f32..=MAX as f32).contains(&value),
                "{min} ～ {MAX} F の整数を指定してください"
            );
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Command {
    New,
    Open,
    ClearFilter,
    ClearBounds,
    Panel(u8),
    Step(i32),
    Add,
    AddMorph(usize),
    Remove,
    Amount(i32),
    Level(u8),
    Delay(i32),
    Rise(i32),
    Fall(i32),
    Range,
    Peak,
    FullPeak,
    Set(Field, f32),
}

#[derive(Default)]
pub struct Picker {
    pub open: bool,
    pub panel: u8,
    pub search: String,
    pub(crate) index: usize,
    pub(crate) dragging_level: bool,
    // A deliberate scrub holds the relative frame while the mix is edited.
    pub(crate) manual_preview: bool,
    // Recall and FullPeak both show the combined expression through edits.
    pub(super) follow_full_peak: bool,
    // Only an explicit range entered before adding a morph or comparing
    // saved expressions. The playback range is just a display default.
    pub(crate) pending_bounds: Option<(u32, u32)>,
    choices: RefCell<Option<Choices>>,
}

// One entry per document's picker. Only retain indices, never model borrows
// or translated labels. Playback changes neither the revision nor lane names.
struct Choices {
    actor: usize,
    version: u64,
    morph_count: usize,
    panel: u8,
    query: String,
    lanes: Vec<String>,
    indices: Arc<[usize]>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Shape {
    pub amount: f32,
    pub delay: u32,
    pub rise: u32,
    pub fall: u32,
}

impl Shape {
    pub fn read(lane: &Lane, duration: u32) -> Option<Self> {
        let Lane::Face { keys, .. } = lane else {
            return None;
        };
        if !matches!(keys.len(), 3 | 4) {
            return None;
        }
        let end = keys.last()?;
        let before = &keys[keys.len() - 2];
        (keys[0].value == 0.
            && end.value == 0.
            && end.frame == duration
            && (0. ..=1.).contains(&keys[1].value)
            && before.value == keys[1].value
            && keys[0].frame < keys[1].frame
            && before.frame < duration)
            .then(|| Self {
                amount: keys[1].value,
                delay: keys[0].frame,
                rise: keys[1].frame - keys[0].frame,
                fall: duration - before.frame,
            })
    }

    // A peak stays on its original frame. A cursor on the release follows
    // the end, and one inside the plateau keeps its relative position.
    pub(crate) fn hold_frame(self, at: u32, from: u32, to: u32) -> u32 {
        let peak = self.delay + self.rise;
        let release = from - self.fall;
        if at <= peak {
            at
        } else if at >= release {
            to - (from - at.min(from))
        } else {
            peak + crate::presets::scaled_frame(at - peak, release - peak, to - self.fall - peak)
        }
    }
    pub(crate) fn lane(&self, name: String, duration: u32) -> Result<Lane> {
        ensure!(
            self.rise > 0 && self.fall > 0 && self.delay + self.rise + self.fall <= duration,
            "「{name}」の時差・入り・戻りを合計 {duration} F 以内に設定してください"
        );
        let mut keys = vec![
            FaceKey {
                frame: self.delay,
                value: 0.,
            },
            FaceKey {
                frame: self.delay + self.rise,
                value: self.amount,
            },
        ];
        if self.delay + self.rise < duration - self.fall {
            keys.push(FaceKey {
                frame: duration - self.fall,
                value: self.amount,
            });
        }
        keys.push(FaceKey {
            frame: duration,
            value: 0.,
        });
        Ok(Lane::Face { name, keys })
    }
}

impl StudioClip {
    pub(super) fn expression_shapes(&self) -> Result<Vec<Shape>> {
        self.lanes
            .iter()
            .map(|v| {
                Shape::read(v, self.duration)
                    .context("表情の入りと戻りを復元できません。キーを確認してください")
            })
            .collect()
    }

    // Apply to a local draft before publishing it. Keep the delay, rise
    // and fall in frames, just as when editing the range after recall.
    pub(super) fn fit_expression_bounds(
        &mut self,
        start: u32,
        end: u32,
        shapes: &[Shape],
    ) -> Result<()> {
        ensure!(
            end.saturating_sub(start) >= 2 && end <= MAX,
            "再生範囲を 2 F 以上に設定してください"
        );
        self.start = start;
        self.duration = end - start;
        self.anchor = self.anchor.min(self.duration);
        for (lane, shape) in self.lanes.iter_mut().zip(shapes) {
            *lane = shape.lane(lane.name().to_owned(), self.duration)?;
        }
        Ok(())
    }
}

impl Document {
    pub(crate) fn expression_value(&self, field: Field) -> f32 {
        let state = &self.clip_state;
        let draft = state
            .draft
            .as_ref()
            .filter(|c| c.envelope && c.actor == self.actor);
        let (start, end) = draft
            .map(|c| (c.start, c.end()))
            .or(state.composer.pending_bounds)
            .unwrap_or((self.start, self.last));
        match field {
            Field::Start => return start as f32,
            Field::End => return end as f32,
            _ => {}
        }
        let Some(shape) =
            draft.and_then(|c| Shape::read(c.lanes.get(state.selected_lane)?, c.duration))
        else {
            return 0.;
        };
        match field {
            Field::Weight => shape.amount * 100.,
            Field::Delay => shape.delay as f32,
            Field::Rise => shape.rise as f32,
            Field::Fall => shape.fall as f32,
            Field::Start | Field::End => unreachable!(),
        }
    }

    fn expression_morphs(&self) -> &[crate::model::Morph] {
        self.scene
            .actors
            .get(self.actor)
            .filter(|a| a.accessory.is_empty())
            .map_or(&[][..], |a| a.model.morphs.as_slice())
    }
    pub(crate) fn expression_options(&self, panel: u8) -> Arc<[usize]> {
        let morphs = self.expression_morphs();
        let picker = &self.clip_state.composer;
        let query = picker.search.trim();
        let lanes = self
            .clip_state
            .draft
            .as_ref()
            .filter(|c| c.envelope)
            .map_or(&[][..], |clip| clip.lanes.as_slice());
        let mut cache = picker.choices.borrow_mut();
        if let Some(last) = cache.as_ref()
            && last.actor == self.actor
            && last.version == self.version
            && last.morph_count == morphs.len()
            && last.panel == panel
            && last.query == query
            && last
                .lanes
                .iter()
                .map(String::as_str)
                .eq(lanes.iter().map(Lane::name))
        {
            return Arc::clone(&last.indices);
        }
        // Search both aliases regardless of the current display language.
        let used: HashSet<_> = lanes.iter().map(Lane::name).collect();
        let indices: Arc<[usize]> = morphs
            .iter()
            .enumerate()
            .filter(|(_, m)| {
                (panel == 0 || m.panel == panel || (panel == 4 && m.panel == 0))
                    && !m.name.is_empty()
                    && (query.is_empty() || m.matches(query))
                    && !used.contains(m.name.as_str())
            })
            .map(|(i, _)| i)
            .collect();
        *cache = Some(Choices {
            actor: self.actor,
            version: self.version,
            morph_count: morphs.len(),
            panel,
            query: query.into(),
            lanes: lanes.iter().map(|v| v.name().to_owned()).collect(),
            indices: Arc::clone(&indices),
        });
        indices
    }

    pub(crate) fn expression_choice(&self) -> Option<&crate::model::Morph> {
        let picker = &self.clip_state.composer;
        let choices = self.expression_options(picker.panel);
        let index = *choices.get(picker.index.min(choices.len().saturating_sub(1)))?;
        self.expression_morphs().get(index)
    }

    pub(super) fn compose_expression(&mut self, cmd: Command) -> Result<String> {
        use Command::*;
        if cmd == New {
            ensure!(
                !self.has_drafts(),
                "未登録のポーズを登録するか破棄してください"
            );
            ensure!(
                self.can_switch_expression(),
                "現在のクリップを更新するか「戻す」で変更を取り消してください"
            );
            ensure!(
                self.scene
                    .actors
                    .get(self.actor)
                    .is_some_and(|owner| owner.accessory.is_empty()
                        && owner.model.morphs.iter().any(|m| !m.name.is_empty())),
                "表情を持つモデルを選択してください"
            );
            self.clear_clip();
            return self.compose_expression(Open);
        }
        let s = &self.clip_state;
        let composed = s.draft.as_ref().filter(|c| c.envelope);
        if cmd == Open && s.composer.open {
            self.clip_state.composer = Picker::default();
            return Ok(String::new());
        }
        ensure!(
            !self.has_drafts(),
            "未登録のポーズを登録するか破棄してください"
        );
        ensure!(
            s.conflict.is_none(),
            "重なっているキーの処理を選択してください"
        );
        ensure!(
            composed.is_some() || !self.has_clip_draft(),
            "現在のクリップを登録するか「戻す」で変更を取り消してください"
        );
        if let Some(c) = composed {
            ensure!(
                c.actor == self.actor,
                "表情を作成したモデルを選択してください"
            );
        }
        match cmd {
            Open => {
                let choices = self.expression_options(0);
                ensure!(
                    !choices.is_empty() || composed.is_some(),
                    "表情を持つモデルを選択してください"
                );
                let morphs = self.expression_morphs();
                let index = choices
                    .iter()
                    .position(|&index| {
                        matches!(&self.target,
                            Target::Face(i, n) if *i == self.actor && *n == morphs[index].name)
                    })
                    .unwrap_or(0);
                self.clip_state.composer = Picker {
                    open: true,
                    index,
                    pending_bounds: if composed.is_none() && self.timeline.mode == crate::sheet::Mode::Clips {
                        self.explicit_clip_range()
                    } else {
                        None
                    },
                    ..Default::default()
                };
                return Ok(String::new());
            }
            ClearBounds => {
                self.clip_state.composer.pending_bounds = None;
                return Ok(String::new());
            }
            ClearFilter => {
                self.clip_state.composer.search.clear();
                self.clip_state.composer.index = 0;
                return Ok(String::new());
            }
            Panel(panel) => {
                self.clip_state.composer.panel = panel;
                self.clip_state.composer.index = 0;
                return Ok(String::new());
            }
            Step(delta) => {
                let len = self.expression_options(s.composer.panel).len();
                ensure!(len > 0, "別の部位を選択してください");
                self.clip_state.composer.index = (s.composer.index.min(len - 1) as i64
                    + i64::from(delta))
                .rem_euclid(len as i64) as usize;
                return Ok(String::new());
            }
            _ => {}
        }
        let fresh = composed.is_none();
        let staged_range = s.composer.pending_bounds.unwrap_or((self.start, self.last));
        if fresh && let Set(field @ (Field::Start | Field::End), value) = cmd {
            self.clip_state.composer.pending_bounds = Some(field.bounds(value, staged_range)?);
            return Ok(String::new());
        }
        let mut draft = if let Some(c) = composed {
            c.clone()
        } else {
            ensure!(matches!(cmd, Add | AddMorph(_)), "表情を追加してください");
            ensure!(
                staged_range.1.saturating_sub(staged_range.0) >= 2 && staged_range.1 <= MAX,
                "表情の区間を 2 F 以上に設定してください"
            );
            StudioClip {
                layer: None,
                actor: self.actor,
                name: "新しい表情".into(),
                id: id(),
                link: None,
                start: staged_range.0,
                duration: staged_range.1 - staged_range.0,
                anchor: 0,
                gain: 1.,
                envelope: true,
                text: String::new(),
                lanes: vec![],
                lyrics: None,
            }
        };
        let mut focus = s.selected_lane.min(draft.lanes.len().saturating_sub(1));
        let mut shapes = draft.expression_shapes()?;
        let peak = |v: &[Shape]| v.iter().map(|e| e.delay + e.rise).min().unwrap_or(0);
        let full_peak = |v: &[Shape]| v.iter().map(|e| e.delay + e.rise).max();
        let follow_full_peak = cmd == FullPeak
            || (!fresh
                && cmd != Peak
                && s.composer.follow_full_peak
                && !s.composer.manual_preview
                && s.preview == full_peak(&shapes));
        let follow_anchor =
            fresh || (!s.from_library && s.current.is_none() && draft.anchor == peak(&shapes));
        match cmd {
            Add | AddMorph(_) => {
                let m = if let AddMorph(index) = cmd {
                    self.scene
                        .actors
                        .get(self.actor)
                        .filter(|actor| actor.accessory.is_empty())
                        .and_then(|actor| actor.model.morphs.get(index))
                        .filter(|m| !m.name.is_empty())
                } else {
                    self.expression_choice()
                }
                .context("追加するモーフを選択してください")?;
                ensure!(
                    draft.lanes.iter().all(|lane| lane.name() != m.name),
                    "「{}」はすでに追加されています",
                    m.name
                );
                let fade = 4.min(draft.duration / 2);
                let shape = Shape {
                    amount: 0.8,
                    delay: 0,
                    rise: fade,
                    fall: fade,
                };
                draft
                    .lanes
                    .push(shape.lane(m.name.clone(), draft.duration)?);
                shapes.push(shape);
                focus = draft.lanes.len() - 1;
            }
            Remove if draft.lanes.len() == 1 => {
                // A placed clip must retain a track for its update/undo identity.
                // A new mix can return to the empty picker without losing the
                // user's range, typed name or model filter.
                ensure!(s.current.is_none(), "別のモーフを追加してから外してください");
                let bounds = (draft.start, draft.end());
                let name = std::mem::take(&mut self.clip_state.name);
                let mut picker = std::mem::take(&mut self.clip_state.composer);
                picker.pending_bounds = Some(bounds);
                picker.manual_preview = false;
                picker.follow_full_peak = false;
                picker.dragging_level = false;
                self.clear_clip();
                self.clip_state.composer = picker;
                self.clip_state.name = name;
                return Ok(String::new());
            }
            Remove => {
                draft.lanes.remove(focus);
                shapes.remove(focus);
                focus = focus.min(shapes.len() - 1);
            }
            Range | Set(Field::Start | Field::End, _) => {
                let (start, end) = if let Set(field, value) = cmd {
                    field.bounds(value, (draft.start, draft.end()))?
                } else {
                    (self.start, self.last)
                };
                draft.fit_expression_bounds(start, end, &shapes)?;
            }
            Peak | FullPeak => {}
            _ => {
                let shape = &mut shapes[focus];
                let adjust = |f: u32, delta: i32| f.saturating_add_signed(delta).min(MAX);
                match cmd {
                    Amount(v) => shape.amount = (shape.amount + v as f32 * 0.01).clamp(0., 1.),
                    Level(v) => shape.amount = v.min(100) as f32 / 100.,
                    Delay(v) => shape.delay = adjust(shape.delay, v),
                    Rise(v) => shape.rise = adjust(shape.rise, v).max(1),
                    Fall(v) => shape.fall = adjust(shape.fall, v).max(1),
                    Set(field, value) => {
                        field.validate(value)?;
                        match field {
                            Field::Weight => shape.amount = value / 100.,
                            Field::Delay => shape.delay = value as u32,
                            Field::Rise => shape.rise = value as u32,
                            Field::Fall => shape.fall = value as u32,
                            Field::Start | Field::End => unreachable!(),
                        }
                    }
                    _ => unreachable!(),
                }
                draft.lanes[focus] =
                    shape.lane(draft.lanes[focus].name().to_owned(), draft.duration)?;
            }
        }
        if follow_anchor {
            draft.anchor = peak(&shapes);
        }
        draft.validate()?;
        draft.compatible(&self.scene, self.actor)?;
        if fresh {
            let picker = std::mem::take(&mut self.clip_state.composer);
            if picker.pending_bounds.is_some() && !self.clip_state.name.trim().is_empty() {
                draft.name = self.clip_state.name.clone();
            }
            self.clear_clip();
            self.clip_state.composer = picker;
            self.clip_state.composer.pending_bounds = None;
            self.clip_state.name = draft.name.clone();
            if self.timeline.mode == crate::sheet::Mode::Expressions && self.lyrics.mixing {
                self.clip_state.audition.lens = super::audition::Lens::Face;
            }
        }
        let s = &mut self.clip_state;
        s.selected_lane = focus;
        s.selected_key = 1;
        if fresh || matches!(cmd, Peak | FullPeak) {
            s.composer.manual_preview = false;
        }
        s.composer.follow_full_peak = follow_full_peak;
        s.preview = if s.composer.manual_preview && s.preview.is_some() {
            s.preview.map(|at| at.min(draft.duration))
        } else if follow_full_peak {
            full_peak(&shapes)
        } else {
            Some(shapes[focus].delay + shapes[focus].rise)
        };
        s.draft = Some(draft);
        Ok(if fresh {
            "表情をプレビュー中です。配置するまでキーは変わりません".into()
        } else {
            String::new()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{Command, Document};
    use crate::{
        model::{Model, Morph},
        motion::Actor,
    };

    #[test]
    fn clip_panel_uses_the_selected_range_until_a_morph_is_added() -> anyhow::Result<()> {
        use super::Command::*;
        let mut scene = crate::scene::blank();
        scene.end = 300;
        let mut model = Model::default();
        model.morphs.push(Morph { name: "笑い".into(), ..Default::default() });
        scene.actors.push(Actor { model, motion: Default::default(), accessory: vec![] });
        let mut d = Document::new(scene, None);
        d.timeline.mode = crate::sheet::Mode::Clips;
        let project = (d.start, d.last);
        d.set_clip_range(80, 100)?;
        d.compose_expression(Open)?;
        assert_eq!(d.clip_state.composer.pending_bounds, Some((80, 100)));
        d.set_clip_range(86, 94)?;
        d.compose_expression(AddMorph(0))?;
        let clip = d.clip_state.draft.as_ref().unwrap();
        assert_eq!((clip.start, clip.end()), (86, 94));
        assert!(d.set_clip_range(10, 30).is_err());
        assert_eq!((d.start, d.last), project);
        Ok(())
    }

    #[test]
    fn last_unplaced_morph_can_be_replaced_without_resetting_the_range() -> anyhow::Result<()> {
        use super::{Command::*, Field};
        let mut scene = crate::scene::blank();
        let mut model = Model::default();
        for name in ["にやり", "なごみ"] {
            model.morphs.push(Morph { name: name.into(), ..Default::default() });
        }
        scene.actors.push(Actor { model, motion: Default::default(), accessory: vec![] });
        let mut d = Document::new(scene, None);
        (d.start, d.last) = (0, 90);
        d.compose_expression(AddMorph(0))?;
        d.compose_expression(Set(Field::Start, 23.))?;
        d.compose_expression(Set(Field::End, 51.))?;
        d.clip_state.name = "微笑み".into();
        d.compose_expression(Remove)?;
        assert!(d.clip_state.draft.is_none() && d.clip_state.preview.is_none());
        assert_eq!(d.clip_state.composer.pending_bounds, Some((23, 51)));
        assert_eq!(d.expression_options(0).len(), 2);
        d.compose_expression(AddMorph(1))?;
        let clip = d.clip_state.draft.as_ref().unwrap();
        assert_eq!((clip.start, clip.end()), (23, 51));
        assert_eq!(d.clip_state.name, "微笑み");
        assert_eq!(clip.lanes[0].name(), "なごみ");
        assert!(d.scene.actors[0].motion.faces.is_empty());
        assert!(d.undo.is_empty());
        Ok(())
    }

    #[test]
    fn full_peak_keeps_the_later_morph_visible_while_tuning_the_earlier_one() -> anyhow::Result<()> {
        use super::{Command::*, Field as F};
        let mut scene = crate::scene::blank();
        let mut model = Model::default();
        for name in ["笑い", "眉"] {
            model.morphs.push(Morph {
                name: name.into(),
                ..Default::default()
            });
        }
        scene.actors.push(Actor {
            model,
            motion: Default::default(),
            accessory: vec![],
        });
        let mut d = Document::new(scene, None);
        (d.start, d.last) = (149, 180);
        for cmd in [AddMorph(0), Delay(4), AddMorph(1), FullPeak] {
            d.compose_expression(cmd)?;
        }
        assert_eq!(d.clip_state.preview, Some(8));
        d.compose_expression(Set(F::Weight, 62.))?;
        assert_eq!(d.clip_state.preview, Some(8));
        d.compose_expression(Delay(6))?;
        assert_eq!(d.clip_state.preview, Some(10));
        d.compose_expression(Delay(-6))?;
        assert_eq!(d.clip_state.preview, Some(8));
        d.compose_expression(Peak)?;
        d.compose_expression(Rise(1))?;
        assert_eq!(d.clip_state.preview, Some(5));
        d.compose_expression(FullPeak)?;
        d.clip_state.composer.manual_preview = true;
        d.clip_state.preview = Some(2);
        d.compose_expression(Amount(-5))?;
        assert_eq!(d.clip_state.preview, Some(2));
        assert!(d.scene.actors[0].motion.faces.is_empty());
        Ok(())
    }

    #[test]
    fn expression_numbers_retime_all_lanes_and_preview_the_last_peak() -> anyhow::Result<()> {
        use super::{
            Command::{AddMorph, FullPeak, Set},
            Field as F, Shape,
        };
        let mut scene = crate::scene::blank();
        let mut model = Model::default();
        for name in ["真面目", "笑い"] {
            model.morphs.push(Morph {
                name: name.into(),
                ..Default::default()
            });
        }
        scene.actors.push(Actor {
            model,
            motion: Default::default(),
            accessory: vec![],
        });
        let mut d = Document::new(scene, None);
        (d.start, d.last) = (0, 72);
        d.compose_expression(Set(F::Start, 12.))?;
        d.compose_expression(Set(F::End, 60.))?;
        assert!(d.clip_state.draft.is_none());
        d.compose_expression(AddMorph(0))?;
        assert_eq!(
            (d.expression_value(F::Start), d.expression_value(F::End)),
            (12., 60.)
        );
        for (field, value) in [
            (F::Weight, 37.5),
            (F::Delay, 14.),
            (F::Rise, 5.),
            (F::Fall, 8.),
        ] {
            d.compose_expression(Set(field, value))?;
            assert_eq!(d.expression_value(field), value);
        }
        d.compose_expression(AddMorph(1))?;
        d.compose_expression(Set(F::Start, 10.))?;
        d.compose_expression(Set(F::End, 52.))?;
        assert_eq!(d.clip_state.preview, Some(4));
        d.compose_expression(FullPeak)?;
        assert_eq!(d.clip_state.preview, Some(19));
        let draft = d.clip_state.draft.clone().unwrap();
        assert_eq!((draft.start, draft.end(), draft.anchor), (10, 52, 4));
        assert_eq!(
            Shape::read(&draft.lanes[0], draft.duration),
            Some(Shape {
                amount: 0.375,
                delay: 14,
                rise: 5,
                fall: 8
            })
        );
        assert!(Shape::read(&draft.lanes[1], draft.duration).is_some());
        for (field, value) in [
            (F::End, 30.),
            (F::Weight, 100.5),
            (F::Fall, 0.),
            (F::Delay, 1.5),
        ] {
            assert!(d.compose_expression(Set(field, value)).is_err());
            assert_eq!(d.clip_state.draft.as_ref(), Some(&draft));
        }
        assert_eq!((d.start, d.last), (0, 72));
        assert!(d.scene.actors[0].motion.faces.is_empty());
        Ok(())
    }

    #[test]
    fn expression_mix_reuses_custom_morphs_and_stays_on_the_expression_timeline()
    -> anyhow::Result<()> {
        use crate::{clips::Action, sheet::Mode};
        let mut scene = crate::scene::blank();
        let mut model = Model::default();
        for (name, panel) in [("ウィンク", 2), ("衣装差分", 0), ("頬染め", 4)] {
            model.morphs.push(Morph {
                name: name.into(),
                panel,
                ..Default::default()
            });
        }
        scene.actors.push(Actor {
            model,
            motion: Default::default(),
            accessory: vec![],
        });
        let mut d = Document::new(scene, None);
        d.timeline.mode = Mode::Expressions;
        d.start = 12;
        d.last = 36;
        d.clip_state.composer.search = "差分".into();
        assert_eq!(d.expression_options(0).first(), Some(&1));
        d.compose_expression(Command::AddMorph(1))?;
        d.compose_expression(Command::Level(35))?;
        d.clip_state.composer.search.clear();
        d.compose_expression(Command::AddMorph(2))?;
        assert!(d.compose_expression(Command::AddMorph(1)).is_err());
        d.clip_state.name = "照れ".into();
        let item = crate::presets::clip_snapshot(&d)?;
        assert!(d.scene.actors[0].motion.faces.is_empty());
        d.clip_action_inner(Action::Reset)?;
        let stored = item.clip_for(&d, 1., 1., true)?;
        d.stage_preset_clip(stored, true)?;
        d.compose_expression(Command::Range)?;
        d.clip_action_inner(Action::Place)?;
        assert!(d.timeline.mode == Mode::Expressions);
        assert_eq!(d.clips[0].name, "照れ");
        let faces = &d.scene.actors[0].motion.faces;
        assert_eq!(faces.len(), 2);
        assert!((faces["衣装差分"][1].value - 0.35).abs() < 1e-5);
        assert!(faces.contains_key("頬染め"));
        // Placing the same preset as ordinary keys must leave no backing
        // clip. An undo should remove only this copy, with both lanes intact
        // in the original independent clip.
        d.seek(70);
        d.stage_preset_clip(item.clip_for(&d, 1., 1., true)?, true)?;
        d.clip_action_inner(Action::Placement(crate::clips::Placement::Keys))?;
        d.clip_action_inner(Action::Place)?;
        assert!(d.timeline.mode == Mode::Expressions);
        assert_eq!(d.clips.len(), 1);
        for name in ["衣装差分", "頬染め"] {
            assert!(d.scene.actors[0].motion.faces[name].iter().any(|key| key.frame >= 70));
        }
        d.history(false);
        assert_eq!(d.clips.len(), 1);
        for name in ["衣装差分", "頬染め"] {
            assert!(d.scene.actors[0].motion.faces[name].iter().all(|key| key.frame <= 36));
        }
        Ok(())
    }

    #[test]
    fn expression_options_reuse_indices_until_lane_names_change() -> anyhow::Result<()> {
        let mut scene = crate::scene::blank();
        let mut model = Model::default();
        for name in ["眉", "笑い", "衣装"] {
            model.morphs.push(Morph {
                name: name.into(),
                ..Default::default()
            });
        }
        scene.actors.push(Actor {
            model,
            motion: Default::default(),
            accessory: vec![],
        });
        let mut d = Document::new(scene, None);
        d.last = 30;
        d.compose_expression(Command::AddMorph(0))?;
        let choices = d.expression_options(0);
        assert_eq!(&*choices, &[1, 2]);
        d.frame = 10;
        d.compose_expression(Command::Level(35))?;
        assert!(std::sync::Arc::ptr_eq(&choices, &d.expression_options(0)));
        // Swap the assigned morph while keeping the same number of lanes.
        d.compose_expression(Command::AddMorph(1))?;
        d.clip_state.selected_lane = 0;
        d.compose_expression(Command::Remove)?;
        assert_eq!(&*d.expression_options(0), &[0, 2]);
        Ok(())
    }

    #[test]
    fn expression_duplicate_names_keep_separate_model_channels() -> anyhow::Result<()> {
        let mut scene = crate::scene::blank();
        let mut model = Model::default();
        for (name, english_name, panel) in [
            ("特別", "Left", 2), ("特別", "Right", 1), ("笑い", "Smile", 2)
        ] {
            model.morphs.push(Morph {
                name: name.into(), english_name: english_name.into(), panel, ..Default::default()
            });
        }
        model.distinguish_channels();
        assert_eq!(model.face_source(1), "特別");
        scene.actors.push(Actor {model, motion: Default::default(), accessory: vec![]});
        let mut d = Document::new(scene, None);
        (d.start, d.last) = (25, 40);
        d.clip_state.composer.panel = 2;
        assert_eq!(&*d.expression_options(2), &[0, 2]);
        d.compose_expression(Command::Add)?;
        d.compose_expression(Command::Panel(1))?;
        d.clip_state.composer.search = "Right".into();
        d.compose_expression(Command::Add)?;
        let lanes = &d.clip_state.draft.as_ref().unwrap().lanes;
        assert_eq!(lanes[0].name(), "特別");
        assert_eq!(lanes[1].name(), "特別 [1]");
        assert!(d.scene.actors[0].motion.faces.is_empty());
        d.clip_action_inner(crate::clips::Action::Place)?;
        let motion = &d.scene.actors[0].motion;
        assert_eq!(motion.faces.len(), 2);
        assert!(motion.faces.contains_key("特別") && motion.faces.contains_key("特別 [1]"));
        Ok(())
    }

    #[test]
    fn expression_options_follow_model_revision_and_aliases() {
        let mut scene = crate::scene::blank();
        let mut model = Model::default();
        for (name, english_name, panel) in [("笑い", "Smile", 2), ("眉", "Brow", 1)] {
            model.morphs.push(Morph {
                name: name.into(),
                english_name: english_name.into(),
                panel,
                ..Default::default()
            });
        }
        for _ in 0..2 {
            scene.actors.push(Actor {
                model: model.clone(),
                motion: Default::default(),
                accessory: vec![],
            });
            model.morphs.reverse();
        }
        let mut d = Document::new(scene, None);
        d.clip_state.composer.search = "smile".into();
        assert_eq!(&*d.expression_options(0), &[0]);
        for (english, label) in [(false, "笑い"), (true, "Smile")] {
            d.english_names = english;
            assert_eq!(d.expression_choice().unwrap().label(d.english_names), label);
        }
        d.actor = 1;
        assert_eq!(&*d.expression_options(0), &[1]);
        d.scene.actors[1].model = model;
        d.mark();
        assert_eq!(&*d.expression_options(0), &[0]);
        assert!(d.expression_options(1).is_empty());
        d.clip_state.composer.search = "眉".into();
        assert_eq!(&*d.expression_options(1), &[1]);
    }

    #[test]
    fn studio_composer_search_combines_name_and_panel() -> anyhow::Result<()> {
        let mut model = Model::default();
        for (name, english_name, panel) in [
            ("まばたき", "Blink", 2),
            ("笑い", "Smile", 2),
            ("笑い眉", "Smile Brow", 1),
        ] {
            model.morphs.push(Morph {
                name: name.into(),
                english_name: english_name.into(),
                panel,
                ..Default::default()
            });
        }
        let mut scene = crate::scene::blank();
        scene.actors.push(Actor {
            model,
            motion: Default::default(),
            accessory: vec![],
        });
        let mut d = Document::new(scene, None);
        d.start = 0;
        d.last = 12;
        d.compose_expression(Command::Open)?;
        d.clip_state.composer.search = " SmI ".into();
        d.compose_expression(Command::Panel(1))?;
        assert_eq!(d.expression_choice().unwrap().name, "笑い眉");
        d.compose_expression(Command::Panel(2))?;
        assert_eq!(d.expression_choice().unwrap().name, "笑い");
        d.compose_expression(Command::Add)?;
        assert!(d.expression_choice().is_none());
        d.clip_state.composer.search = "ばた".into();
        assert_eq!(d.expression_choice().unwrap().name, "まばたき");
        assert!(d.scene.actors[0].motion.faces.is_empty());
        Ok(())
    }
}
