//! Camera, lighting and dynamics for the active scene. The public IDs are
//! one-based, whereas the editor and its undo snapshots use zero-based slots.
use super::*;
use crate::{
    camera_rig::{self, CameraRig},
    desktop::{bakes::Task, forces},
    focus::Focus,
    physics,
    rig::{Action as RigAction, Kind},
    target_camera::{self, TargetCamera},
    ui::dynamics_panel as bodies,
};
use mcp::{number, text_field};

pub(super) struct BakeInfo {
    id: String,
    state: &'static str,
    error: Option<&'static str>,
}
impl Access {
    pub(in crate::desktop) fn finish_bake(
        &mut self,
        owner: u64,
        id: u64,
        state: &'static str,
        error: Option<&'static str>,
    ) {
        if let Some(task) = self.rig_bakes.get_mut(&owner)
            && task.id == id.to_string()
            && task.state == "running"
        {
            task.state = state;
            task.error = error;
        }
    }
}

pub(super) fn register(add: &mut mcp::Register<'_>) {
    let flag = json!({"type":"boolean"});
    let frame = int(0, 1_000_000);
    let camera = int(1, i32::MAX as i64);
    let limit = int(1, 200);
    let offset = int(0, i32::MAX as i64);
    let xyz = |max: f64| json!({"type":"array","minItems":3,"maxItems":3,"items":num(-max,max)});
    add(
        "get_rig",
        "カメラ・ライトの番号（1始まり）、選択、出力、追従、注視、切り替えを確認します。続きは nextCameraOffset と nextCutOffset で取得します。",
        true,
        json!({"cameraOffset":offset,"cutOffset":offset,"limit":limit}),
        &[],
    );
    add(
        "edit_camera",
        "add で追加、addTarget で注視カメラを追加します。select・view は camera を指定し、base・remove は選択中の番号を指定します。",
        false,
        json!({"op":choices(&["add","addTarget","select","view","base","remove"]),"camera":camera}),
        &["op"],
    );
    add(
        "edit_light",
        "add は kind を指定します。select は light 番号、enable・disable・remove は選択中の番号を指定します。",
        false,
        json!({"op":choices(&["add","select","enable","disable","remove"]),
            "light":int(1,crate::rig::LIGHTS as i64),"kind":choices(&["directional","point","ambient"])}),
        &["op"],
    );
    add(
        "edit_camera_cut",
        "frame にカメラ切り替えを挿入・変更・削除します。insert は camera が必須です。change では to に移動先、dissolve にディゾルブの長さをフレーム単位で指定できます。",
        false,
        json!({"op":choices(&["insert","change","remove"]),"frame":frame,"to":frame,"camera":camera,"dissolve":frame}),
        &["op", "frame"],
    );
    add(
        "set_camera_projection",
        "選択中のカメラの現在フレームで透視投影（true）と平行投影（false）を切り替えます。",
        false,
        json!({"camera":camera,"frame":frame,"perspective":flag}),
        &["camera", "frame", "perspective"],
    );
    add(
        "set_camera_motion",
        "選択中のカメラを設定します。motion は trackId 追従・orbit（度/秒）・揺れ、target は trackId または point を注視します。rebase は現在位置を追従と周回の基準にします。",
        false,
        json!({"op":choices(&["motion","clearMotion","target","clearTarget"]),"camera":camera,
            "enabled":flag,"trackId":string(100),"point":xyz(1_000_000.),"offset":xyz(100_000.),
            "detach":flag,"rebase":flag,"amount":int(0,100),"orbit":num(-360.,360.),
            "shake":int(0,100),"speed":num(0.1,6.),"seed":int(0,65535)}),
        &["camera", "op"],
    );
    add(
        "get_physics",
        "物理演算の設定、固定済み範囲、計算中の処理、選択モデルの物理ボーンと現在のキー状態を確認します。",
        true,
        json!({"offset":offset,"limit":limit}),
        &[],
    );
    add(
        "set_physics",
        "計算方法、重力（gravity）、風（wind）のうち1種類を設定します。hz は30・60・120のいずれかです。重力と風はキーがあれば現在フレームに登録します。",
        false,
        json!({"mode":choices(&["off","playback","always","trace"]),"solver":choices(&["mmd","xpbd"]),
            "hz":int(30,120),"seed":int(i32::MIN as i64,i32::MAX as i64),"floor":flag,"playWithPhysicsKeys":flag,
            "windVariation":num(0.,100.),"windSpread":num(0.,90.),
            "gravity":object(json!({"frame":frame,"direction":xyz(1000.),"acceleration":num(0.,1000.),
                "noise":flag,"noiseStrength":num(0.,1000.)}), &["frame"]),
            "wind":object(json!({"frame":frame,"direction":xyz(1000.),"strength":num(0.,100.)}), &["frame"])}),
        &[],
    );
    add(
        "set_physics_key",
        "指定したボーンの既存キーで物理演算を一括でオン・オフにします。frames は重複しないフレーム番号の配列です。",
        false,
        json!({"trackId":string(100),"frames":array(frame.clone(),300),"enabled":flag}),
        &["trackId", "frames", "enabled"],
    );
    add(
        "bake_physics",
        "cpu・gpu は from～to を固定します。get_physics の lastBake で結果を確認してください。cancel は canCancel が true の場合に taskId を指定します。thaw は固定済みの from・to が必要です。固定と解除は取り消せません。",
        false,
        json!({"op":choices(&["cpu","gpu","cancel","thaw"]),"from":frame,"to":frame,"taskId":string(20)}),
        &["op"],
    );
}

