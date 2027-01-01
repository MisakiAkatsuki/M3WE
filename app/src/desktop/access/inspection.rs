//! Read-only checks on a private copy of the active scene. The editor's playhead,
//! selection, simulation, output folder and undo history are never touched.
use super::*;
use crate::{motion::Scene, project::thumbnail, scene::Pose};
use base64::{Engine, engine::general_purpose::STANDARD};
use glam::{Mat4, Vec3};
use image::{ExtendedColorType, ImageEncoder, RgbaImage, codecs::png::PngEncoder};
use std::{collections::BTreeMap, sync::Mutex};

const MAX_FRAMES: usize = 4;
const MAX_BONES: usize = 32;
const MAX_ROWS: usize = 128;
// Four 512² RGBA images still fit the 8 MiB transport after PNG and Base64.
const MAX_EDGE: u32 = 512;

pub(super) fn register(add: &mut mcp::Register<'_>) {
    let frames = array(int(0, 1_000_000), MAX_FRAMES);
    add(
        "inspect_project",
        "全シーンの素材の参照切れと現在の未登録キーを確認します。ファイル名やパスは返しません。",
        true,
        json!({}),
        &[],
    );
    add(
        "preview_frames",
        "出力カメラで最大4コマの縮小PNGと白飛び・黒潰れの画素数を取得します。省略時は現在のフレーム。登録済みのキーと固定した物理を使用します。remember で比較元を1組保持します。",
        true,
        json!({"frames":frames,"longEdge":int(64,MAX_EDGE as i64),"threshold":int(0,15),"remember":{"type":"boolean"}}),
        &[],
    );
    add(
        "compare_frames",
        "同じシーンの比較元と同じフレームを再描画し、現在のPNGと差のある画素数・最大差・位置を返します。",
        true,
        json!({"referenceId":string(16)}),
        &["referenceId"],
    );
    add(
        "inspect_framing",
        "出力カメラでのモデルの範囲・見切れとボーンのワールド座標・画面座標を最大4コマ調べます。trackIds は同じモデルのボーンのみ。省略時は先頭32本。",
        true,
        json!({"actorId":string(32),"frames":frames,"trackIds":array(string(100),MAX_BONES)}),
        &["actorId"],
    );
}

#[derive(Default)]
pub(super) struct State(Arc<Mutex<Option<Reference>>>);

struct Reference {
    id: String,
    owner: u64,
    scene: u32,
    revision: String,
    size: (u32, u32),
    edge: u32,
    threshold: u8,
    frames: Vec<u32>,
    images: Vec<RgbaImage>,
}

fn active(d: &Document) -> u32 {
    d.book.as_ref().map_or(1, |book| book.meta.active)
}

fn check_time(start: Instant) -> Result<()> {
    ensure!(
        start.elapsed() < Duration::from_secs(10),
        "確認に時間がかかっています。対象を減らして再試行してください"
    );
    Ok(())
}

fn frame_list(d: &Document, args: &Value) -> Result<Vec<u32>> {
    let Some(items) = args["frames"].as_array() else { return Ok(vec![d.frame]) };
    let mut frames = Vec::new();
    for row in items {
        let frame = u32::try_from(row.as_u64().context("フレーム番号を指定してください")?)?;
        ensure!(frame <= d.scene.end, "シーンの範囲外です");
        ensure!(!frames.contains(&frame), "フレーム番号が重複しています");
        frames.push(frame);
    }
    Ok(frames)
}

enum Task {
    Render { edge: u32, threshold: u8, remember: bool },
    Compare(String),
    Framing { actor: usize, id: String, bones: Vec<usize> },
}

