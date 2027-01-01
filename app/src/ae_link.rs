//! Headless local renderer for the After Effects plug-ins. No listening socket,
//! JSX execution, editor window or project writes. The parent owns both pipes.
use super::{
    Format, Job, MatteMode, RenderMap, ShadowPass, Surface, map_output, media_ae, media_audio,
    sequence_render, valid_output_size,
};
use crate::{app::Cmd, assembly, edit::Document, physics::Cache, scene};
use anyhow::{Context, Result, bail, ensure};
use glam::{EulerRot, Mat3, Quat, Vec3};
use serde::Deserialize;
use std::{
    collections::VecDeque,
    fs,
    io::{self, BufRead, Read, Write},
    path::PathBuf,
    sync::Arc,
    time::SystemTime,
};

#[path = "ae_gpu_buffer.rs"]
mod exchange;
#[path = "ae_link_render.rs"]
mod render;
#[path = "ae_link_rig.rs"]
mod rig;
#[path = "ae_timeline.rs"]
mod timeline;
#[cfg(feature = "mmd-io")]
#[path = "ae_vmd.rs"]
mod vmd;

const MAX_REQUEST: u64 = 256 * 1024;
const MAX_REPLY: usize = 128 * 1024 * 1024;
const MAX_CACHED: usize = 96 * 1024 * 1024;

// Source time is in seconds, never the composition's frame number.
// The public exchange format is documented beside the host adapters.
#[derive(Default, Deserialize, Debug, PartialEq, Clone)]
#[serde(default, deny_unknown_fields)]
struct Request {
    path: PathBuf,
    op: u8,
    time: f64,
    w: u32,
    h: u32,
    scene: u32,
    // Identity of the original edit, independent of AE's layer timing.
    cut: u32,
    adjustment: u32,
    payload: usize,
    gpu: Option<exchange::Target>,
    motions: Vec<MotionLink>,
    camera: usize,
    view: Option<[f32; 10]>,
    lighting: u8,
    lights: Vec<[f32; 7]>,
    pass: u8,
    actor: usize,
    visibility: u8,
    hidden: Vec<usize>,
    alpha: bool,
    bypass: bool,
    quality: u8,
    near: f32,
    far: f32,
    start: i64,
    count: u32,
    step: f64,
    bone: usize,
    extract: u8,
}
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
struct MotionLink {
    path: PathBuf,
    actor: usize,
    start: u32,
}
#[derive(Clone, Copy, Default)]
struct Info {
    w: u32,
    h: u32,
    fps: u32,
    frames: u32,
    audio: bool,
}

type Pixels = Arc<Vec<u8>>;
struct Reply {
    info: Info,
    kind: u32,
    data: Pixels,
}
impl Reply {
    fn write(self, out: &mut impl Write) -> Result<()> {
        let Info {
            w,
            h,
            fps,
            frames,
            audio,
        } = self.info;
        ensure!(self.data.len() <= MAX_REPLY, "応答が大きすぎます");
        for v in [
            u32::from_le_bytes(*b"M3L1"),
            self.kind,
            w,
            h,
            fps,
            frames,
            if audio { 48000 } else { 0 },
            self.data.len() as u32,
        ] {
            out.write_all(&v.to_le_bytes())?;
        }
        out.write_all(&self.data)?;
        out.flush()?;
        Ok(())
    }
}