pub(super) fn read(e: &Editor, name: &str, args: &Value) -> Result<Value> {
    ensure!(
        !e.d().is_sequence(),
        "シーケンスを表示中です。get_sequence で sceneId を確認し、edit_scene の open で元のシーンを開いてください"
    );
    match name {
        "get_rig" => Ok(rig_report(e.d(), args)),
        "get_physics" => {
            let mut pending = e.pending_task();
            let owned = e.access.rig_bakes.get(&e.d().mcp_id);
            if !pending.is_null() {
                pending["canCancel"] = json!(can_cancel(&pending, owned.map(|job| job.id.as_str())));
            }
            let mut report = physics_report(e.d(), pending, args);
            report["lastBake"] =
                json!(owned.map(|job| json!({"taskId":job.id,"state":job.state,"error":job.error})));
            Ok(report)
        }
        _ => bail!("カメラ・ライト・物理演算の取得方法を確認してください"),
    }
}

fn focus_report(d: &Document, focus: &Focus) -> Value {
    let t = match focus {
        Focus::Point { xyz } => return json!({"point":xyz}),
        Focus::Bone { actor, bone } => Target::Bone(*actor, bone.clone()),
        Focus::Accessory { actor } => Target::Accessory(*actor),
    };
    json!({"trackId":mcp::track_id(d,&t)})
}

