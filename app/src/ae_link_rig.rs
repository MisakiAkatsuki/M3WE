//! Camera and light conversion at the renderer boundary. Distances here are
//! in scene units. The AE adapter converts 100 comp pixels to one scene unit.
use super::*;
use crate::motion::Scene;

impl Request {
    pub(super) fn camera(&self, s: &Scene, t: f32, pose: &[scene::Pose]) -> Result<scene::Camera> {
        let mut c = if self.camera == 0 || self.view.is_some() {
            scene::view_with_pose(s, t, pose)
        } else {
            ensure!(
                self.camera <= s.rig.cameras.len(),
                "指定したカメラがありません"
            );
            scene::track_view_with_pose(s, t, pose, s.camera_track(self.camera - 1))
        };
        if let Some([ex, ey, ez, fx, fy, fz, ux, uy, uz, fov]) = self.view {
            let eye = Vec3::new(ex, ey, ez);
            ensure!(
                eye.is_finite() && (0.001..180.).contains(&fov),
                "AEカメラの位置または画角が無効です"
            );
            let forward = Vec3::new(fx, fy, fz)
                .try_normalize()
                .context("カメラの向きが不正です")?;
            let right = Vec3::new(ux, uy, uz)
                .cross(forward)
                .try_normalize()
                .context("カメラの上方向が不正です")?;
            let up = forward.cross(right);
            let (y, x, z) =
                Quat::from_mat3(&Mat3::from_cols(right, up, forward)).to_euler(EulerRot::YXZ);
            c.rotation = -Vec3::new(x, y, z);
            c.distance = -c.distance.abs().max(1.);
            c.target = eye - forward * c.distance;
            c.perspective = true;
            c.fov = fov;
            c.output_fov = fov;
        }
        self.apply_lights(&mut c);
        Ok(c)
    }
    pub(super) fn apply_lights(&self, c: &mut scene::Camera) {
        if self.lighting == 0 {
            return;
        }
        let mut need_key = self.lighting == 1;
        if need_key {
            c.color = Vec3::ZERO;
            c.extra = Default::default();
        }
        for &[kind, x, y, z, r, g, b] in &self.lights {
            let color = Vec3::new(r, g, b).max(Vec3::ZERO);
            let p = Vec3::new(x, y, z);
            if need_key && kind == 1. {
                c.color = color;
                c.light = p.normalize_or(Vec3::NEG_Y);
                need_key = false;
                continue;
            }
            let n = c.extra.count as usize;
            if n < c.extra.source.len() && matches!(kind, 1. | 2. | 3.) {
                c.extra.source[n] = [x, y, z, kind];
                c.extra.color[n] = color.extend(0.).to_array();
                c.extra.count += 1;
            }
        }
    }
}

