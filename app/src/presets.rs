//! Name-based, model-independent presets. Saving a preset never writes a model,
//! a motion, or the scene. Applying one only changes the active document.
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    env, fs,
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use crate::{
    clips::{Lane, Placement, StudioClip},
    edit::Document,
    motion::{BoneKey, FaceKey},
    scene,
};

const LIMIT: u32 = 1_000_000;
const MAX_BYTES: u64 = 64 << 20;
#[path = "preset_thumbnail.rs"]
mod thumbnail;
const BLINK: &str = "670d387f-a9f8-4ad5-899c-36d87fe4e15a";

pub(crate) fn is_blink(c: &StudioClip) -> bool {
    c.id.eq_ignore_ascii_case(BLINK) && matches!(c.lanes.as_slice(), [Lane::Face { .. }])
}

pub(crate) fn blink_label(name: &str) -> bool {
    matches!(name, "まばたき" | "瞬き") || name.eq_ignore_ascii_case("blink")
}

pub(crate) fn scaled_duration(frames: u32, speed: f32) -> u32 {
    if frames == 0 || speed == 1. {
        frames
    } else {
        (frames as f64 / speed as f64).round().max(1.) as u32
    }
}

pub(crate) fn blink() -> Result<Item> {
    let clip = StudioClip {
        layer: None,
        actor: 0,
        id: BLINK.into(),
        name: "目ぱち・ゆっくり".into(),
        link: None,
        start: 0,
        duration: 8,
        anchor: 2,
        gain: 1.,
        envelope: false,
        text: String::new(),
        lanes: vec![Lane::Face {
            name: "まばたき".into(),
            keys: [(0, 0.), (2, 1.), (3, 1.), (8, 0.)]
                .into_iter()
                .map(|(frame, value)| FaceKey { frame, value })
                .collect(),
        }],
        lyrics: None,
    };
    from_clip(
        clip,
        "M3WE".to_owned(),
        "目 まばたき 目ぱち".to_owned(),
        false,
    )
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Kind {
    Pose,
    Face,
    Eyes,
}

#[derive(Clone, Debug)]
pub struct Item {
    pub name: String,
    pub summary: String,
    // A placement choice lasts only for this open library. Never serialize
    // it into the original preset when changing its name or favorite flag.
    pub(crate) placement_anchor: PlacementAnchor,
    // Per-application adjustments live on the library entry, never in the saved preset.
    pub(crate) trial_duration: Option<u32>,
    pub(crate) trial_gain: Option<f32>,
    data: Arc<Preset>,
    search: Arc<str>,
    thumbnail: Arc<std::sync::Mutex<Option<thumbnail::Cached>>>,
    // Cache only the source-wide result. A partial preview may omit lanes.
    timing: Arc<std::sync::Mutex<Option<(u32, Option<TimingIssue>)>>>,
    // Only a preset loaded from this library can be replaced. Imported data
    // cannot supply a destination path in its serialized metadata.
    origin: Option<Arc<Origin>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TimingIssue {
    Keys(u32),
    Note(u32),
    TooLong,
}

impl TimingIssue {
    pub(crate) fn message(self, frames: u32, en: bool) -> String {
        match (self, en) {
            (Self::Keys(at), false) => format!("{frames} F では +{at} F にキーが重なります"),
            (Self::Keys(at), true) => format!("At {frames} F, keys overlap at +{at} F"),
            (Self::Note(at), false) => format!("{frames} F では +{at} F の発音が 0 F になります"),
            (Self::Note(at), true) => format!("At {frames} F, the sound at +{at} F has no duration"),
            (Self::TooLong, false) => "長さが 1,000,000 F を超えています".into(),
            (Self::TooLong, true) => "Length exceeds 1,000,000 F".into(),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum PlacementAnchor {
    Start,
    #[default]
    Saved,
    End,
    Preview { frame: u32, duration: u32 },
}
impl PlacementAnchor {
    pub(crate) fn frame(self, saved: u32, length: u32) -> u32 {
        match self {
            Self::Start => 0,
            Self::Saved => saved.min(length),
            Self::End => length,
            Self::Preview { frame, duration } => {
                scaled_frame(frame.min(duration), duration, length)
            }
        }
    }
}

// The preview itself is clamped to the timeline, but placement must preserve
// the chosen anchor. Offer only alternatives that keep the whole motion in range.
pub(crate) fn placement_advice(frame: u32, frames: u32, anchor: u32, en: bool, choices: bool) -> Option<String> {
    if frames > LIMIT { return Some(TimingIssue::TooLong.message(frames, en)); }
    let last = LIMIT - frames + anchor;
    if frame < anchor {
        return Some(match (en, choices && frame <= LIMIT - frames) {
            (false, true) => format!("開始が 0 F より前です。「先頭」を選ぶと {frame} F から配置できます"),
            (true, true) => format!("Starts before 0 F. Choose Start to begin at {frame} F."),
            (false, false) => format!("開始が 0 F より前です。基準位置を {frame} F にすると 0 F から配置できます"),
            (true, false) => format!("Starts before 0 F. Set the anchor to {frame} F to begin at 0 F."),
        });
    }
    if frame > last {
        let offset = frame - (LIMIT - frames);
        return Some(match (en, choices && frame >= frames) {
            (false, true) => format!("終了が上限を超えます。「末尾」を選ぶと {frame} F で終わります"),
            (true, true) => format!("Ends past the limit. Choose End to finish at {frame} F."),
            (false, false) => format!("終了が上限を超えます。基準位置を {offset} F にすると上限に収まります"),
            (true, false) => format!("Ends past the limit. Set the anchor to {offset} F to fit."),
        });
    }
    None
}

pub(crate) fn scaled_frame(frame: u32, from: u32, to: u32) -> u32 {
    if from == 0 {
        return 0;
    }
    ((frame as u64 * to as u64 + from as u64 / 2) / from as u64) as u32
}

#[derive(Debug)]
struct Origin {
    path: PathBuf,
    digest: [u8; 32],
    replaces: Option<[u8; 32]>,
}

impl Origin {
    // Serialize the final check and the operation for both edits and removals,
    // including simultaneous saves from different project tabs.
    fn change(&self, publish: impl FnOnce(&Path) -> Result<()>) -> Result<()> {
        static PUBLISH: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = PUBLISH
            .lock()
            .map_err(|_| anyhow::anyhow!("ライブラリの更新が中断されました"))?;
        ensure!(
            self.path.extension().is_some_and(|x| x == "m3preset"),
            "更新元のファイル形式が異なります"
        );
        let target = crate::project::local(&self.path, false)?;
        let mut options = fs::OpenOptions::new();
        options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.share_mode(0);
        }
        let source = options
            .open(&target)
            .context("他のアプリが更新元を使用中か、ファイルが移動されました")?;
        let mut current = Vec::new();
        (&source).take(MAX_BYTES + 1).read_to_end(&mut current)?;
        ensure!(
            current.len() as u64 <= MAX_BYTES
                && crate::model::pmd_digest(&current) == Some(self.digest),
            "プリセットが変更されました。ライブラリを再読み込みしてください"
        );
        // The exclusive handle must be closed before renaming on Windows.
        drop(source);
        publish(&target)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Preset {
    version: u32,
    #[serde(default)]
    vmd_fields: bool,
    model: String,
    #[serde(default)]
    title: String,
    kind: Kind,
    anchor: u32,
    bones: BTreeMap<String, BoneKey>,
    faces: BTreeMap<String, Vec<FaceKey>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    clip: Option<StudioClip>,
    #[serde(default)]
    tags: String,
    #[serde(default)]
    favorite: bool,
}

/// Borrow the active model's names once per panel render. A large library
/// often stores dozens of whole skeletons for a single character.
#[derive(Default)]
pub(crate) struct Compatibility<'a> {
    model: Option<&'a crate::model::Model>,
    vmd: std::cell::OnceCell<crate::motion::VmdNames<'a>>,
    bones: HashSet<&'a str>,
    faces: HashMap<&'a str, u8>,
    duplicates: HashSet<(bool, &'a str)>,
    blink: Option<&'a str>,
}

pub(crate) struct Fit<'a> {
    pub(crate) total: usize,
    pub(crate) unmatched: Vec<&'a str>,
}

impl Fit<'_> {
    pub(crate) fn matched(&self) -> usize {
        self.total - self.unmatched.len()
    }
}

pub(crate) struct LibrarySearch {
    terms: Vec<String>,
    blink: Option<String>,
}

impl LibrarySearch {
    pub(crate) fn new(text: &str, blink_target: Option<&str>) -> Self {
        let terms = text.split_whitespace().map(str::to_lowercase).collect::<Vec<_>>();
        let blink = if terms.is_empty() { None } else { blink_target.map(str::to_lowercase) };
        Self { terms, blink }
    }

    pub(crate) fn matches(&self, item: &Item) -> bool {
        // A blink can target a different morph on each model. Keep this
        // local to the current library, leaving the saved index untouched.
        self.terms.iter().all(|term| {
            item.search.contains(term)
                || self.blink.as_ref().is_some_and(|name| name.contains(term))
                    && item.source_clip().is_some_and(is_blink)
        })
    }
}

// Compare source labels, not suffixes added to distinguish duplicate tracks.
// Keep the original morph identifier for preview, placement and motion export.
pub(crate) fn automatic_blink(model: &crate::model::Model) -> Option<usize> {
    let normalizer = icu_normalizer::ComposingNormalizer::new_nfkc();
    let mut candidates = model.morphs.iter().enumerate().filter(|&(index, morph)| {
        if morph.panel != 2 {
            return false;
        }
        let normalized = normalizer.normalize(model.face_source(index));
        let name = normalized.trim();
        blink_label(name)
    });
    let (index, _) = candidates.next()?;
    candidates.next().is_none().then_some(index)
}

impl<'a> Compatibility<'a> {
    pub(crate) fn new(doc: &'a Document) -> Self {
        let Some(actor) = doc
            .scene
            .actors
            .get(doc.actor)
            .filter(|a| a.accessory.is_empty())
        else {
            return Self::default();
        };
        // Follow StudioClip::compatible, which compares the names actually in
        // the editor. A disambiguated PMM name such as "笑い [3]" stays valid.
        let model = &actor.model;
        let mut bones = HashSet::with_capacity(model.bones.len());
        let mut faces = HashMap::with_capacity(model.morphs.len());
        let mut duplicates = HashSet::new();
        for bone in &model.bones {
            if !bones.insert(bone.name.as_str()) {
                duplicates.insert((false, bone.name.as_str()));
            }
        }
        for morph in &model.morphs {
            if faces.insert(morph.name.as_str(), morph.panel).is_some() {
                duplicates.insert((true, morph.name.as_str()));
            }
        }
        // Only a unique, addressable eye is safe to bind automatically.
        // Choosing the first candidate can silently turn a wink into a blink.
        let automatic = automatic_blink(model)
            .map(|i| model.morphs[i].name.as_str())
            .filter(|name| !duplicates.contains(&(true, *name)));
        let mut result = Self {
            model: Some(model),
            vmd: Default::default(),
            blink: automatic,
            bones,
            faces,
            duplicates,
        };
        if let Some((owner, name)) = &doc.clip_state.blink_choice
            && model.actor_guid.as_ref() == Some(owner)
            && result.eyes().any(|(_, eye)| eye == name.as_str())
        {
            result.blink = Some(name.as_str());
        }
        result
    }

    pub(crate) fn blink_target(&self) -> Option<&'a str> {
        self.blink
    }

    pub(crate) fn eyes(&self) -> impl Iterator<Item = (usize, &'a str)> + '_ {
        self.model.into_iter().flat_map(|m| m.morphs.iter().enumerate())
            .filter(|(_, m)| m.panel == 2 && !m.name.is_empty()
                && !self.duplicates.contains(&(true, m.name.as_str())))
            .map(|(index, m)| (index, m.name.as_str()))
    }
    fn field(&self, lane: &Lane) -> Option<&'a str> {
        let model = self.model?;
        self.vmd
            .get_or_init(|| crate::motion::VmdNames::new(model))
            .lookup(matches!(lane, Lane::Face { .. }), lane.name())
    }
    fn accepts(&self, item: &Item, lane: &Lane) -> bool {
        if item.data.vmd_fields {
            return self.field(lane).is_some();
        }
        match lane {
            Lane::Bone { name, .. } => self.bones.contains(name.as_str()),
            Lane::Face { name, .. } => self
                .faces
                .get(name.as_str())
                .is_some_and(|p| item.is_clip() || allowed(item.kind(), *p)),
        }
    }
    fn resolves(&self, item: &Item, lane: &Lane, blink: bool) -> bool {
        let name = if blink {
            self.blink
        } else if item.data.vmd_fields {
            self.field(lane)
        } else {
            self.accepts(item, lane).then_some(lane.name())
        };
        let face = matches!(lane, Lane::Face { .. });
        name.is_some_and(|name| !self.duplicates.contains(&(face, name)))
    }
    pub(crate) fn fit<'i>(&self, item: &'i Item) -> Fit<'i> {
        let data = &item.data;
        if let Some(clip) = &data.clip {
            let blink = is_blink(clip);
            return Fit {
                total: clip.lanes.len(),
                unmatched: clip
                    .lanes
                    .iter()
                    .filter(|lane| !self.resolves(item, lane, blink))
                    .map(Lane::name)
                    .collect(),
            };
        }
        let bones = data.bones.keys().filter(|b| !self.bones.contains(b.as_str()));
        let faces = data.faces.keys().filter(|f| {
            !self.faces.get(f.as_str()).is_some_and(|panel| allowed(data.kind, *panel))
        });
        Fit {
            total: data.bones.len() + data.faces.len(),
            unmatched: bones.chain(faces).map(String::as_str).collect(),
        }
    }
    pub(crate) fn count(&self, item: &Item) -> (usize, usize) {
        let fit = self.fit(item);
        (fit.matched(), fit.total)
    }

    // Construct the full description on hover, never while scanning the list.
    pub(crate) fn description(&self, item: &Item, en: bool) -> String {
        let fit = self.fit(item);
        let separator = if en { ", " } else { "、" };
        let mut lines = vec![item.name.clone()];
        if !item.tags().is_empty() {
            lines.push(item.tags().to_owned());
        }
        let names = match item.source_clip() {
            Some(clip) if is_blink(clip) => vec![
                self.blink.unwrap_or(if en { "Unassigned" } else { "未割当" }),
            ],
            Some(clip) => clip.lanes.iter().take(6).map(Lane::name).collect(),
            None => item.data.bones.keys().chain(item.data.faces.keys())
                .take(6).map(String::as_str).collect(),
        };
        let mut channels = names.join(separator);
        if fit.total > names.len() {
            channels.push_str(&format!("  +{}", fit.total - names.len()));
        }
        let label = if en { "Matched" } else { "一致" };
        lines.push(format!("{label} {}/{}    {channels}", fit.matched(), fit.total));
        if !fit.unmatched.is_empty() && !item.source_clip().is_some_and(is_blink) {
            let label = if en { "Missing or ambiguous" } else { "不足・同名" };
            let shown = fit.unmatched.len().min(6);
            let mut missing = fit.unmatched[..shown].join(separator);
            if shown < fit.unmatched.len() {
                missing.push_str(&format!("  +{}", fit.unmatched.len() - shown));
            }
            lines.push(format!("{label}    {missing}"));
        }
        lines.join("\n")
    }
}

impl Item {
    fn new(name: String, summary: String, data: Preset) -> Self {
        // Index channel names, not individual keys. Searches run on every
        // visible library frame, including playback and preview scrubbing.
        let mut search = String::new();
        let mut add = |text: &str| {
            search.push_str(&text.to_lowercase());
            search.push('\0');
        };
        add(&name);
        add(&data.model);
        add(&data.tags);
        if let Some(clip) = &data.clip {
            add(&clip.text);
            for lane in &clip.lanes {
                add(lane.name())
            }
        }
        for channel in data.bones.keys().chain(data.faces.keys()) {
            add(channel)
        }
        Self {
            name,
            summary,
            placement_anchor: PlacementAnchor::Saved,
            trial_duration: None,
            trial_gain: None,
            data: Arc::new(data),
            search: search.into(),
            thumbnail: Default::default(),
            timing: Default::default(),
            origin: None,
        }
    }
    pub(crate) fn same_data(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.data, &other.data)
    }

    /// The payload is reparsed after a catalog write. Pointer identity and row
    /// numbers both change, especially when switching the favorite flag.
    pub(crate) fn same_entry(&self, other: &Self) -> bool {
        match (&self.origin, &other.origin) {
            (Some(a), Some(b)) => a.path == b.path,
            _ => self.link_id().is_some() && self.link_id() == other.link_id(),
        }
    }

    pub(crate) fn link_id(&self) -> Option<&str> {
        self.data.clip.as_ref().map(|c| c.id.as_str())
    }
    pub(crate) fn linked_placements<'a>(
        &'a self,
        d: &'a Document,
    ) -> impl Iterator<Item = &'a StudioClip> {
        let id = self.link_id();
        d.clips.iter().filter(move |clip| id.is_some_and(|id| clip.linked_to(id)))
    }
    pub(crate) fn is_source_of(&self, clip: &StudioClip) -> bool {
        self.link_id().is_some_and(|id| clip.linked_to(id))
    }
    pub(crate) fn source_clip(&self) -> Option<&StudioClip> {
        self.data.clip.as_ref()
    }
    pub(crate) fn can_update(&self) -> bool {
        self.origin.is_some()
            && !self
                .link_id()
                .is_some_and(|id| id.eq_ignore_ascii_case(BLINK))
    }
    pub(crate) fn revision(&self, d: &Document, mut source: StudioClip) -> Result<Item> {
        ensure!(self.can_update(), "このプリセットは変更できません");
        let actor = d
            .scene
            .actors
            .get(source.actor)
            .filter(|a| a.accessory.is_empty())
            .context("対象のモデルを選んでください")?;
        source.name.clone_from(&self.name);
        source.id = self.link_id().map_or_else(crate::clips::id, str::to_owned);
        let next = from_clip(
            source,
            actor.model.name.clone(),
            self.tags().to_owned(),
            self.favorite(),
        )?;
        self.prepare_revision(next)
    }
    pub(crate) fn original_gain(&self) -> f32 {
        self.data.clip.as_ref().map_or(1., |clip| clip.gain)
    }

    pub(crate) fn trial_strength(&self, multiplier: f32) -> f32 {
        self.trial_gain.map_or_else(
            || (self.original_gain() * multiplier).clamp(0., 10.),
            |percent| percent / 100.,
        )
    }
    pub(crate) fn properties(
        &self,
        title: &str,
        tags: &str,
        favorite: bool,
        anchor: u32,
        gain: f32,
        duration: u32,
    ) -> Result<Item> {
        ensure!(self.can_update(), "このプリセットは変更できません");
        let title = title.trim();
        let tags = tags.trim();
        ensure!(
            !title.is_empty() && title.len() <= 4096 && !title.chars().any(char::is_control),
            "プリセット名を確認してください"
        );
        ensure!(
            tags.len() <= 16384 && !tags.chars().any(char::is_control),
            "タグを確認してください"
        );
        // Retain source format, VMD field resolution and category. Updating
        // tags must not reclassify an existing face preset as an eye preset.
        let mut data = self.data.as_ref().clone();
        data.title = title.to_owned();
        data.tags = tags.to_owned();
        data.favorite = favorite;
        if let Some(clip) = &mut data.clip {
            ensure!(
                duration <= LIMIT,
                "長さは 0 ～ 1,000,000 F で指定してください"
            );
            ensure!(anchor <= duration, "基準位置は 0 F から終了までの範囲です");
            ensure!(
                (0.0..=10.0).contains(&gain),
                "強さは 0 ～ 1000 % で指定してください"
            );
            clip.stretch(duration)?;
            clip.anchor = anchor;
            data.anchor = anchor;
            clip.name.clone_from(&data.title);
            clip.set_gain(gain);
        } else {
            let (lo, hi, original) = self.span();
            ensure!(
                duration == hi - lo && anchor == original - lo && gain == 1.,
                "旧形式のプリセットでは名前・タグ・お気に入りのみ変更できます"
            );
        }
        self.prepare_revision(data.item()?)
    }
    fn prepare_revision(&self, mut next: Item) -> Result<Item> {
        let old = self
            .origin
            .as_ref()
            .context("ライブラリを再読み込みしてください")?;
        let bytes = serde_json::to_vec(next.data.as_ref())?;
        ensure!(bytes.len() as u64 <= MAX_BYTES, "プリセットが大きすぎます");
        next.origin = Some(Arc::new(Origin {
            path: old.path.clone(),
            digest: crate::model::pmd_digest(&bytes).context("保存内容の照合に失敗しました")?,
            replaces: Some(old.digest),
        }));
        Ok(next)
    }
    pub(crate) fn write_revision(&self, next: &Item) -> Result<()> {
        ensure!(
            self.can_update() && next.can_update(),
            "このプリセットは変更できません"
        );
        let old = self.origin.as_ref().context("更新元がありません")?;
        let new = next.origin.as_ref().context("保存元がありません")?;
        ensure!(
            new.path == old.path
                && new.replaces == Some(old.digest)
                && old.path.extension().is_some_and(|x| x == "m3preset")
                && self.link_id().is_none_or(|id| next.link_id() == Some(id)),
            "更新するプリセットが異なります"
        );
        let bytes = serde_json::to_vec(next.data.as_ref())?;
        ensure!(
            bytes.len() as u64 <= MAX_BYTES && crate::model::pmd_digest(&bytes) == Some(new.digest),
            "更新の確認後に内容が変わりました"
        );
        let target = crate::project::local(&old.path, false)?;
        let temp = target.with_file_name(format!(
            ".m3preset-{}-{}.tmp",
            std::process::id(),
            crate::clips::id()
        ));
        let mut staged = fs::OpenOptions::new();
        staged.write(true).create_new(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            staged.share_mode(0);
        }
        let mut file = staged
            .open(&temp)
            .context("更新用ファイルを作成できません")?;
        let result = (|| -> Result<()> {
            file.write_all(&bytes)?;
            file.sync_all()?;
            drop(bytes);
            old.change(|target| {
                drop(file);
                fs::rename(&temp, target).context("プリセットを置き換えられません")
            })
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temp);
        }
        result
    }
    pub(crate) fn remove_from_library(&self) -> Result<()> {
        ensure!(self.can_update(), "このプリセットは削除できません");
        let old = self
            .origin
            .as_ref()
            .context("削除するプリセットがありません")?;
        let removed = old.path.with_file_name(format!(
            ".m3preset-{}-{}.removed",
            std::process::id(),
            crate::clips::id()
        ));
        old.change(|target| {
            // Retain the exact bytes, outside the .m3preset index. Never
            // replace an existing file even if another writer chose the name.
            crate::project::publish_new(target, &removed).context("プリセットを退避できません")
        })
    }
    pub fn favorite(&self) -> bool {
        self.data.favorite
    }
    pub fn tags(&self) -> &str {
        &self.data.tags
    }
    pub fn is_clip(&self) -> bool {
        self.data.clip.is_some()
    }
    pub fn kind(&self) -> Kind {
        self.data.kind
    }
    // Library tabs overlap: a still expression is also a pose, and a motion
    // containing both bones and morphs must still appear under Expressions.
    pub(crate) fn in_category(&self, kind: Option<Kind>, moving: bool) -> bool {
        if moving {
            return self.duration() > 0;
        }
        match kind {
            None => true,
            Some(Kind::Pose) => self.duration() == 0,
            Some(Kind::Face) => {
                !self.data.faces.is_empty()
                    || self.source_clip().is_some_and(|clip| {
                        clip.lanes.iter().any(|lane| matches!(lane, Lane::Face { .. }))
                    })
            }
            Some(Kind::Eyes) => self.kind() == Kind::Eyes,
        }
    }
    pub(crate) fn duration(&self) -> u32 {
        let (lo, hi, _) = self.span();
        hi - lo
    }
    pub(crate) fn trial_frames(&self, speed: f32) -> u32 {
        self.trial_duration.unwrap_or_else(|| scaled_duration(self.duration(), speed))
    }
    /// Use the same integer rounding as StudioClip::stretch without cloning
    /// the motion on every draw or blocking a preview on missing tracks.
    pub(crate) fn timing_issue(&self, frames: u32, model: &Compatibility<'_>) -> Option<TimingIssue> {
        if frames > LIMIT {
            return Some(TimingIssue::TooLong);
        }
        let (lo, hi, _) = self.span();
        let duration = hi - lo;
        if frames >= duration {
            return None;
        }
        let scale = |f| scaled_frame(f, duration, frames);
        let check = |matched_only: bool| {
            if let Some(clip) = self.source_clip() {
                if let Some(region) = &clip.lyrics {
                    for n in &region.notes {
                        let at = scale(n.lo - clip.start);
                        if at == scale(n.hi - clip.start) {
                            return Some(TimingIssue::Note(at));
                        }
                    }
                }
                for lane in &clip.lanes {
                    if matched_only && !model.resolves(self, lane, is_blink(clip)) {
                        continue;
                    }
                    let mut last = None;
                    for i in 0..lane.len() {
                        let at = scale(lane.frame(i).unwrap());
                        if last == Some(at) {
                            return Some(TimingIssue::Keys(at));
                        }
                        last = Some(at);
                    }
                }
            } else {
                for (name, keys) in &self.data.faces {
                    if matched_only && !model.faces.get(name.as_str()).is_some_and(|p| allowed(self.kind(), *p)) {
                        continue;
                    }
                    for pair in keys.windows(2) {
                        let at = scale(pair[0].frame - lo);
                        if at == scale(pair[1].frame - lo) {
                            return Some(TimingIssue::Keys(at));
                        }
                    }
                }
            }
            None
        };
        let issue = {
            let mut cached = self.timing.lock().unwrap_or_else(|e| e.into_inner());
            if cached.as_ref().is_none_or(|(length, _)| *length != frames) {
                *cached = Some((frames, check(false)));
            }
            cached.as_ref().unwrap().1
        };
        if matches!(issue, Some(TimingIssue::Keys(_))) && !model.fit(self).unmatched.is_empty() {
            check(true)
        } else {
            issue
        }
    }
    pub(crate) fn placement_frame(&self, frames: u32) -> u32 {
        let (lo, hi, anchor) = self.span();
        self.placement_anchor.frame(scaled_frame(anchor - lo, hi - lo, frames), frames)
    }
    pub(crate) fn summary_for_duration(&self, frames: u32, english: bool) -> String {
        if let Some(clip) = self.source_clip().filter(|clip| clip.duration > 0) {
            let anchor = self.placement_anchor.frame(clip.retimed_frame(clip.anchor, frames), frames);
            let label = if english { "Anchor" } else { "基準" };
            format!("{}  ·  {label} +{anchor} F", self.summary)
        } else {
            self.summary.clone()
        }
    }
    pub fn model(&self) -> &str {
        &self.data.model
    }
    pub fn matches(&self, s: &str) -> bool {
        LibrarySearch::new(s, None).matches(self)
    }
    pub fn compatible(&self, d: &Document) -> (usize, usize) {
        Compatibility::new(d).count(self)
    }
    pub fn span(&self) -> (u32, u32, u32) {
        if let Some(clip) = &self.data.clip {
            return (0, clip.duration, clip.anchor);
        }
        let anchor = self.data.anchor;
        let lo = self
            .data
            .faces
            .values()
            .filter_map(|v| v.first().map(|k| k.frame))
            .min()
            .unwrap_or(anchor);
        let hi = self
            .data
            .faces
            .values()
            .filter_map(|v| v.last().map(|k| k.frame))
            .max()
            .unwrap_or(anchor);
        (lo.min(anchor), hi.max(anchor), anchor)
    }
}
pub(crate) struct PlotRow {
    pub name: String,
    pub count: usize,
    pub samples: Arc<[(u32, f32)]>,
    pub axis: Option<usize>,
    pub range: (f32, f32),
}