fn rig_report(d: &Document, args: &Value) -> Value {
    let s = &d.scene;
    let r = &s.rig;
    let start = number(args, "cameraOffset", 0) as usize;
    let cut = number(args, "cutOffset", 0) as usize;
    let limit = number(args, "limit", 50) as usize;
    let cameras = (start..r.cameras.len()).take(limit).map(|i| {
        let keys = s.camera_track(i);
        let perspective = crate::scene::between(keys, d.frame as f32, |k| k.frame)
            .is_none_or(|(k,_,_)| k.perspective);
        let motion = r.motion.get(&i).map(|m| json!({
            "enabled":m.enabled,"follow":m.follow.as_ref().map(|f|focus_report(d,f)),
            "amount":m.amount,"orbit":m.orbit,"shake":m.shake,"speed":m.speed,"seed":m.seed,"origin":m.origin
        }));
        let target = r.targets.get(&i).map(|t| json!({
            "enabled":t.enabled,"focus":focus_report(d,&t.focus),"offset":t.offset
        }));
        json!({"camera":i+1,"trackId":format!("camera:{}",i+1),"keyCount":keys.len(),"perspective":perspective,"motion":motion,"target":target})
    }).collect::<Vec<_>>();
    let lights = r.lights.iter().enumerate().map(|(i,lamp)| {
        let k = s.light_at(i, d.frame as f32);
        let keys = if i==r.light { &s.lights } else { &lamp.keys };
        let mut data = json!({"light":i+1,"trackId":format!("light:{}",i+1),"keyCount":keys.len(),"enabled":!lamp.off,"color":k.color.to_array()});
        let kind = match lamp.kind {
            Kind::Directional => { data["direction"] = json!(k.direction.to_array()); "directional" }
            Kind::Point => { data["position"] = json!(k.direction.to_array()); "point" }
            Kind::Ambient => "ambient",
        };
        data["kind"] = json!(kind);
        data
    }).collect::<Vec<_>>();
    let cuts = r
        .cuts
        .iter()
        .skip(cut)
        .take(limit)
        .map(|(&f, &i)| {
            json!({
                "frame":f,"camera":i+1,"dissolve":r.dissolves.get(&f).copied().unwrap_or(0),
                "effectiveDissolve":r.dissolve_span(f,s.end)
            })
        })
        .collect::<Vec<_>>();
    json!({"frame":d.frame,"camera":r.camera+1,"light":r.light+1,"baseCamera":r.output+1,
        "outputCamera":r.output_at(d.frame)+1,"finderCamera":d.finder_camera().map(|i|i+1),
        "cameraCount":r.cameras.len(),"cameras":cameras,"lights":lights,"cutCount":r.cuts.len(),"cuts":cuts,
        "nextCameraOffset":(start+limit<r.cameras.len()).then_some(start+limit),
        "nextCutOffset":(cut+limit<r.cuts.len()).then_some(cut+limit)})
}

fn physics_report(d: &Document, pending: Value, args: &Value) -> Value {
    let p = &d.physics;
    let g = d.panel_gravity();
    let w = d.wind_at(d.frame);
    let mode = match p.mode {
        physics::Mode::Off => "off",
        physics::Mode::Playback => "playback",
        physics::Mode::Always => "always",
        physics::Mode::Trace => "trace",
    };
    let start = number(args, "offset", 0) as usize;
    let limit = number(args, "limit", 50) as usize;
    let tracks = bodies::simulated(d);
    let rows = tracks
        .iter()
        .skip(start)
        .take(limit)
        .map(|(_, t)| {
            let (here, off) = bodies::state_at(d, t);
            json!({"trackId":mcp::track_id(d,t),"name":d.display_target(t),"hasKey":here,
            "enabled":!off,"disabledKeyCount":d.bone_flags(t).len()})
        })
        .collect::<Vec<_>>();
    json!({"frame":d.frame,"mode":mode,"solver":if p.modern{"xpbd"}else{"mmd"},
        "hz":p.hz,"seed":p.seed,"floor":p.floor,"playWithPhysicsKeys":p.play_with_physics_keys,
        "windVariation":p.forces.variation,"windSpread":p.forces.spread,
        "gravity":{"frame":d.frame,"direction":g.direction.to_array(),"acceleration":g.acceleration,
            "noise":g.noise,"noiseStrength":g.noise_strength,"keyCount":p.gravity.len()},
        "wind":{"frame":d.frame,"direction":w.direction.to_array(),"strength":w.strength,"keyCount":d.scene.wind.len()},
        "range":d.bake_interval(),"pendingTask":pending,"frozen":d.cache.frozen(),"gpuFrozen":d.cache.gpu_frozen(),
        "actorId":d.scene.actors.get(d.actor).map(|_|mcp::actor_id(d,d.actor)),
        "bones":rows,"boneCount":tracks.len(),"nextOffset":(start+limit<tracks.len()).then_some(start+limit)})
}

// The tool schema checks types and bounds. Reject misplaced optional fields
// as well, so that a partial interpretation never performs a different edit.
fn only(args: &Value, fields: &[&str]) -> Result<()> {
    for key in args.as_object().context("引数を確認してください")?.keys() {
        ensure!(
            matches!(key.as_str(), "projectId" | "revision" | "op") || fields.contains(&key.as_str()),
            "この操作では {key} を指定できません"
        );
    }
    Ok(())
}

