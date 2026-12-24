//! Replacing a local preset is an explicit library action. Scene undo covers
//! the linked placements in this document, not external files.
use crate::{clips::StudioClip, edit::Document, presets::Item};
use anyhow::{Result, ensure};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RevisionSource {
    Clip,
    Keys,
    Pose,
}

pub(crate) struct Revision {
    pub(crate) old: Item,
    pub(crate) new: Item,
    pub(crate) source: StudioClip,
    project: u64,
    version: u64,
    pub(crate) links: usize,
}

impl Revision {
    pub(crate) fn prepare(d: &Document, old: Item, mut source: StudioClip) -> Result<Self> {
        ensure!(old.can_update(), "このプリセットは別名で登録してください");
        ensure!(
            source.actor == d.actor,
            "更新元と同じモデルを選択してください"
        );
        let links = old.linked_placements(d).count();
        ensure!(
            links == 0 || !d.has_drafts(),
            "未登録のポーズ・表情を先に登録または破棄してください"
        );
        ensure!(
            d.clip_state.conflict.is_none(),
            "クリップの配置を確定するか、取り消してください"
        );
        source.validate()?;
        source.name = old.name.clone();
        let new = old.revision(d, source.clone())?;
        Ok(Self {
            old,
            new,
            source,
            project: d.mcp_id,
            version: d.version,
            links,
        })
    }
    pub(crate) fn apply(
        &self,
        d: &mut Document,
        confirmed: bool,
    ) -> Result<std::result::Result<usize, usize>> {
        ensure!(
            d.mcp_id == self.project && d.version == self.version,
            "確認中に対象が変わりました。プリセットを選び直してください"
        );
        let save = || self.old.write_revision(&self.new);
        if let Some(id) = self.old.link_id() {
            d.revise_linked(id, &self.source, confirmed, save)
        } else {
            save()?;
            Ok(Ok(0))
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Settings {
    Open(usize),
    Cancel,
    Apply,
    UsePreview,
    Star(usize),
    Remove(usize),
    Anchor(i32),
    Align(crate::presets::PlacementAnchor),
    Gain(i32),
    Length(i32),
}

pub(crate) fn placement_label(clip: &StudioClip) -> String {
    let range = if clip.duration == 0 {
        format!("{} F", clip.start)
    } else {
        format!("{}–{} F", clip.start, clip.end())
    };
    format!("{range}　{}%", percent(clip.gain))
}

pub(crate) fn percent(gain: f32) -> String {
    let number = format!("{:.4}", gain * 100.);
    number.trim_end_matches('0').trim_end_matches('.').to_owned()
}
