//! VMD interchange for the independent After Effects helper. The helper never
//! opens a destination. Only the AE plug-in can create a user-selected file.
use super::*;
use crate::motion::{self, BoneKey, CameraKey, FaceKey, LightKey, Motion};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Pick {
    camera: bool,
    light: bool,
    bones: BTreeSet<String>,
    faces: BTreeSet<String>,
}

// Bones are local offsets and YXZ rotations, faces use AE's 0..100 scale.
// The camera is sampled after parenting and expressions, with its up vector.
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Capture {
    camera: Vec<[f32; 11]>,
    lights: Vec<[f32; 6]>,
    bones: BTreeMap<String, Vec<(u32, [f32; 3], [f32; 3])>>,
    faces: BTreeMap<String, Vec<(u32, f32)>>,
}

fn source(r: &Request) -> Result<Motion> {
    ensure!(
        r.path.is_absolute() && crate::project::extension(&r.path) == "vmd",
        "VMDファイルを指定してください"
    );
    motion::load_vmd(&crate::project::local(&r.path, false)?)
}

fn channels(m: &Motion) -> Result<Vec<u8>> {
    let bones = (&m.bones)
        .into_iter()
        .filter(|(_, v)| !v.is_empty())
        .map(|(s, _)| s)
        .collect::<Vec<_>>();
    let faces = (&m.faces)
        .into_iter()
        .filter(|(_, v)| !v.is_empty())
        .map(|(s, _)| s)
        .collect::<Vec<_>>();
    Ok(serde_json::to_vec(
        &json!({"name":m.name,"frames":m.last_frame()+1,
        "camera":!m.camera.is_empty(), "light":!m.lights.is_empty(),
        "shadow":!m.shadows.is_empty(),"switches":!m.switches.is_empty(),"bones":bones,"faces":faces}),
    )?)
}

fn unwrap_rotation(mut a: Vec3, previous: Option<Vec3>) -> Vec3 {
    if let Some(p) = previous {
        for i in 0..3 {
            a[i] = p[i] + (a[i] - p[i] + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU)
                - std::f32::consts::PI;
        }
    }
    a
}

fn read(r: &Request, mut m: Motion, pick: Pick) -> Result<Vec<u8>> {
    let mut bones = vec![];
    let mut faces = vec![];
    let mut total = 0usize;
    for name in pick.bones {
        let keys = m
            .bones
            .get(&name)
            .context("指定されたボーンがVMDにありません")?;
        total += keys.len();
        ensure!(
            total <= 300_000,
            "選択したキーが多すぎます。対象を絞ってください"
        );
        let mut prev = None;
        let values = keys
            .iter()
            .map(|k| {
                let e = unwrap_rotation(scene::angles(k.rot), prev);
                prev = Some(e);
                (
                    k.frame,
                    k.pos * Vec3::new(100., -100., 100.),
                    e * Vec3::new(-1., 1., -1.) * 1f32.to_degrees(),
                )
            })
            .collect::<Vec<_>>();
        bones.push(json!({"name":name,"keys":values}));
    }
    for name in pick.faces {
        let keys = m
            .faces
            .get(&name)
            .context("指定されたモーフがVMDにありません")?;
        total += keys.len();
        ensure!(
            total <= 300_000,
            "選択したキーが多すぎます。対象を絞ってください"
        );
        faces.push(json!({"name":name,"keys":keys.iter().map(|k|(k.frame,k.value*100.)).collect::<Vec<_>>()}));
    }
    let cam = pick.camera && !m.camera.is_empty();
    let light = pick.light && !m.lights.is_empty();
    let mut data = serde_json::Value::Null;
    if cam || light {
        let mut s = scene::blank();
        if cam {
            s.camera = std::mem::take(&mut m.camera);
        }
        if light {
            s.lights = std::mem::take(&mut m.lights);
        }
        s.end = s
            .camera
            .last()
            .map_or(0, |k| k.frame)
            .max(s.lights.last().map_or(0, |k| k.frame));
        ensure!(
            s.end < 100_000 && (1..=30000).contains(&r.w) && (1..=30000).contains(&r.h),
            "カメラ・ライトの長さまたはコンポジションサイズが無効です"
        );
        s.width = r.w;
        s.height = r.h;
        let mut job = Job {
            width: r.w,
            height: r.h,
            fps: 30,
            ae: true,
            ae_scene: true,
            end: s.end,
            ..Default::default()
        };
        job.ae_data.script_only = true;
        job.ae_data.models = false;
        job.ae_data.camera = cam;
        job.ae_data.lights = light;
        let mut bridge = media_ae::Bridge::new(&s, &job, &r.path, 1);
        for f in 0..=s.end {
            let c = scene::local_view(&s, f as f32);
            bridge.push(&s, f as f32, &c, |_, _| None)?;
        }
        data = serde_json::from_slice(&bridge.link_data(s.end + 1, &[], false)?)?;
    }
    Ok(serde_json::to_vec(
        &json!({"rig":data,"bones":bones,"faces":faces}),
    )?)
}

