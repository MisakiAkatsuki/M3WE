//! The AE timeline owns its edits. Only material identities, not layer numbers,
//! are needed for subsequent redraws.
use super::*;
use serde_json::{Value, json};

impl Project {
    fn entry(&self, id: u32, name: &str) -> Result<Value> {
        let info = self.info(id)?;
        let d = self.resolve(id)?;
        Ok(
            json!({"id":id, "name":name,"width":info.w,"height":info.h,"fps":info.fps,
            "frames":info.frames, "end":d.scene.end, "audio":info.audio}),
        )
    }

    pub(super) fn timeline(&self) -> Result<Vec<u8>> {
        let seq = self.doc.output.reel.as_ref();
        let book = self.doc.book.as_ref();
        let mut scenes = Vec::new();
        if let Some(b) = book {
            for (&id, name) in &b.meta.names {
                scenes.push(self.entry(id, name)?);
            }
        } else {
            scenes.push(
                self.entry(
                    1,
                    self.path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("Scene"),
                )?,
            );
        }
        let mut cuts = Vec::new();
        let mut layers = &[][..];
        let mut sequence = None;
        if let Some(reel) = seq
            && !reel.spans.is_empty()
        {
            let b = book.context("シーケンスの構成が不正です")?;
            sequence = Some(self.entry(0, &b.meta.sequence)?);
            layers = &self.doc.output.compositing.layers;
            for s in &reel.spans {
                cuts.push(
                    json!({"id":s.cut.id, "scene":s.cut.scene, "start":s.start,"offset":s.offset,
                    "length":s.len,"blend":s.blend,"effects":!s.cut.effects.is_empty()}),
                );
            }
        }
        let models = self
            .doc
            .scene
            .actors
            .iter()
            .enumerate()
            .filter(|(_, a)| a.accessory.is_empty())
            .map(|(i, a)| json!({"id":i+1,"name":a.model.name}))
            .collect::<Vec<_>>();
        Ok(serde_json::to_vec(
            &json!({"sequence":sequence,"scenes":scenes,"defaultId":self.default_id,
            "cuts":cuts,"layers":layers,"models":models}),
        )?)
    }
}