impl Task {
    fn parse(d: &Document, name: &str, args: &Value) -> Result<Self> {
        Ok(match name {
            "preview_frames" => Self::Render {
                edge: mcp::number(args, "longEdge", 384),
                threshold: mcp::number(args, "threshold", 5) as u8,
                remember: args["remember"] == true,
            },
            "compare_frames" => Self::Compare(mcp::text_field(args, "referenceId")?.into()),
            "inspect_framing" => {
                ensure!(!d.is_sequence(), "対象のモデルがあるシーンを開いてください");
                let id = mcp::text_field(args, "actorId")?;
                let actor = mcp::resolve_actor(d, id)?;
                let a = &d.scene.actors[actor];
                let mut bones = Vec::new();
                if let Some(tracks) = args["trackIds"].as_array() {
                    for track in tracks {
                        let (owner, slot) = track
                            .as_str()
                            .and_then(|s| s.split_once('/'))
                            .context("ボーンの trackId を指定してください")?;
                        let slot = slot.parse::<usize>().context("ボーン番号を確認してください")?;
                        ensure!(
                            owner == id && a.accessory.is_empty() && slot < a.model.bones.len(),
                            "同じモデルのボーンを指定してください"
                        );
                        ensure!(!bones.contains(&slot), "ボーンが重複しています");
                        bones.push(slot);
                    }
                } else if a.accessory.is_empty() {
                    bones.extend(0..a.model.bones.len().min(MAX_BONES));
                }
                Self::Framing { actor, id: id.to_owned(), bones }
            }
            _ => bail!("未対応の確認方法です"),
        })
    }
}

type Work = Box<dyn FnOnce(&mut Option<Reference>) -> Result<Value> + Send>;

pub(super) fn prepare(
    e: &Editor,
    name: &str,
    args: &Value,
    _cancelled: &std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> Result<Box<dyn FnOnce() -> Result<Value> + Send + 'static>> {
    let start = Instant::now();
    let d = e.d();
    let shared = e.access.inspection.0.clone();
    let mut report = with_context(d, json!({"pendingCount":d.draft_count()}));
    ensure!(shared.try_lock().is_ok(), "前の確認が終わってから再試行してください");
    #[cfg(feature="mme-runtime")]
    if matches!(name,"inspect_mme"|"preview_mme"){
        use crate::export::fx_probe::{Input,Probe};
        let mut input=Input::capture(d,active(d))?;
        e.scene_effects.authorize(&mut input.job);
        input.job.fx_cancel = crate::mme_portable::Cancellation::new(_cancelled);
        let render=name=="preview_mme";
        let request=args.clone();
        let work:Work=Box::new(move |_|{
            let mut result=if render {
                crate::mme_portable::check::preview(&mut Probe::new(input),&request)
                    .map_err(|_|anyhow::anyhow!("FXの実行許可、参照素材とフレームを確認してください"))?
            } else { input.info() };
            result["revision"]=report["revision"].take();
            Ok(result)
        });
        return Ok(Box::new(move ||{
            let mut saved=shared.try_lock().map_err(|_|anyhow::anyhow!("前の確認が終わってから再試行してください"))?;
            work(&mut saved)
        }));
    }
    let work: Work = if name == "inspect_project" {
        let assets = Assets::capture(d);
        let pending: Vec<_> = d
            .pending_targets()
            .iter()
            .take(MAX_ROWS)
            .map(|t| json!({"frame":d.draft.frame,"trackId":mcp::track_id(d,t)}))
            .collect();
        report["pendingTruncated"] = json!(d.draft_count() > pending.len());
        report["pending"] = json!(pending);
        Box::new(move |_| {
            assets.inspect(start, &mut report)?;
            Ok(report)
        })
    } else {
        ensure!(
            !e.handles.is_dragging() && d.clip_state.preview.is_none(),
            "ドラッグやクリップのプレビューを終了してください"
        );
        let task = Task::parse(d, name, args)?;
        let frames = frame_list(d, args)?;
        let mut job = d.committed_output().clone();
        #[cfg(feature="mme-runtime")]
        e.scene_effects.authorize(&mut job);
        job.physics = d.physics.clone();
        job.physics.mode = crate::physics::Mode::Off;
        job.simulate_still = false;
        job.version = d.version;
        let owner = d.mcp_id;
        let slot = active(d);
        let scene = d.scene.clone();
        let size = job.size(&scene);
        let mut cache = d.cache.clone();
        report["registeredOnly"] = json!(true);
        report["outputSize"] = json!([size.0, size.1]);
        Box::new(move |reference| {
            if let Task::Framing { actor, id, bones } = task {
                let mut rows = Vec::new();
                for frame in frames {
                    check_time(start)?;
                    let poses = cache.pose(&scene, frame as f32, job.version, &job.physics, false, false);
                    rows.push(framing(&scene, &poses, frame, size, actor, &id, &bones)?);
                }
                report["frames"] = json!(rows);
                report["actorId"] = json!(id);
                report["totalBones"] = json!(scene.actors[actor].model.bones.len());
                return Ok(report);
            }
            let (frames, edge, threshold, remember, before) = match task {
                Task::Render { edge, threshold, remember } => (frames, edge, threshold, remember, None),
                Task::Compare(id) => {
                    let original = reference
                        .as_ref()
                        .filter(|r| r.owner == owner && r.scene == slot && r.id == id)
                        .context("同じシーンで preview_frames の remember を有効にして比較元を取得してください")?;
                    ensure!(
                        original.size == size && original.frames.iter().all(|f| *f <= scene.end),
                        "出力サイズまたはフレーム範囲が変わりました。比較元を取り直してください"
                    );
                    report["referenceId"] = json!(id);
                    report["referenceRevision"] = json!(original.revision);
                    (original.frames.clone(), original.edge, original.threshold, false, Some(original))
                }
                Task::Framing { .. } => unreachable!(),
            };
            (job.width, job.height) = thumbnail::fit(size, edge);
            let mut rows = Vec::new();
            let mut images = Vec::new();
            let mut samples = Vec::new();
            for (index, &frame) in frames.iter().enumerate() {
                check_time(start)?;
                let image = thumbnail::render(&scene, job.clone(), &mut cache, frame).map_err(|_| {
                    anyhow::anyhow!("{frame} F を描画できません。素材と出力設定を確認してください")
                })?;
                let (width, height) = image.dimensions();
                let mut row =
                    json!({"frame":frame,"width":width,"height":height,"levels":levels(&image,threshold)});
                if let Some(r) = before {
                    row["difference"] = difference(&r.images[index], &image)?;
                }
                let mut bytes = Vec::new();
                PngEncoder::new(&mut bytes).write_image(&image, width, height, ExtendedColorType::Rgba8)?;
                rows.push(row);
                images.push(json!({"frame":frame,"width":width,"height":height,"data":STANDARD.encode(bytes)}));
                if remember {
                    samples.push(image);
                }
            }
            check_time(start)?;
            if remember {
                let id = format!("{:016x}", mcp::new_id());
                report["referenceId"] = json!(id);
                let revision = mcp::text_field(&report, "revision")?.to_owned();
                *reference = Some(Reference {
                    id,
                    owner,
                    scene: slot,
                    revision,
                    size,
                    edge,
                    threshold,
                    frames,
                    images: samples,
                });
            }
            report["frames"] = Value::Array(rows);
            report["images"] = Value::Array(images);
            Ok(report)
        })
    };
    Ok(Box::new(move || {
        let mut slot =
            shared.try_lock().map_err(|_| anyhow::anyhow!("前の確認が終わってから再試行してください"))?;
        work(&mut slot)
    }))
}