fn index(args: &Value, key: &str, count: usize) -> Result<usize> {
    let n = number(args, key, 0) as usize;
    ensure!((1..=count).contains(&n), "get_rig で {key} の番号を確認してください");
    Ok(n - 1)
}

fn camera(d: &Document, args: &Value) -> Result<usize> {
    let n = index(args, "camera", d.scene.rig.cameras.len())?;
    ensure!(n == d.scene.rig.camera, "edit_camera で対象のカメラを選択してください");
    Ok(n)
}

fn edit_camera(d: &mut Document, args: &Value) -> Result<()> {
    let op = text_field(args, "op")?;
    let action = match op {
        "add" | "addTarget" => {
            only(args, &[])?;
            if op == "add" { RigAction::AddCamera } else { RigAction::AddTargetCamera }
        }
        "select" | "view" => {
            let n = index(args, "camera", d.scene.rig.cameras.len())?;
            if op == "select" { RigAction::Camera(n) } else { RigAction::Look(n) }
        }
        "remove" => {
            let n = camera(d, args)?;
            let r = &d.scene.rig;
            ensure!(
                n != 0 && r.output != n && !r.cuts.values().any(|&i| i == n),
                "最初のカメラと出力に使うカメラは削除できません"
            );
            RigAction::RemoveCamera
        }
        "base" => {
            camera(d, args)?;
            d.rig_action(RigAction::Base)?;
            d.follow.finder = None;
            return Ok(());
        }
        _ => bail!("カメラの操作を確認してください"),
    };
    d.rig_action(action)
}

fn edit_light(d: &mut Document, args: &Value) -> Result<()> {
    let op = text_field(args, "op")?;
    let r = &d.scene.rig;
    if op == "add" {
        only(args, &["kind"])?;
        ensure!(r.lights.len() < crate::rig::LIGHTS, "ライトは合計8個までです");
        let kind = match text_field(args, "kind")? {
            "directional" => Kind::Directional,
            "point" => Kind::Point,
            "ambient" => Kind::Ambient,
            _ => bail!("ライトの種類を確認してください"),
        };
        return d.rig_action(RigAction::AddLight(kind));
    }
    only(args, &["light"])?;
    let n = index(args, "light", r.lights.len())?;
    if op == "select" {
        return d.rig_action(RigAction::Light(n));
    }
    ensure!(r.light == n, "edit_light で対象のライトを選択してください");
    match op {
        "enable" | "disable" if r.lights[n].off == (op == "disable") => Ok(()),
        "enable" | "disable" => d.rig_action(RigAction::ToggleLight),
        "remove" => {
            ensure!(n != 0, "メインライトはオフにできます");
            d.rig_action(RigAction::RemoveLight)
        }
        _ => bail!("ライトの操作を確認してください"),
    }
}

fn edit_cut(d: &mut Document, args: &Value) -> Result<()> {
    let r = &d.scene.rig;
    let at = number(args, "frame", 0);
    let old = r.cuts.get(&at).copied();
    let dissolve = args["dissolve"].as_u64().map(|v| v as u32);
    match text_field(args, "op")? {
        "insert" => {
            only(args, &["camera", "frame", "dissolve"])?;
            let n = index(args, "camera", r.cameras.len())?;
            ensure!(at <= d.scene.end && old.is_none(), "シーン内で切り替えのない位置を指定してください");
            d.edit_shot(None, Some((at, n)), Some(dissolve.unwrap_or(0)));
            d.select_output_camera();
        }
        "change" => {
            let prev = old.context("変更するカメラの切り替えがありません")?;
            let to = number(args, "to", at);
            ensure!(
                to <= d.scene.end && (to == at || !r.cuts.contains_key(&to)),
                "シーン内で他の切り替えと重ならない位置を指定してください"
            );
            let n = if args.get("camera").is_some() { index(args, "camera", r.cameras.len())? } else { prev };
            ensure!(
                args.get("to").is_some() || args.get("camera").is_some() || dissolve.is_some(),
                "to、camera、dissolve のいずれかを指定してください"
            );
            d.edit_shot(Some((at, prev)), Some((to, n)), dissolve);
        }
        "remove" => {
            only(args, &["frame"])?;
            let prev = old.context("削除するカメラの切り替えがありません")?;
            d.edit_shot(Some((at, prev)), None, None);
        }
        _ => bail!("カメラの切り替え方法を確認してください"),
    }
    Ok(())
}

