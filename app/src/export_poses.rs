//! Keep the CPU at most one pose ahead of the GPU. Only the producer
//! touches the export physics clock. All rendering, progress and file
//! publication stay on the export thread, in the original frame order.
use super::{Job, Scene};
use crate::physics::Cache;
use crate::scene::{self, PlaybackMeshes, Pose};
use anyhow::{Context, Result};
use std::{sync::mpsc, thread};

struct Evaluator<'a> {
    scene: &'a Scene,
    job: &'a Job,
    cache: &'a mut Cache,
    history: bool,
    meshes: PlaybackMeshes,
}

impl Evaluator<'_> {
    fn sample(&mut self, n: u32) -> Vec<Pose> {
        let s = self.scene;
        let job = self.job;
        let frame = job.at(s, n).min(1_000_000.);
        scene::evaluate_frame(s, || {
            let rig = self.cache.rigs(s, frame, job.version, &job.physics, false, self.history);
            self.meshes.skin(s, frame, rig, job.version)
        })
    }
}

fn worthwhile(s: &Scene, count: u32) -> bool {
    if count < 3 || s.actors.is_empty() {
        return false;
    }
    // Limit the extra vertex and joint storage. Charge UV channels at their
    // full size even if no key activates the morph on this frame.
    let mut bytes = 0usize;
    let mut deforming = 0usize;
    for actor in &s.actors {
        let m = &actor.model;
        let uv = m.morphs.iter().any(|v| v.kind == 3);
        let extra = m.morphs.iter().any(|v| (4..=7).contains(&v.kind));
        let stride = 24 + 8 * usize::from(uv) + 72 * usize::from(extra);
        bytes = bytes.saturating_add(m.vertices.len().saturating_mul(stride))
            .saturating_add(m.bones.len().saturating_mul(28));
        if bytes > 16 << 20 {
            return false;
        }
        if actor.accessory.is_empty() {
            deforming += m.vertices.len();
        }
    }
    deforming >= 8192 && thread::available_parallelism().is_ok_and(|n| n.get() >= 2)
}

pub(super) struct Frames<'a> {
    source: Source<'a>,
    version: u64,
}

enum Source<'a> {
    Inline(Evaluator<'a>),
    Ahead {
        ready: mpsc::Receiver<Vec<Pose>>,
        recycle: mpsc::SyncSender<Vec<Pose>>,
    },
}

impl<'a> Frames<'a> {
    pub(super) fn new<'env: 'a>(
        scope: &'a thread::Scope<'a, 'env>,
        scene: &'a Scene,
        job: &'a Job,
        cache: &'a mut Cache,
        history: bool,
    ) -> Result<Self> {
        let mut evaluator = Evaluator {
            scene, job, cache, history, meshes: PlaybackMeshes::default(),
        };
        let count = job.count();
        let version = job.version;
        if !worthwhile(scene, count) {
            return Ok(Self { source: Source::Inline(evaluator), version });
        }
        // No pending queue. Sending frame n must finish before work on
        // frame n+1 starts. From n=2 reuse the storage returned for n-2.
        let (send, ready) = mpsc::sync_channel(0);
        let (recycle, returned) = mpsc::sync_channel::<Vec<Pose>>(2);
        thread::Builder::new().name("m3we-pose".into()).spawn_scoped(scope, move || {
            for n in 0..count {
                if n >= 2 {
                    let Ok(mut old) = returned.recv() else { break };
                    evaluator.meshes.recycle(version, &mut old);
                }
                let pose = evaluator.sample(n);
                if send.send(pose).is_err() {
                    break;
                }
            }
        })?;
        Ok(Self { source: Source::Ahead { ready, recycle }, version })
    }

    pub(super) fn next(&mut self, n: u32) -> Result<Vec<Pose>> {
        match &mut self.source {
            Source::Inline(evaluator) => Ok(evaluator.sample(n)),
            Source::Ahead { ready, .. } => ready.recv().context("ポーズの計算が中断されました"),
        }
    }

    pub(super) fn recycle(&mut self, mut pose: Vec<Pose>) {
        match &mut self.source {
            Source::Inline(evaluator) => evaluator.meshes.recycle(self.version, &mut pose),
            Source::Ahead { recycle, .. } => {
                // The receiver may already be gone on the last two frames.
                let _ = recycle.send(pose);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{model::{Model, Morph, Vertex}, motion::{Actor, FaceKey, Motion}};
    use glam::Vec3;

    #[test]
    fn half_frames_are_ordered_and_cancellation_releases_both_buffers() -> Result<()> {
        let mut scene = scene::blank();
        let mut motion = Motion::default();
        motion.faces.insert("shape".into(), vec![
            FaceKey { frame: 0, value: 0. },
            FaceKey { frame: 3, value: 1. },
        ]);
        scene.actors.push(Actor {
            model: Model {
                vertices: vec![Vertex::default(); 8192],
                morphs: vec![Morph {
                    name: "shape".into(),
                    kind: 1,
                    offsets: vec![(0, Vec3::Y)],
                    ..Default::default()
                }],
                morph_order: vec![0],
                ..Default::default()
            },
            motion,
            accessory: vec![],
        });
        let job = Job { start: 0, end: 3, sequence: true, fps: 60, ..Job::default() };
        assert!(!worthwhile(&scene, 1));
        let mut cache = Cache::default();
        for stop in [0, 1, 2, job.count()] {
            thread::scope(|scope| -> Result<()> {
                let mut frames = Frames::new(scope, &scene, &job, &mut cache, true)?;
                for n in 0..stop {
                    let pose = frames.next(n)?;
                    let direct = scene::pose(&scene, job.at(&scene, n));
                    assert_eq!(pose[0].positions, direct[0].positions);
                    assert_eq!(pose[0].normals, direct[0].normals);
                    if n == 1 && stop == 2 {
                        // Cancellation while drawing, before the pose is returned.
                        return Ok(());
                    }
                    frames.recycle(pose);
                }
                Ok(())
            })?;
        }
        Ok(())
    }
}