impl PlotRow {
    pub(crate) fn from_lane(lane: &Lane, strength: f32) -> Self {
        match lane {
            Lane::Face { name, keys } => Self::new(name, keys, None, |k| {
                (k.frame, (k.value * strength).clamp(0., 1.))
            }),
            Lane::Bone { name, keys, .. } => Self::bone(name, keys, strength),
        }
    }

    fn new<T>(
        name: &str, keys: &[T], axis: Option<usize>, value: impl Fn(&T) -> (u32, f32),
    ) -> Self {
        let samples = plot_samples(keys, value);
        let (low, high) = samples.iter().fold((0f32, 0f32), |(lo, hi), &(_, value)| {
            (lo.min(value), hi.max(value))
        });
        let range = (low, if axis.is_none() { high.max(1.) } else { high });
        Self { name: name.to_owned(), count: keys.len(), samples: samples.into(), axis, range }
    }

    pub(crate) fn fraction(&self, value: f32) -> f32 {
        let (low, high) = self.range;
        ((value - low) / (high - low).max(0.001)).clamp(0., 1.)
    }

    // Show a single, consistently signed component for the entire bone track.
    // A length would make opposite directions look like the same pose.
    fn bone(name: &str, keys: &[BoneKey], gain: f32) -> Self {
        let components = |k: &BoneKey| {
            let p = k.pos * gain;
            let q = if gain == 1. {
                k.rot
            } else {
                glam::Quat::IDENTITY.slerp(k.rot, gain).normalize()
            };
            let r = crate::scene::angles(q);
            [p.x, p.y, p.z, r.x.to_degrees(), r.y.to_degrees(), r.z.to_degrees()]
        };
        let mut peaks = [0f32; 6];
        for k in keys {
            for (peak, v) in peaks.iter_mut().zip(components(k)) {
                *peak = peak.max(v.abs());
            }
        }
        let axis = (1..6).fold(0, |a, b| if peaks[b] > peaks[a] { b } else { a });
        Self::new(name, keys, Some(axis), |k| (k.frame, components(k)[axis]))
    }

