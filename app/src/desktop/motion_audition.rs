//! Read-only VMD audition. Only a staged source can be played. Neither the
//! project timeline nor the import plan is used as scratch space.
use super::{Bridge, Document, Editor, Mail};
use crate::{
    model::Model,
    motion::{self, Actor, Motion, Scene},
    render::{Renderer, ToonSource},
    scene,
};
use futures_channel::oneshot;
use serde::Deserialize;
use std::{
    sync::{Arc, mpsc},
    time::Duration,
};

const WIDTH: u32 = 432;
const HEIGHT: u32 = 360;
type Frame = Result<Vec<u8>, &'static str>;
type Reply = oneshot::Sender<Frame>;

#[derive(Deserialize, PartialEq)]
pub(super) struct Key {
    tab: String,
    revision: String,
    source: String,
    actor: usize,
    session: String,
}

pub(super) struct Request {
    key: Key,
    frame: Option<u32>,
    reply: Reply,
}

#[tauri::command]
pub(super) async fn motion_preview(
    bridge: tauri::State<'_, Bridge>,
    key: Key,
    frame: Option<u32>,
) -> Result<tauri::ipc::Response, &'static str> {
    let (reply, rx) = oneshot::channel();
    bridge
        .tx
        .send(Mail::MotionPreview(Request { key, frame, reply }))
        .map_err(|_| "closed")?;
    rx.await
        .map_err(|_| "closed")?
        .map(tauri::ipc::Response::new)
}

pub(super) struct Player {
    key: Key,
    frames: mpsc::SyncSender<(u32, Reply)>,
}

impl Key {
    fn input<'a>(&self, doc: &'a Document, at: u32) -> Option<(&'a Model, Arc<Motion>)> {
        let source = doc.transfer.queue.front()?;
        let actor = doc.scene.actors.get(self.actor)?;
        if self.tab != doc.mcp_id.to_string()
            || self.revision != doc.changed.to_string()
            || self.source != source.id.to_string()
            || !doc.transfer.targets.contains(&self.actor)
            || !actor.accessory.is_empty()
            || at > source.model_end
        {
            return None;
        }
        Some((&actor.model, source.preview_data()?))
    }
}

impl Editor {
    pub(super) fn preview_motion(&mut self, Request { key, frame, reply }: Request) {
        let Some(at) = frame else {
            // A late close from a previous dialog cannot stop its successor.
            if self.motion_preview.as_ref().is_some_and(|p| p.key == key) {
                self.motion_preview = None;
            }
            let _ = reply.send(Ok(Vec::new()));
            return;
        };
        let Some((model, data)) = key.input(self.d(), at) else {
            let _ = reply.send(Err("stale"));
            return;
        };
        let mut pending = (at, reply);
        if let Some(player) = &self.motion_preview
            && player.key == key
        {
            match player.frames.try_send(pending) {
                Ok(()) | Err(mpsc::TrySendError::Full(_)) => return,
                // The model was idle long enough to release GPU resources.
                Err(mpsc::TrySendError::Disconnected(item)) => pending = item,
            }
        }

        // One snapshot and GPU upload per model, never per frame. A bounded
        // channel prevents scrubbing from queuing renders behind the cursor.
        let model = model.clone();
        let toon = self.d().output.toon_source();
        self.motion_preview = None;
        let (frames, rx) = mpsc::sync_channel(1);
        let _ = frames.try_send(pending);
        if std::thread::Builder::new()
            .name("M3WE VMD preview".into())
            .spawn(move || play(model, &data, toon, rx))
            .is_ok()
        {
            self.motion_preview = Some(Player { key, frames });
        }
    }
}

fn preview_scene(model: Model, data: &Motion) -> Result<Scene, &'static str> {
    // TrackMap shares immutable key arrays. Resolve truncated VMD names with
    // exactly the same rules as import, on a private copy of the name maps.
    let mut motion = Motion {
        bones: data.bones.clone(),
        faces: data.faces.clone(),
        switches: data.switches.clone(),
        ..Default::default()
    };
    motion::resolve_vmd_names(&mut motion, &model).map_err(|_| "names")?;
    let bound = model
        .bones
        .iter()
        .any(|b| motion.bones.contains_key(&b.name))
        || model
            .morphs
            .iter()
            .any(|m| motion.faces.contains_key(&m.name));
    let switches = motion.switches.iter().any(|k| {
        !k.visible
            || model.iks.iter().any(|ik| {
                model
                    .bones
                    .get(ik.target)
                    .is_some_and(|bone| k.ik.contains_key(&bone.name))
            })
    });
    if !bound && !switches {
        return Err("unbound");
    }
    let mut scene = scene::new_project();
    scene.width = WIDTH;
    scene.height = HEIGHT;
    scene.actors.push(Actor {
        model,
        motion,
        accessory: vec![],
    });
    scene.frame_first_model();
    Ok(scene)
}

