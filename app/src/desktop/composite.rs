//! Comparison, picking and intermediate drags are deliberately not document edits.
use super::*;
use crate::compositing::{Compare, Stack};

#[derive(Default)]
pub(super) struct Session {
    owner: Option<u64>,
    pub compare: Compare,
    pub picker: bool,
    pub draft: Option<(u64, u64, Arc<Stack>)>,
}
impl Session {
    /// Keep the workspace, never the other document's comparison or draft.
    pub(super) fn for_document(d: &Document) -> Self {
        Self { owner: Some(d.mcp_id), ..Self::default() }
    }

    pub(super) fn open(&self, d: &Document) -> bool {
        self.owner == Some(d.mcp_id)
    }
    pub(super) fn preview(&self, d: &Document) -> Option<Arc<Stack>> {
        self.draft
            .as_ref()
            .filter(|(owner,version, _)| *owner == d.mcp_id && *version == d.changed)
            .map(|(_, _, s)| s.clone())
    }
}
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(super) enum Control {
    Open {
        open: bool,
    },
    View {
        compare: Compare,
        picker: bool,
    },
    Preview {
        stack: Option<Arc<Stack>>,
        revision: String,
    },
    Commit {
        stack: Arc<Stack>,
        revision: String,
    },
    Histogram,
    Fonts,
    Pick {
        uv: [f32; 2],
    },
}
impl Editor {
    pub(super) fn composite_control(&mut self, cmd: Control) -> Result<Value> {
        use Control::*;
        let d = self.d();
        ensure!(
            self.composite.open(d) || matches!(cmd, Open { .. }|Fonts|Preview{..}|Commit{..}),
            "コンポジットを開いてください"
        );
        let owner = d.mcp_id;
        let count = d.scene.actors.len();
        let changed = d.changed;
        let mut snapshot = false;
        match cmd {
            Fonts => return Ok(json!(crate::title::fonts())),
            Open { open } => {
                if open {
                    self.leave_shelf();
                    self.end_library_preview();
                    self.expression = false;
                    self.starter = false;
                }
                self.composite = if open { Session::for_document(self.d()) } else { Session::default() };
                snapshot = true;
            }
            View { compare, picker } => {
                ensure!(
                    (0.0..=1.).contains(&compare.wipe) && (-3..count as i32).contains(&compare.target),
                    "比較位置または適用先を確認してください"
                );
                self.composite.compare = compare;
                self.composite.picker = picker;
            }
            Preview { stack, revision } => {
                if changed.to_string() != revision {
                    return Ok(Value::Null);
                }
                if let Some(s) = &stack {
                    s.validate(count)?;
                }
                self.composite.draft = stack.map(|s| (owner,changed,s));
            }
            Commit { stack, revision } => {
                self.composite.draft = None;
                ensure!(
                    changed.to_string() == revision,
                    "編集内容が変わりました。もう一度操作してください"
                );
                stack.validate(count)?;
                if self.d().output.compositing!=stack { self.dm().set_compositing(stack); }
                self.starter=false;
                snapshot = true;
            }
            Histogram => {
                if self.play.is_some() || self.recompose || self.owner != Some(owner) {
                    return Ok(Value::Null);
                }
                let Some(gpu) = &self.gpu else {
                    return Ok(Value::Null);
                };
                return Ok(json!(gpu.composite_histogram()?));
            }
            Pick { uv } => {
                ensure!(
                    self.composite.picker
                        && self.owner == Some(owner)
                        && uv.iter().all(|x| (0.0..=1.).contains(x)),
                    "プレビューで適用先を選んでください"
                );
                let slot = self
                    .gpu
                    .as_ref()
                    .context("プレビューの表示を待ってください")?
                    .composite_actor(uv)?;
                ensure!(slot < count as i32, "適用先を選び直してください");
                return Ok(json!(slot));
            }
        }
        if snapshot {
            self.play = None;
            self.residency.play = None;
            self.display_current()?;
            return Ok(self.snapshot());
        }
        if self.play.is_none() {
            self.recompose = true;
        }
        Ok(Value::Null)
    }
}