fn levels(image: &RgbaImage, limit: u8) -> Value {
    let (mut total, mut bright, mut dark) = (0, 0, 0);
    for p in image.pixels() {
        let [r, g, b, a] = p.0;
        if a == 0 {
            continue;
        }
        total += 1;
        if r.min(g).min(b) >= 255 - limit {
            bright += 1;
        }
        if r.max(g).max(b) <= limit {
            dark += 1;
        }
    }
    json!({"total":total,"bright":bright,"dark":dark,"high":255-limit,"low":limit})
}

// Keep the pixel and channel rules in sync with frontend/colorAnalysis.ts.
fn difference(before: &RgbaImage, after: &RgbaImage) -> Result<Value> {
    ensure!(before.dimensions() == after.dimensions(), "比較する画像の寸法が異なります");
    let (mut changed, mut peak, mut at) = (0, 0, Value::Null);
    for ((x, y, p), q) in before.enumerate_pixels().zip(after.pixels()) {
        if p[3] == 0 && q[3] == 0 {
            continue;
        }
        let delta = (0..4).map(|i| p[i].abs_diff(q[i])).max().unwrap_or_default();
        if delta != 0 {
            changed += 1;
        }
        if delta > peak {
            peak = delta;
            at = json!({"x":x,"y":y,"before":p.0,"after":q.0});
        }
    }
    Ok(json!({"changed":changed,"peak":peak,"at":at}))
}

// The renderer uses a left-handed camera and [0,w] clip depth. Test the six
// clip planes before dividing by w, including for vertices behind the eye.
const PLANES: [&str; 6] = ["left", "right", "top", "bottom", "near", "far"];
struct Gate {
    matrix: Mat4,
    size: (u32, u32),
}

