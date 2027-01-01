//! A gallery owns one offscreen model, with no project motion, playback or history.
//! Keep the texture upload between tiles and release it on close or idle.
use super::*;
use crate::{
    model::Model,
    motion::{Actor, FaceKey},
    render::ToonSource,
    scene::{self, Camera},
};

#[derive(Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(super) struct Owner {
    tab: String,
    version: String,
    actor: usize,
    session: String,
}

#[derive(Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
enum Lens {
    Auto,
    Face,
    Whole,
    View,
}

#[derive(Deserialize)]
pub(super) struct Sample {
    name: String,
    lens: Lens,
    neutral: bool,
}

type Answer = oneshot::Sender<String>;
pub(super) struct Request(Owner, Option<Sample>, Answer);
pub(super) struct Gallery {
    owner: Owner,
    tx: mpsc::SyncSender<(Sample, Answer)>,
}

#[tauri::command]
pub(super) async fn morph_image(
    bridge: tauri::State<'_, Bridge>,
    owner: Owner,
    sample: Option<Sample>,
) -> std::result::Result<String, ()> {
    let (reply, rx) = oneshot::channel();
    bridge.tx.send(Mail::MorphImage(Request(owner, sample, reply))).map_err(|_| ())?;
    rx.await.map_err(|_| ())
}

impl Editor {
    pub(super) fn morph_image(&mut self, Request(owner, sample, reply): Request) {
        let Some(sample) = sample else {
            if self.gallery.as_ref().is_some_and(|g| g.owner == owner) {
                self.gallery = None;
            }
            let _ = reply.send(String::new());
            return;
        };
        let d = self.d();
        if d.mcp_id.to_string() != owner.tab || d.version.to_string() != owner.version
            || d.actor != owner.actor || d.is_sequence() || self.shutdown {
            return;
        }
        let Some(actor) = d.scene.actors.get(d.actor).filter(|a| a.accessory.is_empty()) else { return };
        let mut batch = (sample, reply);
        if let Some(gallery) = &self.gallery && gallery.owner == owner {
            match gallery.tx.try_send(batch) {
                Ok(()) | Err(mpsc::TrySendError::Full(_)) => return,
                Err(mpsc::TrySendError::Disconnected(item)) => batch = item,
            }
        }
        let model = actor.model.clone();
        let toon = d.output.toon_source();
        let view = self.shot.as_ref().and_then(|s| s.pick_data(d)).map(|(cam, _)| cam)
            .or(d.orbit);
        let (tx, rx) = mpsc::sync_channel(1);
        self.gallery = Some(Gallery { owner, tx });
        tauri::async_runtime::spawn_blocking(move || {
            let Ok(mut studio) = Studio::new(model, toon, view) else { return };
            loop {
                let (sample, reply) = batch;
                if !reply.is_canceled() && let Ok(image) = studio.image(&sample) {
                    let _ = reply.send(image);
                }
                let Ok(next) = rx.recv_timeout(Duration::from_secs(30)) else { break };
                batch = next;
            }
        });
    }
}

struct Studio {
    doc: Document,
    renderer: Renderer,
    whole: Camera,
    face: Camera,
    view: Option<Camera>,
    has_head: bool,
}

fn isolated(model: Model) -> Document {
    let mut doc = Document::new_blank();
    doc.scene.actors.push(Actor { model, motion: Default::default(), accessory: vec![] });
    doc
}

fn set_sample(actor: &mut Actor, sample: &Sample, has_head: bool) -> Result<Lens> {
    let m = actor.model.morphs.iter().find(|m| m.name == sample.name)
        .context("モーフが見つかりません")?;
    actor.motion.faces.clear();
    if !sample.neutral {
        actor.motion.faces.insert(m.name.clone(), vec![FaceKey { frame: 0, value: 1. }]);
    }
    Ok(match sample.lens {
        Lens::Auto if has_head && matches!(m.panel, 1..=3) => Lens::Face,
        Lens::Auto => Lens::Whole,
        lens => lens,
    })
}

impl Studio {
    fn new(model: Model, toon: ToonSource, view: Option<Camera>) -> Result<Self> {
        let has_head = model.bones.iter().any(|b| matches!(b.name.as_str(), "頭" | "左目" | "右目")
            || b.name.eq_ignore_ascii_case("head") || b.english_name.eq_ignore_ascii_case("head"));
        let doc = isolated(model);
        let poses = scene::pose(&doc.scene, 0.);
        let whole = crate::viewport::initial_work_camera(&poses, &doc, 1.)
            .context("表示できる頂点がありません")?;
        let face = doc.expression_camera(&poses, Camera { aspect: 1., ..Camera::default() }, false);
        let mut renderer = Renderer::for_preview(LiveQuality::default())?;
        renderer.shared_toon = toon;
        renderer.style.transparent = true;
        renderer.style.ground = false;
        renderer.upload(&[&doc.scene.actors[0].model])?;
        Ok(Self { doc, renderer, whole, face, view, has_head })
    }

    fn image(&mut self, sample: &Sample) -> Result<String> {
        const SIDE: u32 = 320;
        // Fix the camera from the neutral pose, even for a morph that moves
        // the head or hides an entire material.
        let lens = set_sample(&mut self.doc.scene.actors[0], sample, self.has_head)?;
        let camera = match lens {
            Lens::Face => self.face,
            Lens::View => self.view.context("視点を取得できません")?,
            _ => self.whole,
        };
        let poses = scene::pose(&self.doc.scene, 0.);
        let pixels = self.renderer.draw(&poses, &camera, SIDE, SIDE)?;
        let frame = image::RgbaImage::from_raw(SIDE, SIDE, pixels).context("画像サイズが不正です")?;
        output::image_url(&frame, SIDE, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(name: &str) -> Sample {
        Sample { name: name.into(), lens: Lens::Auto, neutral: false }
    }

    #[test]
    fn morph_gallery_samples_one_channel_without_editing_the_source() -> Result<()> {
        let mut source = crate::test_scene::scene();
        let original = &mut source.actors[0];
        original.motion.faces.insert("あ".into(), vec![FaceKey { frame: 7, value: 0.45 }]);
        let before = original.motion.faces.clone();
        let mut doc = isolated(original.model.clone());
        let actor = &mut doc.scene.actors[0];
        assert!(set_sample(actor, &sample("まばたき"), true)? == Lens::Face);
        assert!(set_sample(actor, &sample("あ"), false)? == Lens::Whole);
        assert_eq!(actor.motion.faces.len(), 1);
        assert_eq!(actor.motion.faces["あ"][0].value, 1.);
        assert!(set_sample(actor, &Sample { neutral: true, ..sample("あ") }, true)? == Lens::Face);
        assert!(actor.motion.faces.is_empty());
        assert!(set_sample(actor, &sample("unknown"), true).is_err());
        assert_eq!(original.motion.faces, before);
        Ok(())
    }

    #[test]
    #[ignore = "requires a GPU adapter"]
    fn morph_gallery_reuses_the_same_view_and_restores_the_neutral_mesh() -> Result<()> {
        let mut model = crate::test_scene::scene().actors.remove(0).model;
        model.morphs[0].panel = 4;
        let name = model.morphs[0].name.clone();
        let mut studio = Studio::new(model, ToonSource::Automatic, None)?;
        let neutral = Sample { neutral: true, ..sample(&name) };
        let before = studio.image(&neutral)?;
        assert_ne!(before, studio.image(&sample(&name))?);
        assert_eq!(before, studio.image(&neutral)?);
        Ok(())
    }
}