fn track_focus(d: &Document, args: &Value) -> Result<Focus> {
    match mcp::resolve(d, args)? {
        Target::Bone(actor, bone) => Ok(Focus::Bone { actor, bone }),
        Target::Accessory(actor) => Ok(Focus::Accessory { actor }),
        _ => bail!("ボーンまたはアクセサリの trackId を指定してください"),
    }
}

fn camera_motion(d: &mut Document, args: &Value) -> Result<()> {
    let i = camera(d, args)?;
    let revision = d.changed.to_string();
    match text_field(args, "op")? {
        "clearMotion" => {
            only(args, &["camera"])?;
            camera_rig::set(d, i, revision, None, false)
        }
        "clearTarget" => {
            only(args, &["camera"])?;
            target_camera::set(d, i, revision, None)
        }
        "target" => {
            only(args, &["camera", "enabled", "trackId", "point", "offset"])?;
            let prev = d.scene.rig.targets.get(&i);
            let focus = match (args.get("point"), args.get("trackId")) {
                (Some(_), Some(_)) => bail!("point と trackId はどちらか一方を指定してください"),
                (Some(p), _) => Focus::Point { xyz: serde_json::from_value(p.clone())? },
                (_, Some(_)) => track_focus(d, args)?,
                _ => prev.context("注視する point または trackId が必要です")?.focus.clone(),
            };
            let offset = match args.get("offset") {
                Some(v) => serde_json::from_value(v.clone())?,
                None => prev.map_or([0.; 3], |t| t.offset),
            };
            let enabled = args["enabled"].as_bool().unwrap_or(prev.is_none_or(|t| t.enabled));
            target_camera::set(d, i, revision, Some(TargetCamera { enabled, focus, offset }))
        }
        "motion" => {
            only(
                args,
                &[
                    "camera", "enabled", "trackId", "detach", "rebase", "amount", "orbit", "shake", "speed",
                    "seed",
                ],
            )?;
            ensure!(
                args["detach"] != true || args.get("trackId").is_none(),
                "追従先の指定と解除は同時にできません"
            );
            let mut m = d.scene.rig.motion.get(&i).cloned().unwrap_or(CameraRig {
                enabled: true,
                follow: None,
                amount: 100,
                orbit: 0.,
                shake: 0,
                speed: 1.,
                seed: 1,
                origin: d.frame,
                reference: [0.; 3],
            });
            if args.get("trackId").is_some() {
                m.follow = Some(track_focus(d, args)?);
            }
            if args["detach"] == true {
                m.follow = None;
            }
            if let Some(v) = args["enabled"].as_bool() {
                m.enabled = v;
            }
            if let Some(v) = args["orbit"].as_f64() {
                m.orbit = v as f32;
            }
            if let Some(v) = args["speed"].as_f64() {
                m.speed = v as f32;
            }
            m.amount = number(args, "amount", m.amount.into()) as u8;
            m.shake = number(args, "shake", m.shake.into()) as u8;
            m.seed = number(args, "seed", m.seed.into()) as u16;
            ensure!(
                d.scene.rig.motion.contains_key(&i) || m.follow.is_some() || m.orbit != 0. || m.shake != 0,
                "新しいカメラの動きには trackId、周回速度、揺れのいずれかを指定してください"
            );
            camera_rig::set(d, i, revision, Some(m), args["rebase"] == true)
        }
        _ => bail!("カメラの動きを確認してください"),
    }
}

