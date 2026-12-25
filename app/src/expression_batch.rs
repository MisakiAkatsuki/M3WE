//! Edit only the active model's morph tracks. A complete plan is validated
//! before any keys move, so conflicts cannot leave a partially edited face.
use crate::edit::Document;
use crate::motion::{Actor, FaceKey};
use crate::track::{Keys, Target};
use anyhow::{Context as _, Result, ensure};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::Mutex;

const MAX: u32 = 1_000_000;
const BLINK: u32 = 5;
const START: usize = 0;
const END: usize = 1;
const DELTA: usize = 2;
const MIN_GAP: usize = 3;
const MAX_GAP: usize = 4;
const SEED: usize = 5;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Shift,
    Delete,
    Blink,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    OpenPart(Mode, u8),
    Open(Mode),
    Part(u8),
    Eye(i32),
    Range(bool),
    SetEdge(usize),
    Redraw,
    Apply,
    Close,
}
#[derive(Default)]
pub struct State {
    pub(crate) fields: [String; 6],
    pub(super) mode: Option<Mode>,
    actor: usize,
    part: u8,
    eye: Option<usize>,
    cache: Mutex<Option<Summary>>,
}

#[derive(PartialEq)]
struct Stamp {
    version: u64,
    actor: usize,
    mode: Mode,
    part: u8,
    eye: Option<usize>,
    fields: [String; 6],
    protect: bool,
    english: bool,
}
struct Summary {
    stamp: Stamp,
    text: String,
    ok: bool,
}

struct PanelEdit {
    name: String,
    keys: Range<usize>,
}
enum Change {
    Panel(Vec<PanelEdit>, Option<i32>),
    Blinks {
        target: String,
        onsets: Vec<u32>,
        skipped: usize,
    },
}
struct Plan {
    change: Change,
    count: usize,
    earliest: u32,
    latest: u32,
}

fn eye_indices(actor: &Actor) -> impl Iterator<Item = usize> + '_ {
    actor
        .model
        .morphs
        .iter()
        .enumerate()
        .filter_map(|(i, m)| (m.panel == 2 && !m.name.is_empty()).then_some(i))
}
fn preferred_eye(actor: &Actor) -> Option<usize> {
    let mut matches = eye_indices(actor).filter(|&i| {
        let name = actor.model.face_source(i).trim();
        matches!(name, "まばたき" | "瞬き" | "マバタキ") || name.eq_ignore_ascii_case("blink")
    });
    let first = matches.next()?;
    matches.next().is_none().then_some(first)
}

/// Preview and commit derive from the same plan. Binding the request to an
/// actor and a revision prevents an outdated confirmation affecting another rig.
#[derive(serde::Deserialize)]
pub(crate) struct Request{
    actor:usize,version:String,mode:String,part:u8,eye:Option<usize>,
    fields:[i32;6],pub(crate) apply:bool,
}
impl Request{
    pub(crate) fn run(&self,d:&mut Document)->Result<serde_json::Value>{
        use serde_json::json;
        ensure!(self.actor==d.actor&&self.version==d.version.to_string(),"対象のモデルが変わりました。内容を確認してください");
        let mode=match self.mode.as_str(){
            "blink"=>Mode::Blink,"shift"=>Mode::Shift,"delete"=>Mode::Delete,
            _=>anyhow::bail!("モーフの編集方法を選択してください")
        };
        let mut form=if mode==Mode::Blink{State::open(d,mode)?}else{State::open_part(d,mode,self.part)?};
        let a=&d.scene.actors[d.actor];
        let eyes:Vec<_>=eye_indices(a).map(|i|(i,a.model.morphs[i].name.as_str())).collect();
        form.fields=self.fields.map(|v|v.to_string());
        if let Some(eye)=self.eye{form.eye=Some(eye);}
        let plan=form.prepare(d);
        if !self.apply{
            let (ok,text)=match plan{
                Ok(plan) if !d.has_drafts()&&!d.has_clip_draft()=>(true,plan.preview_summary(d)),
                Ok(_)=>(false,if d.english_ui{"Finish the pending pose or clip first."}else{"未登録のポーズやクリップを先に確定してください。"}.into()),
                Err(why)=>(false,why.to_string()),
            };
            return Ok(json!({"valid":ok,"text":text,"eyes":eyes,"eye":form.eye}))
        }
        let plan=plan?;
        plan.apply(d)?;
        Ok(serde_json::Value::Null)
    }
}