    pub(crate) fn axis_label(&self, english: bool) -> &'static str {
        match self.axis {
            Some(i) if english => ["X", "Y", "Z", "Rot X", "Rot Y", "Rot Z"][i],
            Some(i) => ["移動 X", "移動 Y", "移動 Z", "回転 X", "回転 Y", "回転 Z"][i],
            None if english => "Weight",
            None => "強さ",
        }
    }

    pub(crate) fn reading(&self, v: f32) -> String {
        match self.axis {
            None => format!("{:.1}%", v * 100.),
            Some(3..=5) => format!("{v:.2}°"),
            Some(_) => format!("{v:.2}"),
        }
    }
}

// Preserve both ends and short peaks that a fixed stride could step over.
pub(crate) fn plot_samples<T>(keys: &[T], value: impl Fn(&T) -> (u32, f32)) -> Vec<(u32, f32)> {
    const LIMIT: usize = 180;
    if keys.len() <= LIMIT {
        return keys.iter().map(value).collect();
    }
    let mut out = Vec::with_capacity(LIMIT);
    let inner = &keys[1..keys.len() - 1];
    out.push(value(&keys[0]));
    for chunk in inner.chunks(inner.len().div_ceil((LIMIT - 2) / 2)) {
        let mut low = value(&chunk[0]);
        let mut high = low;
        for k in &chunk[1..] {
            let p = value(k);
            if p.1 < low.1 { low = p; }
            if p.1 > high.1 { high = p; }
        }
        if low.0 > high.0 { std::mem::swap(&mut low, &mut high); }
        out.push(low);
        if low.0 != high.0 { out.push(high); }
    }
    out.push(value(&keys[keys.len() - 1]));
    out
}

struct Plots {
    source: std::sync::Weak<Preset>,
    strength: f32,
    rows: Arc<[PlotRow]>,
    focus: Option<(usize, u32, Arc<[(f32, f32)]>)>,
    figure: Option<thumbnail::PoseSample>,
}

// Every key is rounded to a whole frame when the preset is stretched.
// Use those same neighbours in both the graph and the skeleton preview.
fn source_frame<T>(
    keys: &[T], frame: impl Fn(&T) -> u32, scale: impl Fn(u32) -> u32, at: f32,
) -> f32 {
    if keys.is_empty() { return 0.; }
    let left = keys.partition_point(|k| scale(frame(k)) as f32 <= at);
    let a = frame(&keys[left.saturating_sub(1)]);
    let b = frame(&keys[left.min(keys.len() - 1)]);
    let t = (at - scale(a) as f32) / (scale(b) - scale(a)).max(1) as f32;
    a as f32 + (b - a) as f32 * t.clamp(0., 1.)
}

// The panel expands one preset at a time. Retain only its bounded samples,
// never the source curves of a library that has been closed or reloaded.
#[derive(Default)]
pub(crate) struct PlotCache(std::cell::RefCell<Option<Plots>>);

impl PlotCache {
    pub(crate) fn rows(&self, item: &Item, gain: f32) -> Arc<[PlotRow]> {
        let strength = item.trial_strength(gain);
        let source = Arc::downgrade(&item.data);
        if let Some(prior) = self.0.borrow().as_ref()
            && prior.strength == strength && prior.source.ptr_eq(&source)
        {
            return prior.rows.clone();
        }
        let face = |k: &FaceKey| (k.frame, (k.value * strength).clamp(0., 1.));
        let mut lines = Vec::new();
        for (name, keys) in &item.data.faces {
            lines.push(PlotRow::new(name, keys, None, face));
        }
        for (name, key) in &item.data.bones {
            lines.push(PlotRow::bone(name, std::slice::from_ref(key), strength));
        }
        if let Some(clip) = item.source_clip() {
            for lane in &clip.lanes {
                lines.push(PlotRow::from_lane(lane, strength));
            }
        }
        lines.retain(|r| r.count != 0);
        // Retain the clip's lane order when strength or playback speed changes.
        // The selected row must continue to refer to the same channel.
        let rows: Arc<[PlotRow]> = lines.into();
        *self.0.borrow_mut() = Some(Plots {
            source, strength, rows: rows.clone(), focus: None, figure: None,
        });
        rows
    }

    // Do the interpolation work only when the displayed track changes.
    // Moving the preview playhead reuses the plot and samples one value.
    pub(crate) fn focus(
        &self, item: &Item, gain: f32, index: usize, frames: u32, at: u32,
    ) -> (Arc<[(f32, f32)]>, f32) {
        let rows = self.rows(item, gain);
        let row = &rows[index];
        let mut cache = self.0.borrow_mut();
        let plot = cache.as_mut().unwrap();
        let (lo, hi, _) = item.span();
        let source = item.source_clip().and_then(|clip| clip.lanes.get(index));
        let strength = plot.strength;
        let scale = |f: u32| scaled_frame(f.saturating_sub(lo), hi - lo, frames);
        let value = |at: f32| {
            if let Some(Lane::Bone { keys, .. }) = source {
                let t = source_frame(keys, |k| k.frame, scale, at);
                let (p, q) = crate::scene::bone(keys, t);
                let axis = row.axis.unwrap();
                if axis < 3 {
                    p[axis] * strength
                } else {
                    let rot = glam::Quat::IDENTITY.slerp(q, strength).normalize();
                    crate::scene::angles(rot)[axis - 3].to_degrees()
                }
            } else if let Some(keys) = match source {
                Some(Lane::Face { keys, .. }) => Some(keys),
                _ => item.data.faces.get(&row.name),
            } {
                let t = source_frame(keys, |k| k.frame, scale, at);
                (crate::scene::face(keys, t) * strength).clamp(0., 1.)
            } else {
                row.samples[0].1
            }
        };
        let cursor = value(at as f32);
        if let Some((channel, duration, trace)) = &plot.focus
            && *channel == index && *duration == frames
        {
            return (trace.clone(), cursor);
        }
        let count = frames.clamp(1, 220);
        let mut points = (0..=count).map(|i| {
            let f = frames as f32 * i as f32 / count as f32;
            (f, value(f))
        }).collect::<Vec<_>>();
        // Retain short peaks even when the motion spans thousands of frames.
        points.extend(row.samples.iter().map(|&(f, v)| (scale(f) as f32, v)));
        points.sort_by(|a, b| a.0.total_cmp(&b.0));
        let trace: Arc<[(f32, f32)]> = points.into();
        plot.focus = Some((index, frames, trace.clone()));
        (trace, cursor)
    }
}

fn allowed(kind: Kind, panel: u8) -> bool {
    match kind {
        Kind::Pose => false,
        Kind::Face => panel != 3,
        Kind::Eyes => matches!(panel, 1 | 2),
    }
}