fn set_physics(d: &mut Document, args: &Value) -> Result<()> {
    if let Some(kind) = ["wind", "gravity"].into_iter().find(|k| args.get(*k).is_some()) {
        only(args, &[kind])?;
        let value = &args[kind];
        ensure!(value["frame"] == d.frame, "現在のフレームが変わりました");
        ensure!(value.as_object().is_some_and(|v| v.len() > 1), "変更する値を指定してください");
        let direction = if let Some(a) = value.get("direction") {
            let xyz = glam::Vec3::from_array(serde_json::from_value(a.clone())?);
            ensure!(xyz.length_squared() >= 1e-12, "方向にはゼロ以外のベクトルを指定してください");
            Some(xyz)
        } else {
            None
        };
        if kind == "wind" {
            d.edit_wind(false, |w| {
                if let Some(v) = direction {
                    w.direction = v;
                }
                if let Some(v) = value["strength"].as_f64() {
                    w.strength = v as f32;
                }
            });
        } else {
            d.edit_panel_gravity(|g| {
                if let Some(v) = direction {
                    g.direction = v;
                }
                if let Some(v) = value["acceleration"].as_f64() {
                    g.acceleration = v as f32;
                }
                if let Some(v) = value["noise"].as_bool() {
                    g.noise = v;
                }
                if let Some(v) = value["noiseStrength"].as_f64() {
                    g.noise_strength = v as f32;
                }
            });
        }
        return Ok(());
    }
    ensure!(
        args.as_object().is_some_and(|v| v.keys().any(|k| !matches!(k.as_str(), "projectId" | "revision"))),
        "変更する計算設定を指定してください"
    );
    let mode = match args["mode"].as_str() {
        Some("off") => physics::Mode::Off,
        Some("playback") => physics::Mode::Playback,
        Some("always") => physics::Mode::Always,
        Some("trace") => physics::Mode::Trace,
        None => d.physics.mode,
        _ => bail!("物理演算のモードを確認してください"),
    };
    let hz = number(args, "hz", d.physics.hz);
    ensure!(matches!(hz, 30 | 60 | 120), "計算頻度は30・60・120のいずれかを指定してください");
    d.edit_physics(|p| {
        p.mode = mode;
        p.hz = hz;
        if let Some(v) = args["solver"].as_str() {
            p.modern = v == "xpbd";
        }
        if let Some(v) = args["seed"].as_i64() {
            p.seed = v as i32;
        }
        if let Some(v) = args["floor"].as_bool() {
            p.floor = v;
        }
        if let Some(v) = args["playWithPhysicsKeys"].as_bool() {
            p.play_with_physics_keys = v;
        }
        if let Some(v) = args["windVariation"].as_f64() {
            p.forces.variation = v as f32;
        }
        if let Some(v) = args["windSpread"].as_f64() {
            p.forces.spread = v as f32;
        }
    });
    Ok(())
}

fn physics_key(d: &mut Document, args: &Value) -> Result<Value> {
    let target = mcp::resolve(d, args)?;
    ensure!(matches!(target, Target::Bone(..)), "ボーンの trackId を指定してください");
    let enabled = args["enabled"].as_bool().context("enabled を指定してください")?;
    let frames: Vec<u32> = serde_json::from_value(args["frames"].clone())?;
    let mut seen = BTreeSet::new();
    let mut next: BTreeSet<u32> = d.bone_flags(&target).iter().copied().collect();
    let mut changes = 0;
    for &f in &frames {
        ensure!(seen.insert(f), "同じフレームを複数回指定できません");
        ensure!(f <= d.scene.end && target.has_key(&d.scene, f), "{f} F にボーンキーがありません");
        let changed = if enabled { next.remove(&f) } else { next.insert(f) };
        if changed {
            changes += 1;
        }
    }
    if changes != 0 {
        // Use the same history and flag bookkeeping as the key editor.
        d.commit(d.snapshot());
        d.record_flags(&target, next.into_iter().collect());
    }
    Ok(json!({"trackId":args["trackId"],"frames":frames,"enabled":enabled,"changed":changes}))
}

fn can_cancel(pending: &Value, owned: Option<&str>) -> bool {
    pending["camera"] == false && owned.is_some_and(|id| pending["id"] == id)
}