impl State {
    fn open_part(d: &Document, mode: Mode, part: u8) -> Result<Self> {
        ensure!(
            matches!((mode, part), (Mode::Shift, 2 | 3) | (Mode::Delete, 1..=3)),
            "編集できる部位を選択してください"
        );
        let mut state = Self::open(d, mode)?;
        state.part = part;
        Ok(state)
    }
    fn open(d: &Document, mode: Mode) -> Result<Self> {
        let a = d
            .scene
            .actors
            .get(d.actor)
            .filter(|a| a.accessory.is_empty())
            .context("モデルを選択してください")?;
        let current = a
            .model
            .morphs
            .iter()
            .position(|m| matches!(&d.target,Target::Face(i,n) if *i==d.actor && *n==m.name));
        let panel = current.map(|i| a.model.morphs[i].panel);
        let part = match (mode, panel) {
            (Mode::Blink, _) | (_, Some(2)) => 2,
            (Mode::Delete, Some(1)) => 1,
            _ => 3,
        };
        let eye = preferred_eye(a).or(current.filter(|&i| a.model.morphs[i].panel == 2));
        let (start, end) = if mode == Mode::Delete {
            (0, d.scene.end)
        } else {
            (d.start, d.last)
        };
        Ok(Self {
            mode: Some(mode),
            actor: d.actor,
            part,
            eye,
            fields: [
                start.to_string(),
                end.to_string(),
                "1".into(),
                "60".into(),
                "150".into(),
                "42".into(),
            ],
            ..Default::default()
        })
    }
    fn integer(&self, i: usize, label: &str) -> Result<i32> {
        self.fields[i]
            .trim()
            .parse()
            .with_context(|| format!("{label} は整数を指定してください"))
    }
    fn prepare(&self, d: &Document) -> Result<Plan> {
        let mode = self.mode.context("編集方法を選択してください")?;
        ensure!(
            self.actor == d.actor,
            "対象モデルが変わりました。操作を選び直してください"
        );
        let actor = d
            .scene
            .actors
            .get(d.actor)
            .filter(|a| a.accessory.is_empty())
            .context("モデルを選択してください")?;
        let first = self.integer(START, "開始")?;
        let last = self.integer(END, "終了")?;
        let limit = if mode == Mode::Blink {
            MAX
        } else {
            d.scene.end.min(MAX)
        };
        ensure!(
            first >= 0 && first <= last && last <= limit as i32,
            "範囲は 0 ～ {limit} F で指定してください"
        );
        let (first, last) = (first as u32, last as u32);
        if mode == Mode::Blink {
            let target = actor
                .model
                .morphs
                .get(self.eye.context("目のモーフを選択してください")?)
                .filter(|m| m.panel == 2)
                .context("目のモーフを選択してください")?;
            let lo = self.integer(MIN_GAP, "最短間隔")?;
            let hi = self.integer(MAX_GAP, "最長間隔")?;
            ensure!(
                lo > BLINK as i32 && lo <= hi && hi <= MAX as i32,
                "間隔は 6 ～ 1,000,000 F で最短から最長の順に指定してください"
            );
            return blinking(
                actor,
                &target.name,
                first,
                last,
                lo as u32,
                hi as u32,
                self.integer(SEED, "シード")?,
            );
        }
        let delta = if mode == Mode::Shift {
            let delta = self.integer(DELTA, "移動量")?;
            ensure!(
                delta != 0 && delta.unsigned_abs() <= MAX,
                "移動量は 0 以外で ±1,000,000 F 以内にしてください"
            );
            Some(delta)
        } else {
            None
        };
        panel_plan(actor, self.part, first, last, delta, d.mmd_keys)
    }
}
impl State {
    fn preview(&self, d: &Document) -> (bool, String) {
        let Some(mode) = self.mode else {
            return (false, String::new());
        };
        let stamp = Stamp {
            version: d.version,
            actor: d.actor,
            mode,
            part: self.part,
            eye: self.eye,
            fields: self.fields.clone(),
            protect: d.mmd_keys,
            english: d.english_ui,
        };
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(v) = cache.as_ref().filter(|v| v.stamp == stamp) {
            return (v.ok, v.text.clone());
        }
        let (ok, text) = match self.prepare(d) {
            Ok(plan) => (true, plan.preview_summary(d)),
            Err(e) => (false, e.to_string()),
        };
        *cache = Some(Summary {
            stamp,
            ok,
            text: text.clone(),
        });
        (ok, text)
    }
}