impl Preset {
    fn item(self) -> Result<Item> {
        if let Some(clip) = &self.clip {
            ensure!(
                self.version == 2
                    && self.bones.is_empty()
                    && self.faces.is_empty()
                    && clip.start == 0
                    && clip.anchor == self.anchor
                    && clip.link.is_none()
                    && self.tags.len() <= 16384
                    && !self.title.trim().is_empty(),
                "クリップの保存内容が不正です"
            );
            clip.validate()?;
            let labels = clip
                .lanes
                .iter()
                .take(3)
                .map(Lane::name)
                .collect::<Vec<_>>()
                .join("、");
            let more = if clip.lanes.len() > 3 { " ほか" } else { "" };
            let n = clip.lanes.iter().map(Lane::len).sum::<usize>();
            let summary = format!("{labels}{more}  ·  {} 項目  {n} キー", clip.lanes.len());
            return Ok(Item::new(self.title.clone(), summary, self));
        }
        ensure!(
            self.version == 1 && self.anchor <= LIMIT && !self.vmd_fields,
            "未対応のプリセットです"
        );
        let title = match self.kind {
            Kind::Pose => "ポーズ",
            Kind::Face => "表情",
            Kind::Eyes => "目・眉",
        };
        let (count, keys, names) = if self.kind == Kind::Pose {
            ensure!(
                self.faces.is_empty() && !self.bones.is_empty(),
                "キーのあるボーンがありません"
            );
            ensure!(
                self.bones.values().all(|b| b.frame == self.anchor
                    && b.pos.is_finite()
                    && (0.99..=1.01).contains(&b.rot.length_squared())),
                "ボーンの姿勢が不正です"
            );
            (
                self.bones.len(),
                self.bones.len(),
                self.bones.keys().take(3).cloned().collect::<Vec<_>>(),
            )
        } else {
            ensure!(
                self.bones.is_empty() && !self.faces.is_empty(),
                "対象の表情キーがありません"
            );
            ensure!(
                self.faces.values().all(|lane| !lane.is_empty()
                    && lane.iter().all(|k| k.frame <= LIMIT && k.value.is_finite())
                    && lane.windows(2).all(|pair| pair[0].frame < pair[1].frame)
                    && (self.kind == Kind::Eyes
                        || (lane.len() == 1 && lane[0].frame == self.anchor))),
                "表情の値またはフレームが不正です"
            );
            let mut visible: Vec<_> = self.faces.iter().collect();
            visible.sort_by_key(|(_, lane)| {
                std::cmp::Reverse((lane.iter().any(|k| k.value != 0.), lane.len()))
            });
            (
                self.faces.len(),
                self.faces.values().map(Vec::len).sum(),
                visible
                    .into_iter()
                    .take(3)
                    .map(|(n, _)| n.clone())
                    .collect(),
            )
        };
        let name = if self.title.trim().is_empty() {
            format!("{}  {}  {} F", self.model, title, self.anchor)
        } else {
            self.title.clone()
        };
        let extra = if count > 3 { " ほか" } else { "" };
        let summary = format!(
            "{}{}  ·  {} 項目  {} キー",
            names.join("、"),
            extra,
            count,
            keys
        );
        Ok(Item::new(name, summary, self))
    }
}

/// Use this for the save dialog as well as the actual save.
pub fn preview(d: &Document, kind: Kind) -> Result<Item> {
    let actor = d
        .scene
        .actors
        .get(d.actor)
        .context("モデルを選択してください")?;
    let mut data = Preset {
        version: 1,
        vmd_fields: false,
        clip: None,
        tags: String::new(),
        favorite: false,
        model: actor.model.name.clone(),
        title: String::new(),
        kind,
        anchor: d.frame,
        bones: BTreeMap::new(),
        faces: BTreeMap::new(),
    };
    if kind == Kind::Pose {
        for bone in &actor.model.bones {
            if d.has_drafts()
                && let Some(k) = d.draft.changes.get(&(d.actor, bone.name.clone()))
            {
                data.bones.insert(bone.name.clone(), k.clone());
                continue;
            }
            let Some(lane) = actor.motion.bones.get(&bone.name).filter(|v| !v.is_empty()) else {
                continue;
            };
            let (pos, rot) = scene::bone(lane, d.frame as f32);
            data.bones.insert(
                bone.name.clone(),
                BoneKey {
                    frame: d.frame,
                    pos,
                    rot,
                    curves: [scene::LINE; 4],
                    ..Default::default()
                },
            );
        }
    } else {
        for m in &actor.model.morphs {
            if !allowed(kind, m.panel) {
                continue;
            }
            if kind == Kind::Face
                && d.has_drafts()
                && let Some(&value) = d.draft.faces.get(&(d.actor, m.name.clone()))
            {
                data.faces.insert(
                    m.name.clone(),
                    vec![FaceKey {
                        frame: d.frame,
                        value,
                    }],
                );
                continue;
            }
            let Some(lane) = actor.motion.faces.get(&m.name).filter(|v| !v.is_empty()) else {
                continue;
            };
            let keys = if kind == Kind::Face {
                vec![FaceKey {
                    frame: d.frame,
                    value: scene::face(lane, d.frame as f32),
                }]
            } else {
                lane.iter()
                    .filter(|k| (d.start..=d.last).contains(&k.frame))
                    .cloned()
                    .collect()
            };
            if !keys.is_empty() {
                data.faces.insert(m.name.clone(), keys);
            }
        }
    }
    data.item()
}

fn library() -> Result<PathBuf> {
    let base = PathBuf::from(env::var_os("LOCALAPPDATA").context("LOCALAPPDATA が見つかりません")?);
    ensure!(base.is_absolute(), "LOCALAPPDATA が絶対パスではありません");
    Ok(base.join("studio.m3we.editor").join("Presets"))
}

pub(crate) enum Registration {
    Model(Kind),
    Selection(Item),
    Clip(Item),
    FullPose(Item),
}

/// A linked clip keeps its identity after renames. Only independent clips
/// may fall back to a name match, which must never create a link on its own.
fn source_index(d: &Document, items: &[Item]) -> Option<usize> {
    let clip = d.clips.get(d.clip_state.current?)?;
    if clip.actor != d.actor {
        return None;
    }
    if clip.link.is_some() {
        items.iter().position(|item| item.is_source_of(clip))
    } else {
        items.iter().position(|item| item.name == clip.name)
    }
}

impl Registration {
    pub(crate) fn selected_clip(d: &Document) -> Option<&StudioClip> {
        let clip = d.clips.get(d.clip_state.current?)?;
        (clip.actor == d.actor).then_some(clip)
    }

    pub(crate) fn from_selected_clip(d: &Document) -> Result<Self> {
        let mut clip = Self::selected_clip(d).context("登録するクリップを選択してください")?.clone();
        ensure!(!d.has_clip_draft(), "編集中のクリップを反映するか、元に戻してから登録してください");
        let actor = d.scene.actors.get(clip.actor).context("モデルを選択してください")?;
        // Preserve the selected clip's timing and channels, even if there
        // are other graph keys inside its span. Never reuse a source link.
        clip.id = crate::clips::id();
        clip.link = None;
        Ok(Self::Clip(from_clip(clip, actor.model.name.clone(), String::new(), false)?))
    }

    pub(crate) fn from_pose(d: &Document) -> Result<Self> {
        let clip = d.capture_current_preset_pose()?;
        let actor = d.scene.actors.get(clip.actor).context("モデルを選択してください")?;
        let item = from_clip(clip, actor.model.name.clone(), String::new(), false)?;
        Ok(Self::FullPose(item))
    }

    pub(crate) fn from_selection(d: &Document) -> Result<Self> {
        let clip = d.capture_selected_preset()?;
        let actor = d.scene.actors.get(clip.actor).context("モデルを選択してください")?;
        let item = from_clip(clip, actor.model.name.clone(), String::new(), false)?;
        Ok(Self::Selection(item))
    }

    pub(crate) fn preview(&self, d: &Document) -> Result<Item> {
        match self {
            Self::Model(kind) => preview(d, *kind),
            Self::Selection(item) | Self::Clip(item) | Self::FullPose(item) => Ok(item.clone()),
        }
    }

    pub(crate) fn finish(self, d: &Document, title: &str) -> Result<Item> {
        match self {
            Self::Model(kind) => named_snapshot(d, kind, title),
            Self::Selection(item) | Self::Clip(item) | Self::FullPose(item) => name_snapshot(item, title),
        }
    }
}

pub(crate) fn named_snapshot(d: &Document, kind: Kind, title: &str) -> Result<Item> {
    let raw = name_snapshot(preview(d, kind)?, title)?;
    // Assign the permanent source ID when the user registers the preset.
    // All subsequent placements and updates refer to this same clip.
    let clip = raw.legacy_clip();
    Preset {
        version: 2,
        title: raw.name,
        model: raw.data.model.clone(),
        kind,
        anchor: clip.anchor,
        clip: Some(clip),
        bones: BTreeMap::new(),
        faces: BTreeMap::new(),
        tags: String::new(),
        favorite: false,
        vmd_fields: false,
    }.item()
}

fn name_snapshot(mut item: Item, title: &str) -> Result<Item> {
    if !title.trim().is_empty() {
        item.name = title.trim().chars().take(100).collect();
        let p = Arc::make_mut(&mut item.data);
        p.title.clone_from(&item.name);
        if let Some(clip) = &mut p.clip {
            clip.name.clone_from(&item.name);
        }
        item.search = format!("{}\0{}", item.name.to_lowercase(), item.search).into();
    }
    Ok(item)
}

// The 100-character dialog limit includes the suffix. Restoring a catalog or
// editing an existing item keeps its title and links intact.
pub(crate) fn distinguish_new_item(item: Item, taken: &HashSet<String>) -> Result<Item> {
    if !taken.contains(&item.name) {
        return Ok(item);
    }
    for n in 2..=taken.len() + 2 {
        let suffix = format!(" ({n})");
        let stem = item.name.chars().take(100 - suffix.len()).collect::<String>();
        let name = format!("{}{suffix}", stem.trim_end());
        if !taken.contains(name.as_str()) {
            return name_snapshot(item, &name);
        }
    }
    unreachable!("one more candidate than occupied names")
}

pub(crate) fn write_item(root: &Path, item: &Item, index: usize) -> Result<Item> {
    let bytes = serde_json::to_vec(item.data.as_ref())?;
    ensure!(bytes.len() as u64 <= MAX_BYTES, "プリセットが大きすぎます");
    fs::create_dir_all(&root)?;
    // Model names can contain characters unsuitable for Windows filenames.
    let id = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let path = root.join(format!("{id:032}-{index:05}.m3preset"));
    let path = crate::project::local(&path, true)?;
    let mut file = fs::File::create_new(&path)
        .with_context(|| format!("保存できません ({})", path.display()))?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    let mut saved = item.clone();
    saved.origin = crate::model::pmd_digest(&bytes).map(|digest| {
        Arc::new(Origin {
            path,
            digest,
            replaces: None,
        })
    });
    Ok(saved)
}

const BLINK_FAVORITE: &str = "blink-favorite.json";

// Multiple imports of the WPF library can contain the same reserved ID.
fn apply_blink_favorite(items: &mut [Item], favorite: bool) {
    for item in items {
        if item.favorite() != favorite && item.source_clip().is_some_and(is_blink) {
            Arc::make_mut(&mut item.data).favorite = favorite;
        }
    }
}

fn blink_favorite(root: &Path) -> Option<bool> {
    let path = crate::project::local(&root.join(BLINK_FAVORITE), false).ok()?;
    let mut bytes = Vec::new();
    fs::File::open(path).ok()?.take(6).read_to_end(&mut bytes).ok()?;
    serde_json::from_slice(&bytes).ok()
}

// The reserved blink may come from the WPF library. Keep its file read-only.
pub(crate) fn save_blink_favorite(root: &Path, favorite: bool) -> Result<()> {
    fs::create_dir_all(root)?;
    let target = crate::project::local(&root.join(BLINK_FAVORITE), true)?;
    let bytes = serde_json::to_vec(&favorite)?;
    if !target.try_exists()? {
        return crate::project::write_new_bytes(&target, &bytes);
    }
    ensure!(blink_favorite(root).is_some(), "目ぱちのお気に入り設定を確認できません");
    let tmp = target.with_file_name(format!(".blink-{}.tmp", crate::clips::id()));
    crate::project::write_new_bytes(&tmp, &bytes)?;
    if let Err(err) = fs::rename(&tmp, &target) {
        let _ = fs::remove_file(tmp);
        return Err(err.into());
    }
    Ok(())
}