fn bake(e: &mut Editor, args: &Value) -> Result<()> {
    let op = text_field(args, "op")?;
    let pending = e.pending_task();
    let owner = e.d().mcp_id;
    // A UI task can replace an earlier MCP task on the same tab. Only the
    // running task started during this edit grant can be cancelled remotely.
    e.access.rig_bakes.retain(|tab, _| e.tabs.iter().any(|doc| doc.mcp_id == *tab));
    if op == "cancel" {
        only(args, &["taskId"])?;
        let id = text_field(args, "taskId")?;
        ensure!(
            pending["id"] == id
                && can_cancel(&pending, e.access.rig_bakes.get(&owner).map(|job| job.id.as_str())),
            "この編集許可で開始した物理演算の taskId を確認してください"
        );
        e.calculate(Task::Cancel, true)?;
        return Ok(());
    }
    only(args, &["from", "to"])?;
    ensure!(pending.is_null(), "処理中の計算があります");
    let start = number(args, "from", u32::MAX);
    let end = number(args, "to", u32::MAX);
    ensure!(start <= end && end <= 1_000_000, "固定範囲の from と to を指定してください");
    let task = match op {
        "thaw" => {
            return e.dynamics(forces::Command::Thaw { range: (start, end) }, e.d().version.to_string());
        }
        "cpu" => Task::Physics,
        "gpu" => Task::GpuPhysics,
        _ => bail!("物理演算の操作を確認してください"),
    };
    ensure!(e.d().cache.frozen().is_none(), "先に固定済み範囲を解除してください");
    ensure!(end <= e.d().scene.end, "シーンの範囲内で指定してください");
    ensure!(
        e.d().scene.actors.iter().any(|a| a
            .model
            .bodies
            .iter()
            .any(|b| matches!(b.mode, 1 | 2) && b.mass > 0. && b.bone.is_some())),
        "物理演算で動くボーンがありません"
    );
    let previous = e.dm().freeze_range.replace((start, end));
    if let Err(err) = e.calculate(task, true) {
        e.dm().freeze_range = previous;
        return Err(err);
    }
    let id = text_field(&e.pending_task(), "id")?.to_owned();
    e.access.rig_bakes.insert(owner, BakeInfo { id, state: "running", error: None });
    Ok(())
}