fn camera_key(frame: u32, v: [f32; 11], prior: Option<Vec3>) -> Result<CameraKey> {
    let [x, y, z, fx, fy, fz, ux, uy, uz, angle, radius] = v;
    let eye = Vec3::new(x, y, z);
    let forward = Vec3::new(fx, fy, fz)
        .try_normalize()
        .context("カメラの向きが無効です")?;
    let right = Vec3::new(ux, uy, uz)
        .cross(forward)
        .try_normalize()
        .context("カメラの上方向が無効です")?;
    let basis = Quat::from_mat3(&Mat3::from_cols(right, forward.cross(right), forward));
    let rotation = unwrap_rotation(-scene::angles(basis), prior);
    ensure!(
        eye.is_finite() && angle > 0. && angle < 180. && radius.is_finite(),
        "AEカメラの座標・画角が無効です"
    );
    let distance = if radius > 0.00001 { -radius } else { -10. };
    Ok(CameraKey {
        frame,
        rotation,
        target: eye - forward * distance,
        distance,
        fov: angle.round().clamp(1., 179.),
        perspective: true,
        curves: [scene::LINE; 6],
        ..Default::default()
    })
}

fn bake(c: Capture) -> Result<Motion> {
    ensure!(
        !c.camera.is_empty() || !c.lights.is_empty(),
        "有効なカメラまたは平行ライトがありません"
    );
    let mut m = Motion::default();
    for (i, v) in c.camera.into_iter().enumerate() {
        let k = camera_key(i as u32, v, m.camera.last().map(|k| k.rotation))?;
        m.camera.push(k);
    }
    for (i, [x, y, z, r, g, b]) in c.lights.into_iter().enumerate() {
        let color = Vec3::new(r, g, b);
        let direction = Vec3::new(x, y, z)
            .try_normalize()
            .context("ライトの方向が無効です")?;
        ensure!(
            color.is_finite() && color.min_element() >= 0.,
            "ライトの色が無効です"
        );
        m.lights.push(LightKey {
            frame: i as u32,
            color,
            direction,
        });
    }
    Ok(m)
}

fn update(mut m: Motion, c: Capture) -> Result<Motion> {
    ensure!(
        !c.bones.is_empty() || !c.faces.is_empty(),
        "書き出すボーンまたはモーフを選択してください"
    );
    // Only the chosen channels are replaced. Reuse untouched interpolation
    // bytes and physics flags. New keys use the standard linear handles.
    for (name, values) in c.bones {
        let track = m
            .bones
            .get_mut(&name)
            .context("元のボーンが見つかりません")?;
        let mut keys = Vec::<BoneKey>::with_capacity(values.len());
        for (frame, position, angles) in values {
            ensure!(
                frame <= 1_000_000 && keys.last().is_none_or(|k| k.frame < frame),
                "同じフレームに複数のボーンキーがあります"
            );
            let mut k = track
                .binary_search_by_key(&frame, |k| k.frame)
                .ok()
                .map(|i| track[i].clone())
                .unwrap_or(BoneKey {
                    frame,
                    curves: [scene::LINE; 4],
                    ..Default::default()
                });
            let pos = Vec3::from_array(position) * Vec3::new(0.01, -0.01, 0.01);
            let rot = scene::rotate(
                Vec3::from_array(angles) * Vec3::new(-1., 1., -1.) * 1f32.to_radians(),
            );
            ensure!(pos.is_finite() && rot.is_finite(), "ボーンの値が無効です");
            if !k.pos.abs_diff_eq(pos, 0.000001) {
                k.pos = pos
            }
            if !k.rot.abs_diff_eq(rot, 0.000001) && !k.rot.abs_diff_eq(-rot, 0.000001) {
                k.rot = rot
            }
            keys.push(k);
        }
        ensure!(!keys.is_empty(), "ボーンにキーがありません");
        *track = keys;
    }
    for (name, values) in c.faces {
        let track = m
            .faces
            .get_mut(&name)
            .context("元のモーフが見つかりません")?;
        let mut keys = Vec::<FaceKey>::with_capacity(values.len());
        for (frame, value) in values {
            ensure!(
                frame <= 1_000_000
                    && value.is_finite()
                    && keys.last().is_none_or(|k| k.frame < frame),
                "モーフのフレームまたは値が無効です"
            );
            let mut v = value * 0.01;
            if let Ok(i) = track.binary_search_by_key(&frame, |k| k.frame)
                && (track[i].value - v).abs() < 0.000001
            {
                v = track[i].value
            }
            keys.push(FaceKey { frame, value: v });
        }
        ensure!(!keys.is_empty(), "モーフにキーがありません");
        *track = keys;
    }
    Ok(m)
}

pub(super) fn command(r: &Request, input: &[u8]) -> Result<Reply> {
    let data = match r.op {
        7 => channels(&source(r)?)?,
        8 => read(r, source(r)?, serde_json::from_slice(input)?)?,
        9 => {
            let capture = serde_json::from_slice(input)?;
            let m = if r.extract == 1 {
                bake(capture)?
            } else {
                update(source(r)?, capture)?
            };
            motion::encode_vmd(&m)?
        }
        _ => bail!("不明なモーション操作です"),
    };
    ensure!(
        data.len() <= MAX_REPLY,
        "データが大きすぎます。対象範囲を絞ってください"
    );
    Ok(Reply {
        info: Info {
            w: 1,
            h: 1,
            fps: 30,
            frames: 1,
            audio: false,
        },
        kind: r.op as u32 + 1,
        data: Arc::new(data),
    })
}