impl Gate {
    fn project(&self, p: Vec3) -> (u8, Option<[f32; 2]>) {
        let c = self.matrix * p.extend(1.);
        let outside = [c.x < -c.w, c.x > c.w, c.y > c.w, c.y < -c.w, c.z < 0., c.z > c.w];
        let mask = outside.iter().enumerate().fold(0u8, |n, (i, b)| n | ((*b as u8) << i));
        let pixel = (c.is_finite() && c.w > 0. && mask & 48 == 0)
            .then(|| [(1. + c.x / c.w) * self.size.0 as f32 * 0.5, (1. - c.y / c.w) * self.size.1 as f32 * 0.5]);
        (mask, pixel)
    }

    fn bounds(&self, m: &crate::model::Model, pose: &Pose) -> Result<Value> {
        if pose.opacity <= 0. {
            return Ok(json!({"status":"hidden"}));
        }
        let materials = if pose.materials.is_empty() { &m.materials } else { &pose.materials };
        let mut any = 0u8;
        let mut all = 63u8;
        let mut offset = 0usize;
        let mut points = 0;
        let mut bounds: Option<[f32; 4]> = None;
        for part in materials {
            let end = offset + part.count as usize;
            let indices = m.indices.get(offset..end).context("モデルの頂点範囲が不正です")?;
            offset = end;
            if part.diffuse.w <= 0. {
                continue;
            }
            for &i in indices {
                let p = pose.positions.get(i as usize).context("モデルの頂点番号が不正です")?;
                let (mask, pixel) = self.project(*p);
                points += 1;
                any |= mask;
                all &= mask;
                if let Some([x, y]) = pixel {
                    let [left, top, right, bottom] = bounds.get_or_insert([x, y, x, y]);
                    *left = left.min(x);
                    *right = right.max(x);
                    *top = top.min(y);
                    *bottom = bottom.max(y);
                }
            }
        }
        if points == 0 {
            return Ok(json!({"status":"empty"}));
        }
        let sides =
            PLANES.iter().enumerate().filter_map(|(i, s)| (any & (1 << i) != 0).then_some(*s)).collect::<Vec<_>>();
        let status = if all != 0 {
            "outside"
        } else if any != 0 {
            "partial"
        } else {
            "inside"
        };
        Ok(json!({"status":status,"sides":sides,"boundsPx":bounds}))
    }
}

fn framing(
    scene: &Scene,
    poses: &[Pose],
    frame: u32,
    size: (u32, u32),
    actor: usize,
    id: &str,
    bones: &[usize],
) -> Result<Value> {
    let pose = poses.get(actor).context("モデルの姿勢を取得できません")?;
    let time = frame as f32;
    let other = scene.rig.other_shot(time, scene.end);
    let primary = (scene.rig.output_at(frame), 1. - other.map_or(0., |(_, mix)| mix));
    let mut views = Vec::new();
    for (index, weight) in std::iter::once(primary).chain(other) {
        let camera = crate::scene::track_view_with_pose(scene, time, poses, index);
        let gate = Gate { matrix: crate::render::camera_matrix(&camera, size.0 as f32 / size.1 as f32), size };
        let mut joints = Vec::new();
        for &slot in bones {
            let p = pose.joints.get(slot).context("ボーンの位置を取得できません")?;
            let (mask, pixel) = gate.project(*p);
            joints.push(json!({"trackId":format!("{id}/{slot}"),"world":p.to_array(),"pixel":pixel,"inFrame":mask==0&&pixel.is_some()}));
        }
        let mesh = gate.bounds(&scene.actors[actor].model, pose)?;
        views.push(json!({"camera":index+1,"weight":weight,"mesh":mesh,"bones":joints}));
    }
    Ok(json!({"frame":frame,"views":views}))
}

// Only capture paths the editor already resolved. No search roots, user-supplied
// paths or original machine paths embedded in PMM files enter this list.
#[derive(Default)]
struct Assets {
    groups: Vec<Group>,
}
struct Group {
    scene: u32,
    actor: Option<String>,
    kind: &'static str,
    files: BTreeSet<PathBuf>,
    unresolved: usize,
}