fn panel_plan(
    actor: &Actor,
    part: u8,
    first: u32,
    last: u32,
    delta: Option<i32>,
    protect: bool,
) -> Result<Plan> {
    ensure!(
        matches!(part, 2 | 3) || part == 1 && delta.is_none(),
        "対象部位を確認してください"
    );
    let mut rows = Vec::new();
    let mut count = 0;
    let (mut earliest, mut latest) = (MAX, 0);
    for m in actor.model.morphs.iter().filter(|m| m.panel == part) {
        let name = &m.name;
        let Some(keys) = actor.motion.faces.get(name) else {
            continue;
        };
        let begin = keys.partition_point(|k| k.frame < first);
        let end = keys.partition_point(|k| k.frame <= last);
        if begin == end {
            continue;
        }
        ensure!(
            !protect || keys[begin].frame != 0,
            "MMD操作では「{name}」の0 Fは保護されます。開始を1 F以降にしてください"
        );
        let shift = delta.unwrap_or(0);
        let destination = |f: u32| {
            f.checked_add_signed(shift)
                .filter(|&n| n <= MAX)
                .with_context(|| format!("「{name}」の移動先が範囲外です（0 ～ 1,000,000 F）"))
        };
        earliest = earliest.min(destination(keys[begin].frame)?);
        latest = latest.max(destination(keys[end - 1].frame)?);
        if let Some(offset) = delta {
            let unchanged = if offset < 0 {
                &keys[..begin]
            } else {
                &keys[end..]
            };
            // Both sequences are sorted. Crossing another key is permitted,
            // landing on an unselected key is not.
            let mut next = unchanged.iter().peekable();
            for key in &keys[begin..end] {
                let f = destination(key.frame)?;
                while next.peek().is_some_and(|v| v.frame < f) {
                    next.next();
                }
                ensure!(
                    !next.peek().is_some_and(|v| v.frame == f),
                    "「{name}」の {f} F に別のキーがあります"
                );
            }
        }
        count += end - begin;
        rows.push(PanelEdit {
            name: name.clone(),
            keys: begin..end,
        });
    }
    ensure!(count != 0, "この部位の指定範囲にキーがありません");
    Ok(Plan {
        change: Change::Panel(rows, delta),
        count,
        earliest,
        latest,
    })
}

// FrameWeave chose blink gaps with seeded System.Random.Next. Use a local
// subtractive sequence for each plan, with the same 31-bit sample scaling.
// The state uses zero-based slots. Slot 54 holds the seed term.
struct Intervals {
    ring: [i32; 55],
    cursor: usize,
}

impl Intervals {
    fn difference(a: i32, b: i32) -> i32 {
        // Preserve the signed overflow behavior for very large seed values.
        let delta = a.wrapping_sub(b);
        if delta < 0 { delta + i32::MAX } else { delta }
    }

    fn new(seed: i32) -> Self {
        let mut ring = [0; 55];
        let mut pair = (161_803_398 - seed.saturating_abs(), 1);
        ring[54] = pair.0;
        for n in 1..55 {
            ring[(21 * n - 1) % 55] = pair.1;
            pair = (pair.1, Self::difference(pair.0, pair.1));
        }
        for step in 0..4 * 55 {
            let i = step % 55;
            ring[i] = Self::difference(ring[i], ring[(i + 31) % 55]);
        }
        Self { ring, cursor: 0 }
    }