pub(super) fn edit(e: &mut Editor, name: &str, args: &Value) -> Result<Value> {
    match name {
        "edit_camera" => edit_camera(e.dm(), args)?,
        "edit_light" => edit_light(e.dm(), args)?,
        "edit_camera_cut" => edit_cut(e.dm(), args)?,
        "set_camera_motion" => camera_motion(e.dm(), args)?,
        "set_camera_projection" => {
            let d = e.dm();
            camera(d, args)?;
            ensure!(args["frame"] == d.frame, "現在のフレームが変わりました");
            d.apply_camera_fields([None; 8], args["perspective"].as_bool())?;
        }
        "set_physics_key" => return physics_key(e.dm(), args),
        "set_physics" => {
            set_physics(e.dm(), args)?;
            return read(e, "get_physics", args);
        }
        "bake_physics" => {
            bake(e, args)?;
            return read(e, "get_physics", args);
        }
        _ => bail!("カメラ・ライト・物理演算の操作を確認してください"),
    }
    read(e, "get_rig", args)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_bake_only_reports_the_result_of_the_matching_task() {
        let mut access = Access::default();
        access.rig_bakes.insert(2, BakeInfo { id: "7".into(), state: "running", error: None });
        access.finish_bake(2, 6, "failed", Some("stale"));
        access.finish_bake(1, 7, "complete", None);
        assert_eq!(access.rig_bakes[&2].state, "running");
        access.finish_bake(2, 7, "cancelled", None);
        access.finish_bake(2, 7, "complete", None);
        assert_eq!(access.rig_bakes[&2].state, "cancelled");
    }

    #[test]
    fn cancellation_is_limited_to_the_owned_physics_task() {
        let pending = json!({"camera":false,"id":"3"});
        assert!(can_cancel(&pending, Some("3")));
        assert!(!can_cancel(&pending, None));
        assert!(!can_cancel(&pending, Some("2")));
        assert!(!can_cancel(&json!({"camera":true,"id":"3"}), Some("3")));
        assert!(!can_cancel(&Value::Null, Some("3")));
    }

    #[test]
    fn independent_cameras_cuts_and_point_lights() -> Result<()> {
        let mut d = Document::new(crate::scene::blank(), None);
        d.scene.end = 60;
        edit_camera(&mut d, &json!({"op":"add"}))?;
        camera_motion(&mut d, &json!({"op":"motion","camera":2,"orbit":30}))?;
        camera_motion(&mut d, &json!({"op":"target","camera":2,"point":[1,2,3]}))?;
        let cut = json!({"op":"insert","frame":20,"camera":2,"dissolve":8});
        edit_cut(&mut d, &cut)?;
        let before = d.changed;
        assert!(edit_cut(&mut d, &cut).is_err());
        assert!(camera_motion(&mut d, &json!({"op":"clearMotion","camera":2})).is_err());
        assert_eq!(d.changed, before);
        d.frame = 20;
        let result = rig_report(&d, &json!({}));
        assert_eq!(result["outputCamera"], 2);
        assert_eq!(result["cameras"][1]["motion"]["orbit"], 30.);
        assert_eq!(result["cuts"][0]["effectiveDissolve"], 8);
        edit_cut(&mut d, &json!({"op":"change","frame":20,"to":45}))?;
        assert_eq!(d.scene.rig.dissolve_span(45, 60), 8);
        d.history(false);
        assert_eq!(d.scene.rig.dissolve_span(20, 60), 8);
        edit_light(&mut d, &json!({"op":"add","kind":"point"}))?;
        let result = rig_report(&d, &json!({}));
        assert!(result["lights"][1]["position"].is_array());
        assert!(result["lights"][1].get("direction").is_none());
        let tracks = mcp::list_tracks(&d, &json!({}))?;
        let point = tracks["tracks"].as_array().unwrap().iter().find(|t| t["trackId"] == "light:2").unwrap();
        assert_eq!(point["labels"][0], "位置 X");
        let sample = mcp::read_keys(&d, &json!({"trackId":"light:2","frames":[0]}), true)?;
        assert_eq!(sample["samples"][0]["values"][0], 4.);
        assert!(mcp::resolve(&d, &json!({"trackId":"light:1"})).is_err());
        let _ = mcp::read_keys(&d, &json!({"trackId":"light:1"}), false)?;
        assert_eq!(d.scene.rig.light, 1);
        assert!(edit_light(&mut d, &json!({"op":"disable","light":1})).is_err());
        edit_light(&mut d, &json!({"op":"disable","light":2}))?;
        d.history(false);
        assert!(!d.scene.rig.lights[1].off);
        Ok(())
    }

    #[test]
    fn physics_changes_validate_before_committing() -> Result<()> {
        use crate::{
            model::{Body, Bone, Model},
            motion::{Actor, BoneKey, Motion},
        };
        let mut scene = crate::scene::blank();
        let mut model = Model::default();
        model.bones.push(Bone { name: "髪".into(), ..Default::default() });
        model.bodies.push(Body { bone: Some(0), mode: 1, mass: 1., ..Default::default() });
        let mut motion = Motion::default();
        motion.bones.insert("髪".into(), [0, 8].map(|frame| BoneKey { frame, ..Default::default() }).into());
        scene.actors.push(Actor { model, motion, accessory: vec![] });
        scene.end = 60;
        let mut d = Document::new(scene, None);
        let before = d.physics.clone();
        assert!(set_physics(&mut d, &json!({"mode":"off","hz":61})).is_err());
        assert!(set_physics(&mut d, &json!({"hz":30,"wind":{"frame":0,"strength":25}})).is_err());
        assert_eq!(d.physics, before);
        set_physics(&mut d, &json!({"hz":120,"seed":-1,"solver":"xpbd"}))?;
        assert!(d.physics.modern);
        d.history(false);
        assert_eq!(d.physics, before);
        let t = Target::Bone(0, "髪".into());
        let id = mcp::track_id(&d, &t).unwrap();
        assert!(physics_key(&mut d, &json!({"trackId":id,"frames":[0,7],"enabled":false})).is_err());
        assert!(d.bone_flags(&t).is_empty());
        physics_key(&mut d, &json!({"trackId":id,"frames":[8,0],"enabled":false}))?;
        assert_eq!(d.bone_flags(&t), &[0, 8]);
        d.history(false);
        assert!(d.bone_flags(&t).is_empty());
        Ok(())
    }
}
