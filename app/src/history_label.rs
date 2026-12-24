//! Describe the edit that will actually run. Never infer its scope from
//! the current panel, which may have changed since the edit was committed.
use super::{Document, HistoryChange};

#[derive(Clone, Copy)]
pub(crate) enum HistoryAction {
    Timing { count: usize, before: (u32, u32), after: (u32, u32) },
    Interpolation,
    KeyValue,
    GraphMove,
    Keys,
    ClipBind,
    ClipPlace,
    ClipUpdate,
    ClipDuplicate,
    ClipDelete,
    ClipUnlink,
    ClipExpand { clips: usize, tracks: usize, by_keys: bool },
    Controls,
    Markers,
    Playback,
    Sequence,
    PhraseRange,
    PhraseReading,
    PhraseTiming,
    PhraseOpening,
    PhraseGain,
    PhraseShape,
    PhraseMapping,
    PhraseLock,
    PhrasePause,
    PhraseEdit,
    WorkRange,
    AddAsset,
    Order,
    Rig(crate::rig::Action),
    Gaze,
    TargetCamera,
    CameraRig,
    MoveCameraCut,
    Physics,
    Corrections,
}

impl HistoryAction {
    fn text(self, en: bool, redo: bool) -> (&'static str, &'static str) {
        macro_rules! action {
            ($ja:literal, $en:literal) => {
                match (en, redo) {
                    (false, false) => (concat!($ja, "を元に戻す"), concat!($ja, "を元に戻しました")),
                    (false, true) => (concat!($ja, "をやり直す"), concat!($ja, "をやり直しました")),
                    (true, false) => (concat!("Undo ", $en), concat!("Undid ", $en)),
                    (true, true) => (concat!("Redo ", $en), concat!("Redid ", $en)),
                }
            };
        }
        match self {
            Self::Timing { .. } => action!("キーの時刻変更", "key timing change"),
            Self::Interpolation => action!("補間の変更", "interpolation change"),
            Self::KeyValue => action!("キーの値の変更", "key value change"),
            Self::GraphMove => action!("キーの移動", "key move"),
            Self::Keys => action!("キーの編集", "key edit"),
            Self::ClipBind => action!("クリップの登録", "clip registration"),
            Self::ClipPlace => action!("クリップの配置", "clip placement"),
            Self::ClipUpdate => action!("クリップの更新", "clip update"),
            Self::ClipDuplicate => action!("クリップの複製", "clip duplication"),
            Self::ClipDelete => action!("クリップの削除", "clip deletion"),
            Self::ClipUnlink => action!("クリップのリンク解除", "clip unlink"),
            Self::ClipExpand { by_keys: false, .. } => action!("クリップの展開", "clip conversion"),
            Self::ClipExpand { by_keys: true, .. } => action!("キー編集とクリップ解除", "key edit and clip conversion"),
            Self::Controls => action!("制御キーの編集", "control key edit"),
            Self::Markers => action!("マーカーの編集", "marker edit"),
            Self::Playback => action!("再生範囲の変更", "playback range change"),
            Self::Sequence => action!("シーケンスの編集", "sequence edit"),
            Self::PhraseRange => action!("口パク区間の変更", "lip sync range change"),
            Self::PhraseReading => action!("読みの変更", "reading change"),
            Self::PhraseTiming => action!("音のタイミング調整", "sound timing change"),
            Self::PhraseOpening => action!("口の開きの変更", "mouth opening change"),
            Self::PhraseGain => action!("全体の開きの変更", "overall opening change"),
            Self::PhraseShape => action!("口の形の変更", "mouth shape change"),
            Self::PhraseMapping => action!("口の形の割り当て", "mouth shape assignment"),
            Self::PhraseLock => action!("音の固定設定", "sound lock change"),
            Self::PhrasePause => action!("間の長さの変更", "pause length change"),
            Self::PhraseEdit => action!("口パクの調整", "lip sync edit"),
            Self::WorkRange => action!("作業区間の編集", "work range edit"),
            Self::MoveCameraCut => action!("カメラの切り替え位置の移動", "camera cut move"),
            Self::Gaze => action!("視線の追従", "gaze tracking"),
            Self::TargetCamera => action!("ターゲットカメラの設定", "camera target"),
            Self::CameraRig => action!("カメラリグの設定", "camera rig"),
            Self::Rig(command) => {
                use crate::rig::Action::*;
                match command {
                    AddCamera => action!("カメラの追加", "add camera"),
                    AddTargetCamera => action!("ターゲットカメラの追加", "add target camera"),
                    RemoveCamera => action!("カメラの削除", "delete camera"),
                    Base => action!("基本カメラの変更", "base camera change"),
                    Cut => action!("カメラの切り替え", "camera cut"),
                    RemoveCut => action!("カメラの切り替えを解除", "remove camera cut"),
                    AddLight(_) => action!("ライトの追加", "add light"),
                    RemoveLight => action!("ライトの削除", "delete light"),
                    ToggleLight => action!("ライトのオン・オフ", "toggle light"),
                    _ => action!("カメラ・ライトの設定", "camera and light settings"),
                }
            }
            Self::AddAsset => action!("素材の追加", "add asset"),
            Self::Order => action!("順序の変更", "order change"),
            Self::Physics => action!("物理設定の変更", "physics change"),
            Self::Corrections => action!("補正レイヤーの編集", "correction layer edit"),
        }
    }