pub(crate) fn list_in(root: &Path) -> Result<Vec<Item>> {
    let dir = match fs::read_dir(root) {
        Ok(dir) => dir,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(vec![blink()?]),
        Err(e) => return Err(e.into()),
    };
    let mut paths = vec![];
    for entry in dir {
        let entry = entry?;
        if entry.file_type()?.is_file() && entry.path().extension().is_some_and(|e| e == "m3preset")
        {
            paths.push(entry.path());
        }
    }
    paths.sort_unstable_by(|a, b| b.cmp(a));
    let mut items = vec![];
    for path in paths {
        // Ignore incomplete files without hiding other valid presets.
        let Ok(path) = crate::project::local(&path, false) else {
            continue;
        };
        let mut bytes = Vec::new();
        fs::File::open(&path)?
            .take(MAX_BYTES + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 <= MAX_BYTES
            && let Ok(data) = serde_json::from_slice::<Preset>(&bytes)
            && let Ok(mut item) = data.item()
        {
            item.origin = crate::model::pmd_digest(&bytes).map(|digest| {
                Arc::new(Origin {
                    path,
                    digest,
                    replaces: None,
                })
            });
            items.push(item);
        }
    }
    if !items
        .iter()
        .any(|v| v.data.clip.as_ref().is_some_and(is_blink))
    {
        items.push(blink()?);
    }
    if let Some(favorite) = blink_favorite(root) {
        apply_blink_favorite(&mut items, favorite);
    }
    items.sort_by_key(|item| !item.favorite());
    Ok(items)
}

#[cfg(test)]
pub fn apply(d: &mut Document, item: &Item) -> Result<usize> {
    apply_scaled(d, item, 1., 1.)
}
#[cfg(test)]
pub fn apply_scaled(d: &mut Document, item: &Item, gain: f32, speed: f32) -> Result<usize> {
    let clip = item.clip_for(d, gain, speed, false)?;
    d.apply_preset_clip(clip)
}
impl Item {
    // Convert a v1 snapshot to local time without changing its file.
    fn legacy_clip(&self) -> StudioClip {
        let (lo, hi, anchor) = self.span();
        let mut lanes = Vec::new();
        for (name, k) in &self.data.bones {
            lanes.push(Lane::Bone {
                name: name.clone(),
                keys: vec![BoneKey {
                    frame: k.frame - lo,
                    ..k.clone()
                }],
                off: vec![],
            });
        }
        for (name, keys) in &self.data.faces {
            lanes.push(Lane::Face {
                name: name.clone(),
                keys: keys
                    .iter()
                    .map(|k| FaceKey {
                        frame: k.frame - lo,
                        value: k.value,
                    })
                    .collect(),
            });
        }
        StudioClip {
            layer: None,
            actor: 0,
            id: crate::clips::id(),
            name: self.name.clone(),
            link: None,
            start: 0,
            duration: hi - lo,
            anchor: anchor - lo,
            gain: 1.,
            envelope: false,
            text: String::new(),
            lanes,
            lyrics: None,
        }
    }

    pub(crate) fn clip_for(
        &self,
        d: &Document,
        gain: f32,
        speed: f32,
        preview: bool,
    ) -> Result<StudioClip> {
        ensure!(
            d.scene
                .actors
                .get(d.actor)
                .is_some_and(|a| a.accessory.is_empty()),
            "モデルを選択してください"
        );
        let mut clip = self.data.clip.clone().unwrap_or_else(|| self.legacy_clip());
        let compatibility = Compatibility::new(d);
        if is_blink(&clip) {
            let name = compatibility
                .blink
                .context("「目のモーフ」でまばたきに使うモーフを選んでください")?;
            if let Lane::Face { name: target, .. } = &mut clip.lanes[0] {
                *target = name.to_owned();
            }
        } else if !self.is_clip() {
            clip.lanes.retain(|lane| compatibility.accepts(self, lane));
        } else if preview {
            clip.lanes.retain(|lane| compatibility.resolves(self, lane, false));
        } else {
            // Never silently discard part of a saved expression or pose on placement.
            let fit = compatibility.fit(self);
            ensure!(fit.unmatched.is_empty(),
                "モデルにないか同名の対象が複数あります。配置できません: {}",
                fit.unmatched.join("、"));
        }
        if self.data.vmd_fields {
            for lane in &mut clip.lanes {
                if let Some(resolved) = compatibility.field(lane) {
                    match lane {
                        Lane::Bone { name, .. } | Lane::Face { name, .. } => {
                            *name = resolved.to_owned()
                        }
                    }
                }
            }
        }
        ensure!(
            !clip.lanes.is_empty(),
            "このモデルと一致するトラックがありません"
        );
        clip.validate()?;
        ensure!(
            speed.is_finite() && speed >= 0.1 && gain.is_finite() && gain >= 0.,
            "適用倍率を確認してください"
        );
        if clip.duration > 0 && (speed != 1. || self.trial_duration.is_some()) {
            let duration = self.trial_frames(speed);
            clip.stretch(duration)?;
        }
        clip.set_gain(self.trial_strength(gain));
        clip.anchor = self.placement_anchor.frame(clip.anchor, clip.duration);
        clip.reposition(
            d.frame
                .saturating_sub(clip.anchor)
                .min(LIMIT - clip.duration),
            d.actor,
        )?;
        Ok(clip)
    }
}
impl Document {
    pub(crate) fn assign_blink_target(&mut self, name: &str) -> Result<()> {
        let owner = {
            let fit = Compatibility::new(self);
            ensure!(fit.eyes().any(|(_, eye)| eye == name), "目のモーフを選んでください");
            fit.model.and_then(|model| model.actor_guid.clone()).context("モデルを選択してください")?
        };
        let state = &mut self.clip_state;
        if state.audition.library.as_ref().is_some_and(|(_, clip)| is_blink(clip)) {
            state.audition = Default::default();
            state.preview = None;
        }
        state.blink_choice = Some((owner, name.to_owned()));
        state.picking_blink = false;
        Ok(())
    }
}

pub(crate) fn from_clip(
    clip: StudioClip,
    model: String,
    tags: String,
    favorite: bool,
) -> Result<Item> {
    from_typed_clip(clip, model, tags, favorite, false)
}
fn from_typed_clip(
    mut clip: StudioClip,
    model: String,
    tags: String,
    favorite: bool,
    vmd_fields: bool,
) -> Result<Item> {
    clip.validate()?;
    clip.reposition(0, 0)?;
    clip.link = None;
    let kind = if clip.lanes.iter().any(|l| matches!(l, Lane::Bone { .. })) {
        Kind::Pose
    } else if clip.lyrics.is_none()
        && (tags.contains('目')
            || tags.contains('眉')
            || clip.lanes.iter().all(|l| {
                ["目", "まばたき", "ウィンク", "眉", "困る", "笑い", "にこり"]
                    .iter()
                    .any(|s| l.name().contains(s))
            }))
    {
        Kind::Eyes
    } else {
        Kind::Face
    };
    Preset {
        version: 2,
        vmd_fields,
        model,
        title: clip.name.clone(),
        kind,
        anchor: clip.anchor,
        bones: BTreeMap::new(),
        faces: BTreeMap::new(),
        clip: Some(clip),
        tags,
        favorite,
    }
    .item()
}
pub(crate) fn clip_snapshot(d: &Document) -> Result<Item> {
    let mut source = d
        .clip_state
        .draft
        .clone()
        .context("登録するクリップを選んでください")?;
    // A library entry cannot carry keys from the source project.
    source.layer = None;
    let model = d
        .scene
        .actors
        .get(source.actor)
        .context("モデルを選んでください")?
        .model
        .name
        .clone();
    let title = d.clip_state.name.trim();
    ensure!(
        !title.is_empty() && !title.chars().any(char::is_control),
        "登録名を入力してください"
    );
    source.name = title.to_owned();
    source.id = crate::clips::id();
    let item = from_clip(
        source,
        model,
        d.clip_state.tags.trim().to_owned(),
        d.clip_state.favorite,
    )?;
    Ok(item)
}

fn from_motion(mut motion: crate::motion::Motion, title: String, kind: &str) -> Result<Item> {
    let times = motion
        .bones
        .values()
        .flatten()
        .map(|k| k.frame)
        .chain(motion.faces.values().flatten().map(|k| k.frame));
    let lo = times
        .clone()
        .min()
        .context("ボーンまたは表情のキーが必要です")?;
    let hi = times.max().context("キーがありません")?;
    let mut lanes = Vec::new();
    for (name, mut keys) in motion.bones {
        if keys.is_empty() {
            continue;
        }
        for k in &mut keys {
            k.frame -= lo;
        }
        let mut off = motion.physics_off.remove(&name).unwrap_or_default();
        off.retain(|&f| f >= lo && keys.binary_search_by_key(&(f - lo), |k| k.frame).is_ok());
        for f in &mut off {
            *f -= lo;
        }
        lanes.push(Lane::Bone { name, keys, off });
    }
    for (name, mut keys) in motion.faces {
        if keys.is_empty() {
            continue;
        }
        for k in &mut keys {
            k.frame -= lo;
        }
        lanes.push(Lane::Face { name, keys });
    }
    let clip = StudioClip {
        layer: None,
        actor: 0,
        id: crate::clips::id(),
        name: title,
        link: None,
        start: 0,
        duration: hi - lo,
        anchor: 0,
        gain: 1.,
        envelope: false,
        text: String::new(),
        lanes,
        lyrics: None,
    };
    from_typed_clip(clip, motion.name, kind.to_owned(), false, kind == "VMD")
}
pub(crate) struct PresetImport {
    pub(crate) items: Vec<Item>,
    // Only the tracks present in the original VMD, before conversion to lanes.
    skipped: Vec<(&'static str, &'static str)>,
}

impl PresetImport {
    pub(crate) fn message(&self, english: bool) -> String {
        let count = self.items.len();
        if self.skipped.is_empty() {
            return if english {
                format!("Imported {count} preset(s) into M3WE")
            } else {
                format!("{count} 件のプリセットを M3WE に取り込みました")
            };
        }
        let names = self.skipped.iter()
            .map(|&(ja, en)| if english { en } else { ja })
            .collect::<Vec<_>>();
        if english {
            format!("Imported bones and morphs only. Skipped {}.", names.join(", "))
        } else {
            format!("ボーンと表情のみ登録しました。{}は対象外です。", names.join("、"))
        }
    }
}

fn decode(path: &Path) -> Result<PresetImport> {
    let path = crate::project::local(path, false)?;
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    ensure!(
        path.metadata()?.len() <= MAX_BYTES,
        "ライブラリが64 MiBを超えています"
    );
    let title = path
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let mut skipped = Vec::new();
    let items = match ext.as_str() {
        "vmd" => {
            let loaded = crate::motion::load_vmd_details(&path)?;
            let motion = loaded.motion;
            for (present, names) in [
                (!motion.switches.is_empty(), ("表示・IK", "visibility/IK")),
                (!motion.camera.is_empty(), ("カメラ", "camera")),
                (!motion.lights.is_empty(), ("ライト", "lighting")),
                (!motion.shadows.is_empty(), ("影", "shadows")),
                (loaded.trailing_bytes > 0, ("末尾の追加データ", "extra VMD data")),
            ] {
                if present {
                    skipped.push(names);
                }
            }
            vec![from_motion(motion, title, "VMD")?]
        }
        "vpd" => vec![from_motion(crate::motion::load_vpd(&path)?, title, "VPD")?],
        "json" | "m3preset" => {
            let mut bytes = Vec::new();
            fs::File::open(path)?
                .take(MAX_BYTES + 1)
                .read_to_end(&mut bytes)?;
            ensure!(
                bytes.len() as u64 <= MAX_BYTES,
                "ライブラリが64 MiBを超えています"
            );
            if ext == "m3preset" {
                vec![serde_json::from_slice::<Preset>(&bytes)?.item()?]
            } else {
                crate::preset_catalog::read_catalog(&bytes)?
                    .into_iter()
                    .map(|(clip, tags, favorite)| {
                        from_clip(clip, "FrameWeave".to_owned(), tags, favorite)
                    })
                    .collect::<Result<Vec<_>>>()?
            }
        }
        _ => anyhow::bail!("presets.json、.m3preset、.vmd または .vpd を選択してください"),
    };
    Ok(PresetImport { items, skipped })
}
/// Dry run of library import. Do not open or create the user's catalog here.
pub(crate) fn inspect_import(path: &Path) -> Result<serde_json::Value> {
    use serde_json::json;
    let outcome = decode(path)?;
    let items = outcome.items.iter().map(|item| {
        let (start, end, anchor) = item.span();
        let channels = match item.source_clip() {
            Some(clip) => clip.lanes.iter().map(Lane::name).collect::<Vec<_>>(),
            None => item.data.bones.keys().chain(item.data.faces.keys())
                .map(String::as_str).collect(),
        };
        json!({
            "name": item.name, "model": item.model(), "channels": channels,
            "start": start, "end": end, "anchor": anchor,
        })
    }).collect::<Vec<_>>();
    Ok(json!({
        "items": items,
        "skipped": outcome.skipped.iter().map(|&(_, en)| en).collect::<Vec<_>>()
    }))
}

pub(crate) fn import_into(path: &Path, dir: &Path) -> Result<PresetImport> {
    import_with_names(path, dir, None)
}

fn import_with_names(
    path: &Path, dir: &Path, names: Option<HashSet<String>>,
) -> Result<PresetImport> {
    // Validate the complete catalog before creating any destination.
    let mut outcome = decode(path)?;
    if path.extension().is_some_and(|ext| {
        ext.eq_ignore_ascii_case("vmd") || ext.eq_ignore_ascii_case("vpd")
    }) {
        let current = match names {
            Some(names) => names,
            None => list_in(dir)?.into_iter().map(|item| item.name).collect(),
        };
        for item in &mut outcome.items {
            *item = distinguish_new_item(item.clone(), &current)?;
        }
    }
    for (index, item) in outcome.items.iter_mut().enumerate() {
        *item = write_item(dir, item, index).with_context(|| {
            format!(
                "「{}」の保存に失敗しました。{} 件保存済みです",
                item.name, index
            )
        })?;
    }
    outcome.items.sort_by_key(|item| !item.favorite());
    Ok(outcome)
}
#[derive(Default, PartialEq, Eq)]
pub(crate) enum Catalog {
    #[default]
    Idle,
    Listing,
    Writing {
        refresh: bool,
    },
}

impl Catalog {
    pub(crate) fn writing(&self) -> bool {
        matches!(self, Self::Writing { .. })
    }

    pub(crate) fn busy(&self) -> bool {
        *self != Self::Idle
    }

    pub(crate) fn check_idle(&self) -> Result<()> {
        ensure!(
            !self.busy(),
            "プリセットの更新中です。完了後にもう一度お試しください"
        );
        Ok(())
    }
}

enum CatalogJob {
    Refresh,
    BlinkFavorite(usize, Item, &'static str),
    Import(PathBuf, bool, Option<HashSet<String>>),
    Register(Item, Option<HashSet<String>>),
    Edit(usize, Item, Item, &'static str),
    Remove(Item, bool),
}

enum CatalogChange {
    List(Vec<Item>, Option<String>),
    Insert(Item),
    Edit(usize, Item, &'static str),
}

impl CatalogJob {
    fn run(self, root: &Path) -> Result<CatalogChange> {
        let message = match self {
            Self::Refresh => None,
            Self::BlinkFavorite(index, mut item, message) => {
                ensure!(item.source_clip().is_some_and(is_blink), "目ぱちを選択してください");
                let favorite = !item.favorite();
                save_blink_favorite(root, favorite)?;
                Arc::make_mut(&mut item.data).favorite = favorite;
                return Ok(CatalogChange::Edit(index, item, message));
            }
            Self::Edit(index, item, updated, message) => {
                item.write_revision(&updated)?;
                return Ok(CatalogChange::Edit(index, updated, message));
            }
            Self::Register(item, names) => {
                let names = match names {
                    Some(names) => names,
                    None => list_in(root)?.into_iter().map(|item| item.name).collect(),
                };
                let item = distinguish_new_item(item, &names)?;
                return Ok(CatalogChange::Insert(write_item(root, &item, 0)?));
            }
            Self::Import(path, english, names) => {
                Some(import_with_names(&path, root, names)?.message(english))
            }
            Self::Remove(item, english) => {
                item.remove_from_library()?;
                Some(if english {
                    format!("Removed {} from library", item.name)
                } else {
                    format!("「{}」をライブラリから外しました", item.name)
                })
            }
        };
        let items = list_in(root).with_context(|| match &message {
            Some(done) => format!("{done}。一覧を再読み込みできませんでした"),
            None => "プリセットを読み込めませんでした".into(),
        })?;
        Ok(CatalogChange::List(items, message))
    }
}

pub(crate) struct TrialEditor {
    pub(crate) index: usize,
    pub(crate) item: Item,
}

impl TrialEditor {
    pub(crate) fn adjusted(&self, length: &str, offset: &str, strength: &str, speed: f32) -> Result<Item> {
        let mut next = self.item.clone();
        next.trial_duration = if length.trim().is_empty() || self.item.duration() == 0 {
            None
        } else {
            Some(length.trim().parse::<u32>().ok().filter(|v| (1..=LIMIT).contains(v))
                .context("長さは 1 ～ 1,000,000 F の整数で指定してください")?)
        };
        next.trial_gain = if strength.trim().is_empty() {
            None
        } else {
            Some(strength.trim().parse::<f32>().ok().filter(|v| (0.0..=1000.).contains(v))
                .context("強さは 0 ～ 1000 % で指定してください")?)
        };
        let duration = next.trial_frames(speed);
        if !offset.trim().is_empty() && duration > 0 {
            let frame = offset.trim().parse::<u32>().ok().filter(|&v| v <= duration)
                .context("基準位置は 0 F から終了までの整数で指定してください")?;
            next.placement_anchor = PlacementAnchor::Preview { frame, duration };
        }
        Ok(next)
    }
}

// Starts, not cursor frames. A retimed blink's peak can differ from the
// placement anchor, so all three visits must use the same anchor.
#[derive(Clone, Copy)]
pub(crate) struct PlacementPositions {
    pub(crate) earlier: Option<u32>,
    pub(crate) requested: u32,
    pub(crate) later: Option<u32>,
    view: (f32, f32),
}

pub(crate) struct PendingPlacement {
    pub(crate) index: usize,
    pub(crate) show_after: bool,
    visiting: Option<PlacementPositions>,
    pub(crate) review: crate::clips::placement::Review,
    pub(crate) affected_frames: Vec<u32>,
    openings: Option<crate::clips::placement::Openings>,
    pub(crate) clip: StudioClip,
    item: Item,
    mode: Placement,
    doc: u64,
    version: u64,
    actor: usize,
    frame: u32,
}

impl PendingPlacement {
    fn index_frames(&mut self) {
        // A single time mark can represent several affected tracks.
        let frames = &mut self.affected_frames;
        frames.clear();
        for track in &self.review.tracks {
            frames.extend_from_slice(&track.replaced);
            frames.extend_from_slice(&track.removed);
        }
        frames.sort_unstable();
        frames.dedup();
    }

    pub(crate) fn in_bounds(&self) -> bool {
        self.frame == self.clip.cursor()
    }

    pub(crate) fn can_preview(&self) -> bool {
        self.in_bounds() && self.review.protected.is_none()
    }

    pub(crate) fn positions(&self, doc: &Document) -> Option<PlacementPositions> {
        if !self.matches_document(doc) || !self.in_bounds() { return None; }
        self.visiting.or_else(|| {
            let r = &self.review;
            (r.earlier.is_some() || r.later.is_some()).then_some(PlacementPositions {
                earlier: r.earlier, requested: self.clip.start, later: r.later,
                view: (doc.graph.left, doc.graph.span),
            })
        })
    }

    fn seek_position(&self, doc: &mut Document, positions: PlacementPositions, start: u32) {
        let frame = start + self.clip.anchor;
        doc.ruler_seek(frame);
        let g = &mut doc.graph;
        if start == positions.requested && g.span == positions.view.1 {
            g.left = positions.view.0;
        } else if (frame as f32) < g.left || frame as f32 > g.left + g.span {
            g.left = frame as f32 - g.span * 0.45;
        }
    }

    fn last_frame(&self) -> u32 {
        LIMIT - self.clip.duration + self.clip.anchor
    }

    pub(crate) fn position_warning(&self, en: bool) -> Option<String> {
        if self.in_bounds() { return None; }
        let first = self.clip.anchor;
        let last = self.last_frame();
        Some(if self.frame < first {
            if en { format!("Starts before 0 F. Move to {first} F or later.") }
            else { format!("開始が 0 F より前になります。{first} F 以降に移動してください") }
        } else if en {
            format!("Ends past the limit. Move to {last} F or earlier.")
        } else {
            format!("終了が上限を超えます。{last} F 以前に移動してください")
        })
    }

    fn follow_frame(&mut self, doc: &Document) -> Result<()> {
        if doc.frame == self.frame { return Ok(()); }
        // A manual seek starts a new comparison at the requested frame.
        self.visiting = None;
        self.frame = doc.frame;
        if !(self.clip.anchor..=self.last_frame()).contains(&self.frame) {
            self.review = Default::default();
            self.affected_frames.clear();
            return Ok(());
        }
        self.clip.reposition(self.frame - self.clip.anchor, self.actor)?;
        self.review = doc.review_placement(&self.clip, self.mode, &mut self.openings);
        self.index_frames();
        Ok(())
    }

    pub(crate) fn matches_document(&self, doc: &Document) -> bool {
        (self.doc, self.version, self.actor, self.frame)
            == (doc.mcp_id, doc.version, doc.actor, doc.frame)
    }

    fn valid(&self, doc: &Document, item: &Item, mode: Placement, clip: &StudioClip) -> bool {
        self.matches_document(doc) && self.mode == mode
            && self.item.same_data(item)
            // Imported snapshots receive a fresh transient ID on conversion.
            && (self.clip.start, self.clip.duration, self.clip.anchor, self.clip.gain)
                == (clip.start, clip.duration, clip.anchor, clip.gain)
            && self.clip.lanes == clip.lanes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        model::{Model, Morph},
        motion::{Actor, Motion},
    };

    #[test]
    fn preset_plot_follows_preview_frame_and_retiming() -> Result<()> {
        let item = blink()?;
        let cache = PlotCache::default();
        let (trace, start) = cache.focus(&item, 1., 0, 8, 0);
        let (same, closed) = cache.focus(&item, 1., 0, 8, 2);
        assert!(Arc::ptr_eq(&trace, &same));
        assert_eq!((start, closed), (0., 1.));
        let (longer, half) = cache.focus(&item, 1., 0, 16, 2);
        assert!(!Arc::ptr_eq(&trace, &longer));
        assert_eq!(half, 0.5);
        assert_eq!(cache.focus(&item, 0.7, 0, 16, 4).1, 0.7);
        Ok(())
    }

    #[test]
    fn preset_plot_distinguishes_signed_translation_and_rotation() {
        let mut keys = [
            BoneKey { pos: glam::Vec3::Y * -4., ..Default::default() },
            BoneKey { frame: 5, pos: glam::Vec3::Y * 4., ..Default::default() },
        ];
        let row = PlotRow::bone("センター", &keys, 0.5);
        assert_eq!(row.axis, Some(1));
        assert_eq!(row.range, (-2., 2.));
        assert_eq!(row.fraction(-2.), 0.);
        assert_eq!(row.fraction(0.), 0.5);
        assert_eq!(row.fraction(2.), 1.);
        keys[0].rot = glam::Quat::from_rotation_z(-30_f32.to_radians());
        let row = PlotRow::bone("右腕", &keys, 0.5);
        assert_eq!(row.axis_label(false), "回転 Z");
        assert!((row.samples[0].1 + 15.).abs() < 0.001);
    }

    #[test]
    fn dense_plot_keeps_single_frame_highs_lows_and_full_key_counts() -> Result<()> {
        let mut keys: Vec<_> = (0..10_001).map(|frame| FaceKey { frame, value: 0.4 }).collect();
        keys[2011].value = 1.;
        keys[2012].value = 0.;
        let row = PlotRow::new("笑い", &keys, None, |k| (k.frame, k.value));
        assert_eq!(row.count, 10_001);
        assert_eq!(row.range, (0., 1.));
        assert!(row.samples.len() <= 180);
        assert!(row.samples.windows(2).all(|pair| pair[0].0 < pair[1].0));
        assert!(row.samples.contains(&(2011, 1.)));
        assert!(row.samples.contains(&(2012, 0.)));
        assert_eq!(row.samples.first(), Some(&(0, 0.4)));
        assert_eq!(row.samples.last(), Some(&(10_000, 0.4)));
        let item = blink()?;
        let cache = PlotCache::default();
        let a = cache.rows(&item, 1.);
        assert!(Arc::ptr_eq(&a, &cache.rows(&item, 1.)));
        assert!(cache.rows(&item, 0.3)[0].samples.iter().any(|k| k.1 == 0.3));
        assert!(!Arc::ptr_eq(&a, &cache.rows(&blink()?, 1.)));
        Ok(())
    }

    #[test]
    fn blink_placement_advice_offers_a_valid_start_without_retiming() -> Result<()> {
        let mut item = blink()?;
        let frames = item.trial_frames(1.);
        let peak = item.placement_frame(frames);
        assert!(placement_advice(0, frames, peak, false, true).unwrap().contains("「先頭」"));
        assert!(placement_advice(1, frames, peak, false, false).unwrap().contains("基準位置を 1 F"));
        assert!(placement_advice(2, frames, peak, false, true).is_none());
        assert!(placement_advice(45, frames, peak, true, true).is_none());
        item.placement_anchor = PlacementAnchor::Start;
        assert!(placement_advice(0, frames, item.placement_frame(frames), false, true).is_none());
        Ok(())
    }

    #[test]
    fn preset_anchor_matches_preview_and_placement_at_any_speed() -> Result<()> {
        let mut d = Document::new(crate::test_scene::scene(), None);
        let mut item = blink()?;
        let saved = serde_json::to_vec(item.data.as_ref())?;
        d.frame = 30;
        for (choice, offset) in [
            (PlacementAnchor::Start, 0),
            (PlacementAnchor::Saved, 2),
            (PlacementAnchor::Preview { frame: 3, duration: 8 }, 3),
            (PlacementAnchor::End, 8),
        ] {
            item.placement_anchor = choice;
            for (rate, factor) in [(1., 1), (0.5, 2)] {
                let test = item.clip_for(&d, 1., rate, true)?;
                let placement = item.clip_for(&d, 1., rate, false)?;
                assert_eq!(test, placement);
                assert_eq!(item.placement_frame(test.duration), offset * factor);
                assert_eq!((test.start, test.anchor), (30 - offset * factor, offset * factor));
                assert_eq!(test.start + test.anchor, d.frame);
            }
        }
        assert_eq!(serde_json::to_vec(item.data.as_ref())?, saved);
        let clip = item.clip_for(&d, 1., 1., false)?;
        assert_eq!(d.place_library_clip(clip, Placement::Keys, false)?, Some(1));
        d.frame = 0;
        assert!(d.apply_preset_clip(item.clip_for(&d, 1., 1., false)?).is_err());
        assert!(d.undo.is_empty());
        Ok(())
    }

    #[test]
    fn timing_warning_follows_whole_frame_rounding_and_the_tracks_in_the_preview() -> Result<()> {
        let d = Document::new(crate::test_scene::scene(), None);
        let model = Compatibility::new(&d);
        let blink = blink()?;
        for frames in [6, 5, 6, 7, 8, 13, 4, 3, 2, 1] {
            let mut item = blink.clone();
            item.trial_duration = Some(frames);
            let issue = item.timing_issue(frames, &model);
            assert_eq!(issue.is_some(), item.clip_for(&d, 1., 1., true).is_err());
            if frames == 6 { assert_eq!(issue, Some(TimingIssue::Keys(2))); }
        }
        // A clip with the problematic lane missing can still preview the other lane.
        let mut clip = blink.source_clip().unwrap().clone();
        clip.id = crate::clips::id();
        if let Lane::Face { name, .. } = &mut clip.lanes[0] {
            *name = "モデルにない表情".into();
        }
        clip.lanes.push(Lane::Face {
            name: "まばたき".into(), keys: vec![FaceKey { frame: 0, value: 1. }],
        });
        let mut partial = from_clip(clip, "test".into(), String::new(), false)?;
        partial.trial_duration = Some(6);
        assert!(partial.timing_issue(6, &model).is_none());
        assert_eq!(partial.clip_for(&d, 1., 1., true)?.lanes.len(), 1);
        Ok(())
    }

    #[test]
    fn numeric_trial_retimes_only_the_preview_and_result() -> Result<()> {
        let mut d = Document::new(crate::test_scene::scene(), None);
        d.frame = 60;
        let trial = TrialEditor { index: 0, item: blink()? };
        let tuned = trial.adjusted("13", "5", "62.5", 0.5)?;
        let preview = tuned.clip_for(&d, 2., 0.5, true)?;
        let placed = tuned.clip_for(&d, 2., 0.5, false)?;
        assert_eq!(preview, placed);
        assert_eq!((placed.start, placed.end(), placed.anchor, placed.gain), (55, 68, 5, 0.625));
        let original = trial.item.clip_for(&d, 1., 1., false)?;
        assert_eq!((original.duration, original.anchor, original.gain), (8, 2, 1.));
        assert!(trial.adjusted("13", "14", "50", 1.).is_err());
        assert!(trial.adjusted("0", "", "", 1.).is_err());
        assert!(trial.adjusted("", "", "NaN", 1.).is_err());
        assert!(trial.adjusted("1", "", "", 1.)?.clip_for(&d, 1., 1., true).is_err());
        assert!(d.undo.is_empty());
        Ok(())
    }

    #[test]
    fn reopening_a_linked_clip_finds_its_source_even_with_duplicate_names() -> Result<()> {
        let mut d = Document::new(crate::test_scene::scene(), None);
        let a = Registration::from_pose(&d)?.finish(&d, "同じ名前")?;
        let b = Registration::from_pose(&d)?.finish(&d, "同じ名前")?;
        let items = [a, b];
        let source = &items[1];
        assert_ne!(items[0].link_id(), source.link_id());
        assert_eq!(source_index(&d, &items), None);
        for (frame, gain) in [(150, 1.), (195, 0.75)] {
            d.frame = frame;
            let clip = source.clip_for(&d, gain, 1., false)?;
            assert_eq!(d.place_library_clip(clip, Placement::Linked, false)?, None);
        }
        assert_eq!(source_index(&d, &items), Some(1));
        let labels = source.linked_placements(&d)
            .map(crate::preset_revision::placement_label).collect::<Vec<_>>();
        assert_eq!(labels, ["150 F　100%", "195 F　75%"]);
        assert_eq!(items[0].linked_placements(&d).count(), 0);
        let current = d.clip_state.current.unwrap();
        d.clips[current].name = "別の名前".into();
        assert_eq!(source_index(&d, &items), Some(1));
        d.clips[current].name.clone_from(&items[0].name);
        d.clips[current].link = Some("missing".into());
        assert_eq!(source_index(&d, &items), None);
        d.clips[current].link = None;
        assert_eq!(source_index(&d, &items), Some(0));
        Ok(())
    }

    #[test]
    fn model_presets_keep_their_link_id_when_reopened_and_placed() -> Result<()> {
        for kind in [Kind::Pose, Kind::Face, Kind::Eyes] {
            let mut doc = Document::new(crate::test_scene::scene(), None);
            doc.frame = 21;
            doc.start = 18;
            doc.last = 25;
            let snapshot = preview(&doc, kind)?;
            let legacy = serde_json::to_vec(snapshot.data.as_ref())?;
            let item = Registration::Model(kind).finish(&doc, "テスト")?;
            let saved = serde_json::to_vec(item.data.as_ref())?;
            let reopened = serde_json::from_slice::<Preset>(&saved)?.item()?;
            let link = item.link_id().unwrap();
            assert_eq!(reopened.link_id(), Some(link));
            assert_eq!(reopened.kind(), kind);
            assert_eq!(reopened.name, "テスト");
            assert_eq!(reopened.duration(), snapshot.duration());
            let summary = reopened.summary_for_duration(reopened.duration() * 2, false);
            if kind == Kind::Eyes {
                assert!(summary.ends_with("基準 +6 F"));
            } else {
                assert!(!summary.contains("基準"));
            }
            assert_eq!(reopened.compatible(&doc), snapshot.compatible(&doc));
            doc.frame = 160;
            let clip = reopened.clip_for(&doc, 1., 1., false)?;
            assert_eq!(doc.place_library_clip(clip, Placement::Linked, false)?, None);
            assert_eq!(doc.clips[0].link.as_deref(), Some(link));
            assert_eq!(doc.clips[0].start + doc.clips[0].anchor, 160);
            assert_eq!(serde_json::to_vec(snapshot.data.as_ref())?, legacy);
            assert_eq!(snapshot.link_id(), None);
        }
        Ok(())
    }

    #[test]
    fn blink_nfkc_matches_one_eye_and_preserves_the_original_name() -> Result<()> {
        let preset = blink()?;
        for label in ["Ｂｌｉｎｋ", "　ＢlＩnk ", "まは\u{3099}たき"] {
            let mut scene = scene::blank();
            let mut model = Model::default();
            for (name, panel) in [("笑い", 2), ("blink", 3), (label, 2)] {
                model.morphs.push(Morph { name: name.into(), panel, ..Default::default() });
            }
            scene.actors.push(Actor { model, motion: Motion::default(), accessory: vec![] });
            let mut doc = Document::new(scene, None);
            assert_eq!(Compatibility::new(&doc).blink_target(), Some(label));
            assert_eq!(preset.clip_for(&doc, 1., 1., true)?.lanes[0].name(), label);
            doc.scene.actors[0].model.morphs[0].name = "瞬き".into();
            assert_eq!(Compatibility::new(&doc).blink_target(), None);
            assert!(preset.clip_for(&doc, 1., 1., true).is_err());
            doc.assign_blink_target(label)?;
            assert_eq!(preset.clip_for(&doc, 1., 1., true)?.lanes[0].name(), label);
        }
        Ok(())
    }

    #[test]
    fn blink_requires_a_unique_or_explicit_eye_for_preview_and_placement() -> Result<()> {
        use crate::clips::Action;
        let preset = blink()?;
        for labels in [["ウィンク", "目閉じ"], ["まばたき", "瞬き"]] {
            let mut scene = scene::blank();
            let mut model = Model::default();
            for name in labels {
                model.morphs.push(Morph { name: name.into(), panel: 2, ..Default::default() });
            }
            model.morphs.push(Morph { name: "あ".into(), panel: 3, ..Default::default() });
            scene.actors.push(Actor { model, motion: Motion::default(), accessory: vec![] });
            scene.actors.push(scene.actors[0].clone());
            let mut doc = Document::new(scene, None);
            doc.frame = 10;
            let revision = doc.changed;
            assert_eq!(preset.compatible(&doc), (0, 1));
            assert!(preset.clip_for(&doc, 1., 1., true).is_err());
            assert!(apply(&mut doc, &preset).is_err());
            assert!(doc.clip_action_inner(Action::SetBlink(2)).is_err());
            doc.clip_action_inner(Action::PickBlink(true))?;
            assert_eq!(Compatibility::new(&doc).eyes().count(), 2);
            doc.clip_action_inner(Action::SetBlink(1))?;
            assert!(!doc.clip_state.picking_blink);
            assert_eq!(preset.compatible(&doc), (1, 1));
            let preview = preset.clip_for(&doc, 1., 1., true)?;
            assert_eq!(preview.lanes[0].name(), labels[1]);
            assert_eq!(doc.changed, revision);
            assert!(doc.undo.is_empty() && doc.scene.actors[0].motion.faces.is_empty());
            doc.actor = 1;
            assert_eq!(preset.compatible(&doc), (0, 1));
            doc.actor = 0;
            assert_eq!(apply(&mut doc, &preset)?, 1);
            assert_eq!(Compatibility::new(&doc).blink_target(), Some(labels[1]));
            let faces = &doc.scene.actors[0].motion.faces;
            assert!(!faces.contains_key(labels[0]));
            assert!(faces[labels[1]].iter().any(|k| k.frame == 10 && k.value == 1.));
            assert_eq!(preset.source_clip().unwrap().lanes[0].name(), "まばたき");
        }
        Ok(())
    }

    #[test]
    fn blink_auto_match_survives_other_eye_morphs_and_can_be_changed() -> Result<()> {
        let mut scene = scene::blank();
        let mut model = Model::default();
        for name in ["笑い", " Blink "] {
            model.morphs.push(Morph { name: name.into(), panel: 2, ..Default::default() });
        }
        scene.actors.push(Actor { model, motion: Motion::default(), accessory: vec![] });
        let mut doc = Document::new(scene, None);
        let preset = blink()?;
        let clip = preset.clip_for(&doc, 1., 1., true)?;
        assert_eq!(clip.lanes[0].name(), " Blink ");
        doc.clip_state.audition.library = Some((0, clip));
        doc.clip_state.preview = Some(2);
        doc.assign_blink_target("笑い")?;
        let fit = Compatibility::new(&doc);
        assert!(LibrarySearch::new("目ぱち　笑い", fit.blink_target()).matches(&preset));
        assert!(!LibrarySearch::new("目ぱち　笑い", None).matches(&preset));
        assert!(!LibrarySearch::new("笑い　腕", fit.blink_target()).matches(&preset));
        assert!(fit.description(&preset, false).contains("一致 1/1    笑い"));
        assert!(doc.clip_state.preview.is_none() && doc.clip_state.audition.library.is_none());
        assert_eq!(preset.clip_for(&doc, 1., 1., false)?.lanes[0].name(), "笑い");
        Ok(())
    }

    #[test]
    fn preset_library_filters_overlap_and_report_exact_track_names() -> Result<()> {
        let blink = blink()?;
        assert_eq!(blink.duration(), 8);
        assert!(blink.in_category(Some(Kind::Face), false));
        assert!(blink.in_category(Some(Kind::Eyes), false));
        assert!(!blink.in_category(Some(Kind::Pose), false));

        let mut clip = blink.source_clip().unwrap().clone();
        clip.id = crate::clips::id();
        clip.lanes.push(Lane::Bone {
            name: "センター".into(),
            keys: vec![BoneKey {
                rot: glam::Quat::IDENTITY,
                ..Default::default()
            }],
            off: vec![],
        });
        let mixed = from_clip(clip.clone(), "モデル".into(), String::new(), false)?;
        assert_eq!(mixed.kind(), Kind::Pose);
        assert!(mixed.in_category(None, true));
        assert!(mixed.in_category(Some(Kind::Face), false));
        assert!(!mixed.in_category(Some(Kind::Pose), false));

        let mut scene = scene::blank();
        let mut model = Model::default();
        for name in ["まばたき", "まばたき", "まばたき [2]"] {
            model.morphs.push(Morph {
                name: name.into(),
                panel: 2,
                ..Default::default()
            });
        }
        scene.actors.push(Actor {
            model,
            motion: Motion::default(),
            accessory: vec![],
        });
        let doc = Document::new(scene, None);
        let compatibility = Compatibility::new(&doc);
        let check = compatibility.fit(&mixed);
        assert_eq!(check.matched(), 0);
        assert_eq!(check.unmatched, ["まばたき", "センター"]);
        assert!(mixed.clip_for(&doc, 1., 1., true).is_err());

        let mut partial = clip.clone();
        partial.lanes.push(Lane::Face {
            name: "まばたき [2]".into(),
            keys: vec![FaceKey { frame: 0, value: 0.5 }],
        });
        let partial = from_clip(partial, "モデル".into(), String::new(), false)?;
        assert_eq!(compatibility.fit(&partial).matched(), 1);
        let preview = partial.clip_for(&doc, 1., 1., true)?;
        assert_eq!(preview.lanes.len(), 1);
        assert_eq!(preview.lanes[0].name(), "まばたき [2]");
        assert!(partial.clip_for(&doc, 1., 1., false).is_err());
        assert!(doc.clips.is_empty() && doc.undo.is_empty());

        clip.anchor = 0;
        clip.duration = 0;
        clip.lanes = vec![Lane::Face {
            name: "まばたき [2]".into(),
            keys: vec![FaceKey {
                frame: 0,
                value: 0.5,
            }],
        }];
        let still = from_clip(clip, "モデル".into(), String::new(), false)?;
        assert!(still.in_category(Some(Kind::Pose), false));
        assert!(still.in_category(Some(Kind::Face), false));
        assert_eq!(compatibility.fit(&still).matched(), 1);
        assert_eq!(still.clip_for(&doc, 1., 1., false)?.lanes.len(), 1);
        Ok(())
    }

    #[test]
    fn added_presets_number_new_names_without_changing_source_or_links() -> Result<()> {
        let doc = Document::new(crate::test_scene::scene(), None);
        let original = named_snapshot(&doc, Kind::Pose, "腕のポーズ")?;
        let existing = HashSet::from([original.name.clone(), "腕のポーズ (2)".into()]);
        let next = distinguish_new_item(original.clone(), &existing)?;
        assert_eq!(original.name, "腕のポーズ");
        assert_eq!(next.name, "腕のポーズ (3)");
        assert_eq!(next.source_clip().unwrap().name, next.name);
        assert_eq!(next.link_id(), original.link_id());
        assert!(next.matches("ポーズ (3)"));
        let long = "あ".repeat(100);
        let taken = HashSet::from([long.clone(), format!("{} (2)", "あ".repeat(96))]);
        let numbered = distinguish_new_item(name_snapshot(original, &long)?, &taken)?;
        assert_eq!(numbered.name, format!("{} (3)", "あ".repeat(96)));
        Ok(())
    }

    #[test]
    fn preset_import_reports_only_the_omitted_vmd_tracks() -> Result<()> {
        let dir = env::temp_dir().join(format!("m3we-presets-{}", crate::clips::id()));
        fs::create_dir(&dir)?;
        let path = dir.join("mixed.vmd");
        let mut vmd = Motion::default();
        vmd.faces.insert("あ".to_owned(), vec![FaceKey { frame: 8, value: 1. }]);
        vmd.lights.push(Default::default());
        vmd.switches.push(Default::default());
        let source = crate::motion::encode_vmd(&vmd)?;
        fs::write(&path, &source)?;
        let report = inspect_import(&path)?;
        assert_eq!(report["skipped"], serde_json::json!(["visibility/IK", "lighting"]));
        assert_eq!(report["items"][0]["channels"], serde_json::json!(["あ"]));
        assert_eq!(fs::read_dir(&dir)?.count(), 1);
        let CatalogChange::List(items, Some(msg)) = CatalogJob::Import(path.clone(), false, None).run(&dir)?
        else { anyhow::bail!("expected an import summary") };
        assert_eq!(msg, "ボーンと表情のみ登録しました。表示・IK、ライトは対象外です。");
        assert_eq!(fs::read(&path)?, source);
        for item in &items {
            if let Some(origin) = &item.origin {
                fs::remove_file(&origin.path)?;
            }
        }
        fs::remove_file(path)?;
        fs::remove_dir(dir)?;
        Ok(())
    }

    #[test]
    fn blink_favorite_persists_without_overwriting_the_preset() -> Result<()> {
        let root = env::temp_dir().join(format!("m3we-presets-{}", crate::clips::id()));
        let original = list_in(&root)?.remove(0);
        assert!(!original.favorite());
        save_blink_favorite(&root, true)?;
        assert!(list_in(&root)?[0].favorite());
        let saved = write_item(&root, &original, 0)?;
        let path = &saved.origin.as_ref().unwrap().path;
        let bytes = fs::read(path)?;
        let items = list_in(&root)?;
        assert_eq!(items.len(), 1);
        assert!(items[0].favorite() && !items[0].can_update());
        let mut copies = [items[0].clone(), original.clone()];
        apply_blink_favorite(&mut copies, true);
        assert!(copies.iter().all(Item::favorite));
        assert!(!original.favorite());
        save_blink_favorite(&root, false)?;
        assert!(!list_in(&root)?[0].favorite());
        assert_eq!(fs::read(path)?, bytes);
        fs::remove_file(path)?;
        fs::remove_file(root.join(BLINK_FAVORITE))?;
        fs::remove_dir(root)?;
        Ok(())
    }

    #[test]
    fn blink_catalog_to_editable_native_clip() -> Result<()> {
        let root = env::temp_dir().join(format!("m3we-presets-{}", crate::clips::id()));
        fs::create_dir(&root)?;
        let path = root.join("sample.json");
        let bytes = serde_json::to_vec(&serde_json::json!({
            "Version":1,
            "Items":[{"Tags":"試験 目","Favorite":true,"Clip":{
                "Name":"指定位置で閉じる","Id":"blink-test","Duration":8,"Anchor":2,
                "Lanes":[{"Kind":1,"Name":"まばたき","Keys":[
                    {"Frame":0,"Values":[0]},{"Frame":2,"Values":[1]},{"Frame":8,"Values":[0]}
                ]}]
            }}]
        }))?;
        fs::File::create_new(&path)?.write_all(&bytes)?;
        let mut copies = import_and_read_back(&path, &root)?;
        assert_eq!(fs::read(&path)?, bytes);
        fs::remove_file(&path)?;
        fs::remove_dir(&root)?;
        let item = copies.pop().unwrap();
        assert!(item.favorite());
        assert!(item.matches("まばたき"));
        assert!(item.matches("閉じる 試験　まばたき"));
        assert!(!item.matches("試験 口"));
        assert_eq!(item.tags(), "試験 目");
        let mut scene = scene::blank();
        let mut model = Model::default();
        model.morphs.push(Morph {
            name: "まばたき".into(),
            panel: 2,
            ..Default::default()
        });
        scene.actors.push(Actor {
            model,
            motion: Motion::default(),
            accessory: vec![],
        });
        let mut d = Document::new(scene, None);
        d.seek(52);
        assert_eq!(apply(&mut d, &item)?, 1);
        let lane = &d.scene.actors[0].motion.faces["まばたき"];
        assert_eq!(
            lane.iter().map(|k| k.frame).collect::<Vec<_>>(),
            vec![50, 52, 58]
        );
        assert_eq!(lane[1].value, 1.);
        assert_eq!(d.clips[0].start, 50);
        assert!(apply(&mut d, &item).is_err());
        assert_eq!(d.clips.len(), 1);
        d.history(false);
        assert!(d.clips.is_empty());
        d.history(true);
        assert_eq!(d.clips[0].start, 50);
        Ok(())
    }

    fn import_and_read_back(source: &Path, dest: &Path) -> Result<Vec<Item>> {
        let CatalogChange::List(items, Some(_)) =
            CatalogJob::Import(source.to_path_buf(), false, None).run(dest)?
        else {
            anyhow::bail!("import did not return the refreshed catalog");
        };
        // The built-in blink has no backing file.
        let items = items
            .into_iter()
            .filter(|item| item.origin.is_some())
            .collect::<Vec<_>>();
        ensure!(!items.is_empty(), "empty catalog");
        let mut copies = Vec::new();
        for entry in fs::read_dir(dest)? {
            let path = entry?.path();
            if path.extension().is_some_and(|e| e == "m3preset") {
                copies.extend(decode(&path)?.items);
                fs::remove_file(&path)?;
            }
        }
        assert_eq!(copies.len(), items.len());
        for item in items {
            let copy = copies.iter().find(|i| {
                i.name == item.name && i.tags() == item.tags() && i.favorite() == item.favorite()
            });
            assert!(copy.is_some());
        }
        Ok(copies)
    }

    #[test]
    fn explicit_frameweave_catalog() -> Result<()> {
        let Some(src) = env::var_os("M3WE_TEST_PRESETS") else {
            return Ok(());
        };
        let path = PathBuf::from(src);
        let root = env::temp_dir().join(format!("m3we-presets-{}", crate::clips::id()));
        fs::create_dir(&root)?;
        let bytes = fs::read(&path)?;
        let copies = import_and_read_back(&path, &root)?;
        assert_eq!(fs::read(&path)?, bytes);
        fs::remove_dir(&root)?;
        println!(
            "Imported {} FrameWeave clips into separate native files",
            copies.len()
        );
        Ok(())
    }
}