struct Project {
    path: PathBuf,
    stamp: Vec<(SystemTime, u64)>,
    motions: Vec<MotionLink>,
    doc: Box<Document>,
    default_id: u32,
    audio: Option<media_audio::Mix>,
    surfaces: Vec<render::Slot>,
    exchange: exchange::Slots,
    frames: VecDeque<(Request, Pixels)>,
}
impl Project {
    fn open(path: PathBuf, stamp: Vec<(SystemTime, u64)>, motions: &[MotionLink]) -> Result<Self> {
        let mut doc = if motions.is_empty() {
            Box::new(Document::open(&path)?)
        } else {
            let (mut scene, settings) = crate::motion::open_pmm(&path)?;
            for m in motions {
                let index = m.actor.checked_sub(1).context("モデルを指定してください")?;
                ensure!(
                    scene
                        .actors
                        .get(index)
                        .is_some_and(|a| a.accessory.is_empty()),
                    "対象モデルがありません"
                );
                crate::project::import_at(&mut scene, index, &m.path, m.start)?;
            }
            Box::new(Document::from_open(&path, scene, settings)?)
        };
        #[cfg(feature="mme-runtime")]
        if crate::project::extension(&path)=="m3we"{
            crate::mme_portable::output::restore(&path,&mut doc)?;
        }
        let default_id = if let Some(b) = &doc.book {
            if !b.meta.edit.cuts.is_empty() {
                0
            } else {
                b.meta.last_scene
            }
        } else {
            1
        };
        if doc.book.is_some() {
            doc.switch_slot(default_id)?;
        }
        Ok(Self {
            path,
            stamp,
            motions: motions.to_vec(),
            doc,
            default_id,
            audio: None,
            surfaces: vec![],
            exchange: exchange::Slots::default(),
            frames: VecDeque::new(),
        })
    }
    fn resolve(&self, id: u32) -> Result<&Document> {
        let id = if id == 0 { self.default_id } else { id };
        self.doc
            .scene_slot(id)
            .context("指定したシーンがありません")
    }
    fn info(&self, id: u32) -> Result<Info> {
        let d = self.resolve(id)?;
        let mut j = d.job(&Cmd::RenderJob);
        j.start = 0;
        j.end = d.scene.end;
        j.sequence = true;
        let (w, h) = j.size(&d.scene);
        ensure!(
            valid_output_size(w.into(), h.into()) && (1..=240).contains(&j.fps),
            "出力設定が無効です"
        );
        Ok(Info {
            w,
            h,
            fps: j.fps,
            frames: j.count(),
            audio: j.audio.is_some() || j.scene_sound(),
        })
    }
    fn answer(&mut self, mut r: Request, input: &[u8]) -> Result<Reply> {
        let mut info = self.info(r.scene)?;
        if let Some(target) = r.gpu {
            ensure!(
                matches!(r.op, 1 | 6)
                    && r.payload == 0
                    && r.pass <= 16
                    && r.quality <= 2
                    && r.visibility <= 2
                    && r.lighting <= 2
                    && r.lights.len() <= 8
                    && valid_output_size(r.w.into(), r.h.into()),
                "GPU 転送の描画条件が無効です"
            );
            info.w = r.w;
            info.h = r.h;
            // Do not populate or consult the host pixel cache. The worker
            // sends only the description of the outstanding GPU allocation.
            let data = if r.op == 6 {
                self.shared_grade(&r, target)?
            } else {
                ensure!(target.input == 0, "GPU 転送の指定が無効です");
                let image = self.image(&r)?.device()?;
                self.exchange.publish(target, &image)?
            };
            return Ok(Reply {
                info,
                kind: if r.op == 6 { 0x8000_0007 } else { 0x8000_0001 },
                data: Arc::new(data),
            });
        }
        let (kind, data) = match r.op {
            0 => (0, Arc::new(Vec::new())),
            1 => {
                if r.w == 0 {
                    r.w = info.w;
                }
                if r.h == 0 {
                    r.h = info.h;
                }
                info.w = r.w;
                info.h = r.h;
                ensure!(
                    valid_output_size(r.w.into(), r.h.into())
                        && r.pass <= 17
                        && r.quality <= 2
                        && r.visibility <= 2
                        && r.lighting <= 2
                        && r.lights.len() <= 8,
                    "描画条件が無効です"
                );
                let kind = if r.pass == 17 { 3 } else { 1 };
                let pixels = if let Some(i) = self.frames.iter().position(|(k, _)| k == &r) {
                    let entry = self.frames.remove(i).unwrap();
                    let pixels = entry.1.clone();
                    self.frames.push_back(entry);
                    pixels
                } else {
                    let pixels = Arc::new(self.image(&r)?.host()?);
                    ensure!(
                        pixels.len() == r.w as usize * r.h as usize * 4,
                        "画像の大きさが一致しません"
                    );
                    if pixels.len() <= MAX_CACHED {
                        while self.frames.len() >= 16
                            || self.frames.iter().map(|e| e.1.len()).sum::<usize>() + pixels.len()
                                > MAX_CACHED
                        {
                            self.frames.pop_front();
                        }
                        self.frames.push_back((r, pixels.clone()));
                    }
                    pixels
                };
                (kind, pixels)
            }
            2 => {
                ensure!(
                    r.scene == 0
                        && info.audio
                        && r.count <= 1_048_576
                        && r.start.abs_diff(0) <= 10_000_000_000,
                    "音声の取得範囲が無効です"
                );
                let audio = self.audio.get_or_insert_with(|| {
                    media_audio::Mix::for_link(&self.doc.output, self.doc.scene.end)
                });
                let samples = audio.read(r.start, r.count as usize)?;
                (2, Arc::new(bytemuck::cast_slice(&samples).to_vec()))
            }
            3 => (4, Arc::new(self.extract(&r)?)),
            4 => (5, Arc::new(self.catalogue(&r)?.into_bytes())),
            5 => (6, Arc::new(self.timeline()?)),
            6 => {
                info.w = r.w;
                info.h = r.h;
                (7, Arc::new(self.grade(&r, input)?))
            }
            _ => bail!("不明なリクエストです"),
        };
        Ok(Reply { info, kind, data })
    }
}