    pub(crate) fn label(self, en: bool, redo: bool) -> &'static str {
        self.text(en, redo).0
    }

    pub(crate) fn result(self, en: bool, redo: bool) -> String {
        let message = self.text(en, redo).1;
        if let Self::ClipExpand { clips, tracks, .. } = self {
            let state = match (en, redo) {
                (false, false) => "復元",
                (false, true) => "解除",
                (true, false) => "restored",
                (true, true) => "removed",
            };
            return if en {
                let c = if clips == 1 { "clip" } else { "clips" };
                let t = if tracks == 1 { "track" } else { "tracks" };
                format!("{message}    {clips} {c} {state} · {tracks} {t}")
            } else {
                format!("{message}　クリップ {clips} 件を{state}（{tracks} トラック）")
            };
        }
        let Self::Timing { count, before, after } = self else { return message.into() };
        let (first, last) = if redo { after } else { before };
        let span = if first == last { format!("{first} F") } else { format!("{first} – {last} F") };
        let unit = if !en { "キー" } else if count == 1 { "key" } else { "keys" };
        format!("{message}    {count} {unit}    {span}")
    }
}

impl Document {
    pub(crate) fn clip_history_blocker(&self, redo: bool) -> Option<&'static str> {
        if self.ground_preview_open() || self.has_drafts() || (redo && self.can_restore_pose()) {
            return None;
        }
        let entry = if redo { self.redo.last()? } else { self.undo.last()? };
        // Only a clip history step replaces the active clip editor state.
        if !self.has_clip_history(entry.change_id) { return None; }
        self.clip_switch_hint(self.english_ui)
    }

    pub(crate) fn history_action(&self, redo: bool) -> Option<HistoryAction> {
        let entry = if redo { self.redo.last()? } else { self.undo.last()? };
        if let Some(label) = self.clip_history_label(entry.change_id) { return Some(label); }
        if let Some(action) = entry.action { return Some(action); }
        Some(match &entry.change {
            HistoryChange::Tracks(edit) if edit.keys_only => HistoryAction::Keys,
            HistoryChange::Markers(_) => HistoryAction::Markers,
            HistoryChange::LoopRange(..) => HistoryAction::Playback,
            HistoryChange::Sequence(_) | HistoryChange::Source(..) => HistoryAction::Sequence,
            HistoryChange::WorkRange(..) => HistoryAction::WorkRange,
            HistoryChange::CameraCut(Some((a, ..)), Some((b, ..))) if a != b => HistoryAction::MoveCameraCut,
            HistoryChange::CameraCut(_, None) => HistoryAction::Rig(crate::rig::Action::RemoveCut),
            HistoryChange::CameraCut(..) => HistoryAction::Rig(crate::rig::Action::Cut),
            HistoryChange::Rig(_) => return None,
            HistoryChange::Addition(_) => HistoryAction::AddAsset,
            HistoryChange::Order(_) => HistoryAction::Order,
            HistoryChange::Physics(..) => HistoryAction::Physics,
            HistoryChange::Corrections(..) => HistoryAction::Corrections,
            HistoryChange::Tracks(_) | HistoryChange::Property(_) | HistoryChange::Output(_) => return None,
        })
    }

    pub(crate) fn describe_edit(&mut self, previous: u64, action: HistoryAction) {
        if self.changed != previous
            && let Some(entry) = self.undo.last_mut()
            && entry.change_id == self.changed
        {
            entry.action = Some(action);
        }
    }

    pub(crate) fn describe_retime(&mut self, previous: u64, original: Option<(u32, u32)>) {
        use crate::sheet::Mode;
        if self.changed != previous && let Some(before) = original && let Some(after) = self.sheet_limits() {
            let count = self.time_field_count();
            let Some(entry) = self.undo.last_mut().filter(|e| e.change_id == self.changed) else { return; };
            entry.action = Some(HistoryAction::Timing { count, before, after });
            // Like a drag, moving keys by shortcut has two fixed selections.
            // A later filter or click must not become the selection on redo.
            if matches!(self.timeline.mode, Mode::Graph | Mode::Axes)
                && let HistoryChange::Tracks(edit) = &mut entry.change
            {
                edit.graph_selection = Some(self.sel.clone());
            }
        }
    }
}