    fn draw(&mut self, count: u32) -> u32 {
        let i = self.cursor;
        let sample = Self::difference(self.ring[i], self.ring[(i + 21) % 55]).min(i32::MAX - 1);
        self.ring[i] = sample;
        self.cursor = (i + 1) % 55;
        (f64::from(sample) * (1.0 / f64::from(i32::MAX)) * f64::from(count)) as u32
    }
}
fn blinking(
    actor: &Actor,
    name: &str,
    first: u32,
    last: u32,
    lo: u32,
    hi: u32,
    seed: i32,
) -> Result<Plan> {
    ensure!(
        last >= first + BLINK,
        "まばたきには 5 F 以上の範囲が必要です"
    );
    let keys = actor.motion.faces.get(name).map_or(&[][..], Vec::as_slice);
    let mut rng = Intervals::new(seed);
    let mut at = first + rng.draw((last - first - BLINK + 1).min(lo));
    let mut onsets = Vec::new();
    let mut skipped = 0;
    let mut after = keys.partition_point(|k| k.frame < at);
    while at + BLINK <= last {
        while after < keys.len() && keys[after].frame < at {
            after += 1
        }
        let protected = after > 0 && keys[after - 1].value != 0.
            || keys
                .get(after)
                .is_some_and(|k| k.frame <= at + BLINK || k.value != 0.);
        if protected {
            skipped += 1;
        } else {
            onsets.push(at);
        }
        at += lo + rng.draw(hi - lo + 1);
    }
    ensure!(
        !onsets.is_empty(),
        "登録できる区間がありません（{skipped}回保護）。範囲やシードを変更してください"
    );
    Ok(Plan {
        count: onsets.len() * 3,
        earliest: onsets[0],
        latest: onsets[onsets.len() - 1] + BLINK,
        change: Change::Blinks {
            target: name.to_owned(),
            onsets,
            skipped,
        },
    })
}
impl Plan {
    fn preview_summary(&self, d: &Document) -> String {
        let mut text = self.summary(d);
        if let Change::Blinks { onsets, .. } = &self.change {
            let (prefix, separator, more) = if d.english_ui {
                ("\nStarts at ", ", ", " …")
            } else {
                ("\n開始位置　", "、", " ほか")
            };
            text.push_str(prefix);
            for (n, start) in onsets.iter().take(5).enumerate() {
                if n != 0 {
                    text.push_str(separator);
                }
                text.push_str(&start.to_string());
            }
            text.push_str(" F");
            if onsets.len() > 5 {
                text.push_str(more);
            }
        }
        text
    }