#[derive(Default)]
struct Worker {
    files: VecDeque<Project>,
}
impl Worker {
    fn answer(&mut self, mut r: Request, input: &[u8], mmd: bool) -> Result<Reply> {
        #[cfg(feature = "mmd-io")]
        if mmd && matches!(r.op, 7..=9) {
            return vmd::command(&r, input);
        }
        ensure!(
            r.path.is_absolute()
                && crate::project::extension(&r.path) == (if mmd { "pmm" } else { "m3we" }),
            "読み込みプラグインとファイル形式が一致しません"
        );
        let path = crate::project::local(&r.path, false)?;
        ensure!(
            r.motions.len() <= if mmd { 128 } else { 0 },
            "モーション指定が無効です"
        );
        let stamp_of = |p: &PathBuf| -> Result<_> {
            let meta = fs::metadata(p)?;
            Ok((meta.modified()?, meta.len()))
        };
        let mut stamp = vec![stamp_of(&path)?];
        #[cfg(feature="mme-runtime")]
        if !mmd{stamp.push(crate::mme_portable::output::stamp(&path)?);}
        for m in &mut r.motions {
            ensure!(
                m.path.is_absolute()
                    && crate::project::extension(&m.path) == "vmd"
                    && m.start <= 1_000_000
                    && m.actor != 0,
                "VMDの参照先が無効です"
            );
            m.path = crate::project::local(&m.path, false)?;
            stamp.push(stamp_of(&m.path)?);
        }
        if let Some(i) = self
            .files
            .iter()
            .position(|p| p.path == path && p.motions == r.motions)
        {
            let p = self.files.remove(i).unwrap();
            if p.stamp == stamp {
                self.files.push_back(p);
                return self.files.back_mut().unwrap().answer(r, input);
            }
        }
        if self.files.len() >= 2 {
            self.files.pop_front();
        }
        self.files
            .push_back(Project::open(path, stamp, &r.motions)?);
        self.files.back_mut().unwrap().answer(r, input)
    }
}

pub(crate) fn serve() -> Result<()> {
    run(false)
}
#[cfg(feature = "mmd-io")]
pub(crate) fn serve_mmd() -> Result<()> {
    run(true)
}
fn run(mmd: bool) -> Result<()> {
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let mut worker = Worker::default();
    let mut bytes = Vec::new();
    loop {
        bytes.clear();
        if input
            .by_ref()
            .take(MAX_REQUEST)
            .read_until(b'\n', &mut bytes)?
            == 0
        {
            return Ok(());
        }
        ensure!(bytes.last() == Some(&b'\n'), "リクエストが長すぎます");
        // Optional length-delimited binary payload, never a pathname to execute
        // or write. Keep the stream in sync even when a command is rejected.
        let mut payload = Vec::new();
        let req = serde_json::from_slice::<Request>(&bytes);
        if let Ok(r) = &req {
            ensure!(r.payload <= MAX_REPLY, "入力が大きすぎます");
            payload.resize(r.payload, 0);
            input.read_exact(&mut payload)?;
        }
        let reply = req
            .map_err(anyhow::Error::from)
            .and_then(|r| worker.answer(r, &payload, mmd))
            .unwrap_or_else(|e| Reply {
                info: Info::default(),
                kind: 255,
                data: Arc::new(format!("{e:#}").into_bytes()),
            });
        reply.write(&mut output)?;
    }
}