impl Project {
    // Two cuts can use the very same scene with different source trims.
    // Include the cut index so AE does not interpolate across that edit.
    fn at(&self, scene: u32, seconds: f64) -> Result<(u32, usize, &Document, f32)> {
        let d = self.resolve(scene)?;
        let t = (seconds * 30.).clamp(0., d.scene.end as f64) as f32;
        if let Some(reel) = &d.output.reel {
            let (i, _) =
                assembly::locate(&reel.spans, t).context("指定時刻にカットがありません")?;
            let span = &reel.spans[i];
            return Ok((
                span.cut.scene,
                i,
                self.resolve(span.cut.scene)?,
                span.source_time(t),
            ));
        }
        Ok((if scene == 0 { self.default_id } else { scene }, 0, d, t))
    }
    pub(super) fn catalogue(&self, r: &Request) -> Result<String> {
        let (_, _, d, _) = self.at(r.scene, r.time)?;
        let scenes = if let Some(b) = &self.doc.book {
            b.meta
                .names
                .iter()
                .map(|(id, name)| (*id, name.as_str()))
                .collect::<Vec<_>>()
        } else {
            vec![(1, "シーン 1")]
        };
        let actors = d
            .scene
            .actors
            .iter()
            .map(|a| a.model.name.as_str())
            .collect::<Vec<_>>();
        let bones = d
            .scene
            .actors
            .get(r.actor.saturating_sub(1))
            .map(|a| {
                a.model
                    .bones
                    .iter()
                    .map(|b| b.name.as_str())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        // Native menus use numeric IDs. A name may contain arbitrary Unicode
        // but must not insert an extra menu entry or keyboard accelerator.
        if r.extract > 0 {
            let mut items = String::new();
            let mut add = |id: usize, name: &str| {
                items.push_str(&format!(
                    "{}\t{}\n",
                    id,
                    name.replace(['\n', '\r', '\t', '\0'], " ")
                        .replace('&', "&&")
                ))
            };
            match r.extract {
                1 => {
                    if let Some(b) = &self.doc.book
                        && self.default_id == 0
                    {
                        add(0, &b.meta.sequence)
                    } else {
                        add(0, "プロジェクトの設定")
                    }
                    for &(id, name) in &scenes {
                        add(id as usize, name)
                    }
                }
                2 => {
                    add(0, "出力カメラ");
                    for i in 0..d.scene.rig.cameras.len() {
                        add(i + 1, &format!("カメラ {}", i + 1))
                    }
                }
                3 => {
                    for (i, a) in actors.iter().enumerate() {
                        add(i + 1, a)
                    }
                }
                4 => {
                    for (i, b) in bones.iter().enumerate() {
                        add(i + 1, b)
                    }
                }
                _ => bail!("対象の種類が不正です"),
            }
            return Ok(items);
        }
        let data = serde_json::json!({"scenes":scenes,"actors":actors,"bones":bones,"cameras":d.scene.rig.cameras.len(),
            "sequence":self.doc.book.as_ref().map(|b|&b.meta.sequence)});
        Ok(serde_json::to_string(&data)?)
    }
    pub(super) fn extract(&self, r: &Request) -> Result<Vec<u8>> {
        ensure!(
            r.extract <= 4 && r.count <= 100_000 && r.step.abs() <= 3600.,
            "取り出す範囲が無効です"
        );
        let count = if r.extract == 0 { 1 } else { r.count.max(1) };
        let (base, first_cut, first, _) = self.at(r.scene, r.time)?;
        let streams = match r.extract {
            2 => first.scene.rig.lights.len() * 4,
            3 => first
                .scene
                .actors
                .iter()
                .filter(|a| a.accessory.is_empty() && !a.model.bones.is_empty())
                .count(),
            4 => 1,
            _ => 4,
        };
        ensure!(streams > 0, "選択中のシーンに対象のレイヤーがありません");
        ensure!(
            streams.saturating_mul(count as usize) <= 1_500_000,
            "対象が多すぎます。レイヤーの範囲を短くしてください"
        );
        let mut j = first.job(&Cmd::Png);
        j.ae = true;
        j.ae_scene = true;
        j.ae_data.script_only = true;
        j.ae_data.camera = r.extract <= 1;
        j.ae_data.lights = r.extract == 2;
        j.ae_data.models = r.extract == 3;
        j.ae_data.selected = None;
        j.mattes.clear();
        j.shadow_mattes = Default::default();
        j.maps.passes.clear();
        j.width = r.w;
        j.height = r.h;
        ensure!(
            j.width > 0 && j.height > 0 && j.width.max(j.height) <= 30000,
            "コンポジションのサイズが無効です"
        );
        j.audio = None;
        j.ae_ranges.clear();
        j.start = 0;
        j.end = 0;
        let mut data = media_ae::Bridge::new(&first.scene, &j, &self.path, 1);
        if r.extract == 4 {
            data.select_link_bone(
                &first.scene,
                r.actor.saturating_sub(1),
                r.bone.saturating_sub(1),
            )?;
        }
        let mut cache = first.cache.clone();
        let mut previous = (base, first_cut);
        let mut cuts = Vec::new();
        for i in 0..count {
            let (slot, cut, d, t) = self.at(r.scene, r.time + f64::from(i) * r.step)?;
            if (slot, cut) != previous {
                ensure!(
                    r.extract <= 1 || slot == base,
                    "複数のシーンにまたがる場合は、ライトやヌルを取り出すシーンを選択してください"
                );
                cuts.push(i);
                cache = d.cache.clone();
                previous = (slot, cut);
            }
            let pose = cache.pose(&d.scene, t, d.version, &d.physics, false, true);
            let camera = if r.extract <= 1 {
                r.camera(&d.scene, t, &pose)?
            } else {
                scene::Camera::default()
            };
            data.push(&d.scene, t, &camera, |a, b| {
                pose.get(a)?.joints.get(b).copied()
            })?;
        }
        data.link_data(count, &cuts, r.camera != 0)
    }
}