fn play(model: Model, data: &Motion, toon: ToonSource, rx: mpsc::Receiver<(u32, Reply)>) {
    let prepared = preview_scene(model, data).and_then(|scene| {
        let mut renderer = Renderer::new().map_err(|_| "gpu")?;
        renderer.shared_toon = toon;
        renderer.style.ground = false;
        renderer
            .upload(&[&scene.actors[0].model])
            .map_err(|_| "gpu")?;
        Ok((scene, renderer))
    });
    let (scene, mut renderer) = match prepared {
        Ok(ready) => ready,
        Err(error) => {
            if let Ok((_, reply)) = rx.recv() {
                let _ = reply.send(Err(error));
            }
            return;
        }
    };
    while let Ok((at, reply)) = rx.recv_timeout(Duration::from_secs(45)) {
        if reply.is_canceled() {
            continue;
        }
        let poses = scene::pose(&scene, at as f32);
        let mut camera = scene::view_with_pose(&scene, at as f32, &poses);
        camera.aspect = WIDTH as f32 / HEIGHT as f32;
        camera.distance *= 1.18;
        // Allow small movements in the shot. Follow large root translations
        // deterministically, including on a seek without any preceding frames.
        let model = &scene.actors[0].model;
        if let Some((bone, joint)) = model
            .bones
            .iter()
            .zip(&poses[0].joints)
            .find(|(b, _)| b.name == "センター" || b.name.eq_ignore_ascii_case("center"))
        {
            let travel = *joint - bone.pos;
            let margin = glam::Vec3::splat(camera.distance.abs() * 0.05);
            camera.target += travel - travel.clamp(-margin, margin);
        }
        let image = renderer
            .draw(&poses, &camera, WIDTH, HEIGHT)
            .map(|mut bgra| {
                for pixel in bgra.chunks_exact_mut(4) {
                    pixel.swap(0, 2);
                }
                bgra
            })
            .map_err(|_| "gpu");
        let _ = reply.send(image);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        model::{Bone, Morph},
        motion::{BoneKey, CameraKey, FaceKey, SwitchKey},
        transfer,
    };
    use anyhow::Result;

    fn model() -> Model {
        let mut model = Model::default();
        model.bones.push(Bone {
            name: "センター".into(),
            ..Default::default()
        });
        model.morphs.push(Morph {
            name: "笑い".into(),
            ..Default::default()
        });
        model
    }

    #[test]
    fn audition_isolated_from_edits_and_stale_queue_entries() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("take.vmd");
        let mut incoming = Motion::default();
        incoming.bones.insert(
            "センター".into(),
            vec![BoneKey {
                frame: 40,
                pos: glam::Vec3::X,
                rot: glam::Quat::IDENTITY,
                ..Default::default()
            }],
        );
        incoming.camera.push(CameraKey {
            frame: 180,
            fov: 30.,
            ..Default::default()
        });
        motion::save_vmd(&path, &incoming)?;
        let mut scene = scene::new_project();
        let mut existing = Motion::default();
        existing.faces.insert(
            "笑い".into(),
            vec![FaceKey {
                frame: 9,
                value: 0.5,
            }],
        );
        scene.actors.push(Actor {
            model: model(),
            motion: existing,
            accessory: vec![],
        });
        let mut doc = Document::new(scene, None);
        doc.seek(9);
        let before = (doc.changed, doc.version, doc.frame);
        for _ in 0..2 {
            doc.stage_motion(transfer::read_source(&path)?, 0, 9);
        }
        let source = doc.transfer.queue.front().unwrap();
        assert_eq!(source.model_end, 40);
        let key = Key {
            tab: doc.mcp_id.to_string(),
            revision: doc.changed.to_string(),
            actor: 0,
            session: "A".into(),
            source: source.id.to_string(),
        };
        assert!(key.input(&doc, 41).is_none());
        let (model, data) = key.input(&doc, 40).unwrap();
        let sample = preview_scene(model.clone(), &data).unwrap();
        assert!(sample.actors[0].motion.faces.is_empty());
        assert!(sample.actors[0].motion.bones.contains_key("センター"));
        assert!(sample.camera.is_empty());
        assert_eq!(data.camera.len(), 1);
        doc.configure_motion(transfer::Action::Cancel)?;
        assert!(key.input(&doc, 0).is_none());
        assert!(doc.scene.actors[0].motion.bones.is_empty());
        assert_eq!(doc.scene.actors[0].motion.faces["笑い"][0].value, 0.5);
        assert_eq!((doc.changed, doc.version, doc.frame), before);
        Ok(())
    }

    #[test]
    fn face_only_motion_works_but_unknown_tracks_do_not_play() {
        let mut motion = Motion::default();
        motion.switches.push(SwitchKey {
            visible: true,
            ik: [("Unknown".into(), false)].into(),
            ..Default::default()
        });
        motion
            .faces
            .insert("別のモーフ".into(), vec![FaceKey::default()]);
        assert!(matches!(preview_scene(model(), &motion), Err("unbound")));
        motion.faces.insert(
            "笑い".into(),
            vec![FaceKey {
                frame: 0,
                value: 0.7,
            }],
        );
        let scene = preview_scene(model(), &motion).unwrap();
        assert_eq!(scene.actors[0].motion.faces["笑い"][0].value, 0.7);
    }
}