    fn summary(&self, d: &Document) -> String {
        let count = self.count;
        let first = self.earliest;
        let last = self.latest;
        let unit = if count == 1 { "key" } else { "keys" };
        let mut text = match &self.change {
            Change::Blinks {
                onsets, skipped, ..
            } if d.english_ui => {
                let blink = if onsets.len() == 1 { "blink" } else { "blinks" };
                format!("{} {blink} · {count} {unit} · {skipped} skipped", onsets.len())
            }
            Change::Blinks {
                onsets, skipped, ..
            } => format!("{} 回・追加 {count} キー・保護 {skipped} 回", onsets.len()),
            Change::Panel(rows, delta) if d.english_ui => format!(
                "{} {} · {count} {unit} {} {first}–{last} F",
                rows.len(),
                if rows.len() == 1 { "track" } else { "tracks" },
                if delta.is_some() { "→" } else { "at" }
            ),
            Change::Panel(rows, Some(_)) => format!(
                "{} トラック・{count} キー → {first} ～ {last} F",
                rows.len()
            ),
            Change::Panel(rows, None) => format!("{} トラック・{count} キーを削除", rows.len()),
        };
        if last > d.scene.end {
            text += &if d.english_ui {
                format!("\nExtend project to {last} F")
            } else {
                format!("\n最終フレームを {last} F まで延長")
            };
        }
        text
    }
    fn apply(self, d: &mut Document) -> Result<()> {
        ensure!(
            !d.has_drafts() && !d.has_clip_draft(),
            "未反映のポーズやクリップを登録するか破棄してください"
        );
        let mut before = d.snapshot_tracks(std::iter::empty());
        let actor = d.actor;
        let mut group = BTreeMap::<Target, BTreeSet<u32>>::new();
        let track = |name: &str| Target::Face(actor, name.to_owned());
        match self.change {
            Change::Panel(rows, delta) => {
                let faces = &mut d.scene.actors[actor].motion.faces;
                // Snapshot all affected lanes before writing. No destination
                // can collide with a stationary key after panel_plan succeeds.
                for row in &rows {
                    let keys = faces
                        .get(&row.name)
                        .context("編集する表情キーがありません")?;
                    before
                        .channels
                        .push((track(&row.name), Keys::Face(keys.clone())));
                }
                let mut ranges = BTreeMap::new();
                for row in rows {
                    let keys = faces.get_mut(&row.name).unwrap();
                    let target = track(&row.name);
                    ranges.insert(
                        target.clone(),
                        keys[row.keys.start].frame..=keys[row.keys.end - 1].frame,
                    );
                    if let Some(offset) = delta {
                        let mut moved = BTreeSet::new();
                        for k in &mut keys[row.keys] {
                            k.frame = k.frame.saturating_add_signed(offset);
                            moved.insert(k.frame);
                        }
                        keys.sort_unstable_by_key(|k| k.frame);
                        group.insert(target, moved);
                    } else {
                        keys.drain(row.keys);
                    }
                }
                d.map_clip_times(|t, f| {
                    if ranges.get(t).is_some_and(|r| r.contains(&f)) {
                        delta.and_then(|amount| f.checked_add_signed(amount))
                    } else {
                        Some(f)
                    }
                });
            }
            Change::Blinks { target, onsets, .. } => {
                let t = track(&target);
                before.remember(&d.scene, t.clone(), t.read(&d.scene));
                let keys = d.scene.actors[actor].motion.faces.entry(target).or_default();
                let mut inserted = BTreeSet::new();
                for start in onsets {
                    for (frame, value) in [(start, 0.), (start + 2, 1.), (start + BLINK, 0.)] {
                        keys.push(FaceKey { frame, value });
                        inserted.insert(frame);
                    }
                }
                keys.sort_unstable_by_key(|k| k.frame);
                group.insert(t, inserted);
            }
        }
        if let Some(i) = before.channels.iter().position(|(t, _)| *t == d.target) {
            before.channels.swap(0, i);
        } else {
            before.selection.clear();
        }
        let active = before.channels[0].0.clone();
        d.timeline.reveal_assignment(false);
        d.choose(active);
        // Both bulk edits and generated blinks reveal their expression rows,
        // even for a single channel or a deletion with no remaining selection.
        d.reveal_face_rows();
        d.sel = group.get(&d.target).cloned().unwrap_or_default();
        d.timeline.group = group.into();
        d.extend(self.latest);
        d.commit(before);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{Change, DELTA, END, MAX_GAP, MIN_GAP, Mode, START, State};
    use crate::edit::Document;
    use crate::motion::FaceKey;
    use anyhow::Result;

    fn sample() -> Document {
        let mut scene = crate::test_scene::scene();
        scene.end = 120;
        let mut d = Document::new(scene, None);
        d.actor = 0;
        d
    }
    #[test]
    fn direct_face_actions_override_the_selected_morph_only_in_the_draft() -> Result<()> {
        let mut d = sample();
        d.choose(crate::track::Target::Face(0, "あ".into()));
        d.set_range(11, 33);
        let revision = d.changed;
        let eye = State::open_part(&d, Mode::Shift, 2)?;
        assert_eq!(eye.part, 2);
        assert_eq!((&*eye.fields[START], &*eye.fields[END]), ("11", "33"));
        for part in 1..=3 {
            let draft = State::open_part(&d, Mode::Delete, part)?;
            assert_eq!(draft.part, part);
            assert_eq!((&*draft.fields[START], &*draft.fields[END]), ("0", "120"));
        }
        assert!(State::open_part(&d, Mode::Shift, 1).is_err());
        assert_eq!(d.changed, revision);
        assert_eq!(d.target, crate::track::Target::Face(0, "あ".into()));
        Ok(())
    }

    #[test]
    fn batch_shift_and_delete_are_atomic_and_protect_zero() -> Result<()> {
        let mut d = sample();
        d.scene.actors[0].motion.faces.insert(
            "あ".into(),
            [0, 10, 11, 20]
                .map(|frame| FaceKey { frame, value: 0.5 })
                .to_vec(),
        );
        let original = d.scene.actors[0].motion.faces.clone();
        d.mmd_keys = true;
        let mut edit = State::open(&d, Mode::Shift)?;
        edit.part = 3;
        edit.fields[START] = "0".into();
        edit.fields[END] = "11".into();
        assert!(edit.prepare(&d).is_err());
        edit.fields[START] = "10".into();
        edit.fields[DELTA] = "9".into();
        assert!(edit.prepare(&d).is_err());
        assert_eq!(d.scene.actors[0].motion.faces, original);
        edit.fields[DELTA] = "1".into();
        edit.prepare(&d)?.apply(&mut d)?;
        assert!(d.timeline.mode == crate::sheet::Mode::Overview);
        assert_eq!(d.timeline.group_count(), 2);
        let faces = &d.scene.actors[0].motion.faces;
        assert_eq!(
            faces["あ"].iter().map(|k| k.frame).collect::<Vec<_>>(),
            [0, 11, 12, 20]
        );
        assert_eq!(faces["まばたき"], original["まばたき"]);
        d.history(false);
        assert_eq!(d.scene.actors[0].motion.faces, original);
        let mut remove = State::open(&d, Mode::Delete)?;
        remove.part = 3;
        assert!(remove.prepare(&d).is_err());
        remove.fields[START] = "1".into();
        remove.prepare(&d)?.apply(&mut d)?;
        assert!(d.timeline.mode == crate::sheet::Mode::Overview);
        assert!(d.target == crate::track::Target::Face(0, "あ".to_owned()));
        assert!(d.sel.is_empty() && d.timeline.group.is_empty());
        assert_eq!(d.scene.actors[0].motion.faces["あ"].len(), 1);
        d.history(false);
        assert_eq!(d.scene.actors[0].motion.faces, original);
        Ok(())
    }
    #[test]
    fn batch_blinks_match_wpf_seed_and_gap_limits() -> Result<()> {
        let mut d = sample();
        d.scene.actors[0].motion.faces.remove("まばたき");
        let mut edit = State::open(&d, Mode::Blink)?;
        edit.fields[END] = "3600".into();
        for (seed, first, count, last) in [
            (42, [40, 112, 183, 290, 365], 37, 3545),
            (-42, [40, 112, 183, 290, 365], 37, 3545),
            (i32::MIN, [43, 177, 306, 416, 494], 32, 3526),
            (i32::MAX - 1, [12, 119, 185, 276, 404], 32, 3471),
        ] {
            edit.fields[super::SEED] = seed.to_string();
            let Change::Blinks { onsets, .. } = edit.prepare(&d)?.change else {
                unreachable!()
            };
            assert_eq!(onsets.len(), count);
            assert_eq!(&onsets[..5], &first);
            assert_eq!(onsets.last(), Some(&last));
        }
        edit.fields[super::SEED] = "42".into();
        d.english_ui = false;
        assert!(edit.preview(&d).1.ends_with("開始位置　40、112、183、290、365 F ほか"));
        Ok(())
    }

    #[test]
    fn batch_blinks_repeat_without_disturbing_existing_eyes() -> Result<()> {
        let mut d = sample();
        let before = d.scene.actors[0].motion.faces.clone();
        let mut edit = State::open(&d, Mode::Blink)?;
        edit.fields[START] = "10".into();
        edit.fields[END] = "83".into();
        edit.fields[MIN_GAP] = "10".into();
        edit.fields[MAX_GAP] = "16".into();
        let sequence = || -> Result<Vec<u32>> {
            let Change::Blinks { onsets, .. } = edit.prepare(&d)?.change else {
                unreachable!()
            };
            Ok(onsets)
        };
        let starts = sequence()?;
        assert_eq!(starts, sequence()?);
        d.english_ui = false;
        let positions = starts.iter().take(5).map(u32::to_string).collect::<Vec<_>>();
        let (ok, preview) = edit.preview(&d);
        assert!(ok && preview.contains(&format!("開始位置　{} F", positions.join("、"))));
        assert_eq!(preview.ends_with(" ほか"), starts.len() > 5);
        assert!(
            starts
                .iter()
                .all(|&at| at >= 10 && at + 5 <= 83 && (at + 5 < 18 || at > 25))
        );
        edit.prepare(&d)?.apply(&mut d)?;
        assert!(d.timeline.mode == crate::sheet::Mode::Overview);
        assert_eq!(d.timeline.group_count(), starts.len() * 3);
        let keys = &d.scene.actors[0].motion.faces["まばたき"];
        assert_eq!(keys.len(), before["まばたき"].len() + starts.len() * 3);
        assert!(before["まばたき"].iter().all(|k| keys.contains(k)));
        assert!(
            starts
                .iter()
                .all(|at| keys.iter().any(|k| k.frame == at + 2 && k.value == 1.))
        );
        d.history(false);
        assert_eq!(d.scene.actors[0].motion.faces, before);
        Ok(())
    }
}