impl Assets {
    fn capture(d: &Document) -> Self {
        let mut groups = Vec::new();
        let parked = d.book.iter().flat_map(|b| b.parked.iter().map(|(&id, doc)| (id, doc.as_ref())));
        for (scene, doc) in std::iter::once((active(d), d)).chain(parked) {
            let job = doc.committed_output();
            for (kind, path) in [
                ("audio", job.audio.as_ref()),
                ("video", job.plate.as_ref()),
                ("background", job.still_plate.as_ref().map(|l| &l.path)),
                ("workBackground", doc.committed_background().layer.as_ref().map(|l| &l.path)),
                ("sharedToon", job.toon_folder().as_ref()),
            ] {
                if let Some(path) = path {
                    groups.push(Group {
                        scene,
                        actor: None,
                        kind,
                        files: BTreeSet::from([path.clone()]),
                        unresolved: 0,
                    });
                }
            }
            for (i, a) in doc.scene.actors.iter().enumerate() {
                let actor = Some(mcp::actor_id(doc, i));
                let m = &a.model;
                if !m.path.as_os_str().is_empty() {
                    groups.push(Group {
                        scene,
                        actor: actor.clone(),
                        kind: "model",
                        files: BTreeSet::from([m.path.clone()]),
                        unresolved: 0,
                    });
                }
                let files = m
                    .materials
                    .iter()
                    .flat_map(|mat| [&mat.texture, &mat.sphere, &mat.toon].into_iter().flatten().cloned())
                    .collect();
                groups.push(Group { scene, actor, kind: "image", files, unresolved: m.missing_images().len() });
            }
        }
        Self { groups }
    }

    fn inspect(self, start: Instant, report: &mut Value) -> Result<()> {
        let mut known = BTreeMap::new();
        let mut rows = Vec::new();
        let mut total = 0usize;
        let mut count = 0usize;
        for group in self.groups {
            let mut missing = group.unresolved;
            for path in group.files {
                check_time(start)?;
                let folder = group.kind == "sharedToon";
                let ok = known.entry((path, folder)).or_insert_with_key(|(path, folder)| {
                    path.is_absolute()
                        && if *folder {
                            crate::project::toon_dir(path).is_ok()
                        } else {
                            crate::project::local(path, false).is_ok()
                        }
                });
                missing += usize::from(!*ok);
            }
            if missing > 0 {
                total += missing;
                count += 1;
                if rows.len() < MAX_ROWS {
                    rows.push(
                        json!({"sceneId":group.scene,"actorId":group.actor,"kind":group.kind,"count":missing}),
                    );
                }
            }
        }
        report["unavailableCount"] = json!(total);
        report["unavailableTruncated"] = json!(count > rows.len());
        report["unavailable"] = Value::Array(rows);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_and_changes_match_inspector_rules() -> Result<()> {
        use image::Rgba;
        let image =
            RgbaImage::from_raw(4, 1, vec![250, 250, 250, 255, 0, 0, 5, 255, 255, 249, 255, 255, 0, 0, 0, 0])
                .unwrap();
        assert_eq!(levels(&image, 5), json!({"total":3,"bright":1,"dark":1,"high":250,"low":5}));
        let mut edited = image.clone();
        edited.put_pixel(3, 0, Rgba([255, 255, 255, 0]));
        assert_eq!(difference(&image, &edited)?, json!({"changed":0,"peak":0,"at":null}));
        edited.put_pixel(1, 0, Rgba([0, 100, 5, 255]));
        let result = difference(&image, &edited)?;
        assert_eq!(result["changed"], 1);
        assert_eq!(result["peak"], 100);
        assert_eq!(result["at"]["x"], 1);
        assert!(difference(&image, &RgbaImage::new(1, 1)).is_err());
        Ok(())
    }

    #[test]
    fn gate_projects_world_points_and_identifies_crossed_edges() {
        let g = Gate { matrix: Mat4::IDENTITY, size: (640, 360) };
        assert_eq!(g.project(Vec3::new(0., 0., 0.5)), (0, Some([320., 180.])));
        assert_eq!(g.project(Vec3::new(-2., 2., 0.5)), (5, Some([-320., -180.])));
        assert_eq!(g.project(Vec3::new(0., 0., -1.)), (16, None));
        assert_eq!(g.project(Vec3::new(0., 0., 2.)), (32, None));
    }
}
