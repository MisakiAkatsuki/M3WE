//! New PMM 0002 projects. Build and validate one independent image before
//! creating the destination. Source PMMs and referenced assets are read-only.
use crate::edit::Document;
use crate::motion::{
    AccessoryKey, Actor, BoneKey, CameraKey, FaceKey, LightKey, Scene, ShadowKey, SwitchKey,
};
use crate::physics::{GravityKey, Mode};
use crate::render::SurfaceOptions;
use crate::scene::{Camera, LINE};
use anyhow::{Context, Result, ensure};
use encoding_rs::SHIFT_JIS;
use glam::{Quat, Vec3};
use std::{collections::BTreeSet, path::Path};

#[path = "pmm_origin.rs"]
pub(crate) mod origin;
#[path = "pmm_spans.rs"]
mod spans;

// Use the same validated sections as duplicate export. Reading this list
// never opens a model, an optional track or an obsolete editor record.
pub(crate) fn asset_fields(bytes: &[u8]) -> Result<Vec<(&[u8], &'static [&'static str])>> {
    let layout = spans::parse(bytes)?;
    let mut paths: Vec<(&[u8], &'static [&'static str])> = Vec::new();
    for model in layout.models {
        paths.push((&bytes[model.path], &["pmd", "pmx"]));
    }
    for item in layout.accessories {
        paths.push((&bytes[item.path], &["vac", "x"]));
    }
    if !layout.media.is_empty() {
        let audio = &bytes[layout.audio];
        if audio[0] != 0 {
            paths.push((&audio[1..], &["wav"]));
        }
        let movie = &bytes[layout.video];
        if matches!(i32::from_le_bytes(movie[268..272].try_into()?), 0 | 1) {
            paths.push((&movie[12..268], crate::motion::PMM_VIDEO));
        }
        paths.push((&bytes[layout.image][12..268], crate::motion::PMM_IMAGE));
    }
    Ok(paths)
}

#[path = "pmm_rows.rs"]
mod rows;
#[path = "pmm_copy.rs"]
mod copy;
pub(crate) use copy::{check_copy, structure_changed, write_copy};

const LIMIT: usize = 192 * 1024 * 1024;
const MAX_KEYS: usize = 1_500_000;

struct Output {
    bytes: Vec<u8>,
    remaining: usize,
    playback_end: u32,
    end: u32,
}
fn encode(text: &str, limit: usize, field: &str) -> Result<Vec<u8>> {
    let (bytes, _, bad) = SHIFT_JIS.encode(text);
    ensure!(
        !bad && !bytes.contains(&0) && SHIFT_JIS.decode_without_bom_handling(&bytes).0 == text,
        "{field}を Shift_JIS に変換できません　{text}"
    );
    ensure!(
        bytes.len() <= limit,
        "{field}が {limit} バイトを超えています　{text}"
    );
    Ok(bytes.into_owned())
}
struct Row<'a, T> {
    head: T,
    extra: &'a [T],
}
impl<'a, T: Clone> Row<'a, T> {
    // A PMM requires a 0 F record for every track. Evaluate missing heads
    // at 0 F via the first held value without editing the source timeline.
    fn new(keys: &'a [T], fallback: T, frame: impl Fn(&T) -> u32) -> Self {
        let head = keys.first().cloned().unwrap_or(fallback);
        let skip = usize::from(keys.first().is_some_and(|k| frame(k) == 0));
        Self {
            head,
            extra: &keys[skip..],
        }
    }
}
impl Output {
    fn zeros(&mut self, n: usize) {
        self.bytes.resize(self.bytes.len() + n, 0);
    }
    fn byte(&mut self, v: u8) {
        self.bytes.push(v)
    }
    fn flag(&mut self, v: bool) {
        self.byte(v.into())
    }
    fn word(&mut self, v: u32) {
        self.bytes.extend(v.to_le_bytes())
    }
    fn float(&mut self, v: f32) -> Result<()> {
        ensure!(v.is_finite(), "PMM に変換できない数値です");
        self.bytes.extend(v.to_le_bytes());
        Ok(())
    }
    fn xyz(&mut self, v: Vec3) -> Result<()> {
        self.float(v.x)?;
        self.float(v.y)?;
        self.float(v.z)
    }
    fn pose(&mut self, k: &BoneKey) -> Result<()> {
        self.xyz(k.pos)?;
        ensure!(
            k.rot.length_squared() > 1e-14 && k.rot.length_squared().is_finite(),
            "ボーン回転が不正です"
        );
        for c in crate::motion::unit_rotation(k.rot).to_array() {
            self.float(c)?
        }
        Ok(())
    }
    fn curves(&mut self, curves: &[[u8; 4]]) {
        for points in curves {
            self.bytes.extend(points.map(|b| b.min(127)))
        }
    }
    fn field(&mut self, text: &str, n: usize, field: &str) -> Result<()> {
        let bytes = encode(text, n - 1, field)?;
        self.bytes.extend(&bytes);
        self.zeros(n - bytes.len());
        Ok(())
    }
    fn label(&mut self, text: &str, max: usize, field: &str) -> Result<()> {
        let bytes = encode(text, max, field)?;
        self.byte(bytes.len() as u8);
        self.bytes.extend(bytes);
        Ok(())
    }
    fn names(&mut self, names: &[&str], field: &str) -> Result<()> {
        let mut seen = std::collections::BTreeMap::new();
        self.word(names.len() as u32);
        for &name in names {
            let bytes = encode(name, usize::MAX, field)?;
            let field_bytes = &bytes[..bytes.len().min(19)];
            let alias = SHIFT_JIS
                .decode_without_bom_handling(field_bytes)
                .0
                .into_owned();
            ensure!(
                !name.is_empty()
                    && seen
                        .insert(alias, name)
                        .is_none_or(|earlier| earlier == name),
                "{field}が空か、先頭19バイトが重複しています　{name}"
            );
            self.byte(field_bytes.len() as u8);
            self.bytes.extend(field_bytes);
        }
        Ok(())
    }

    // Initial records have implicit positional IDs. Extra records use
    // explicit contiguous IDs and point back to the preceding record in
    // the same row, even when the first record of another row comes next.
    fn rows<T>(
        &mut self,
        rows: &[Row<T>],
        width: usize,
        weight: usize,
        frame: impl Fn(&T) -> u32,
        mut value: impl FnMut(&mut Self, usize, u32, &T) -> Result<()>,
    ) -> Result<()> {
        let extra = rows.iter().map(|r| r.extra.len()).sum::<usize>();
        let count = rows.len() + extra;
        ensure!(
            count <= self.remaining / weight,
            "PMM のキー数が上限を超えています"
        );
        self.remaining -= count * weight;
        ensure!(
            self.bytes.len() + count * width + 4 * (extra + 1) <= LIMIT,
            "PMM のサイズが上限を超えています"
        );
        let mut next = rows.len();
        for (index, row) in rows.iter().enumerate() {
            let start = self.bytes.len();
            self.word(0);
            self.word(0);
            self.word(if row.extra.is_empty() { 0 } else { next as u32 });
            value(self, index, 0, &row.head)?;
            ensure!(
                self.bytes.len() == start + width,
                "PMM 初期レコードの長さが不正です"
            );
            next += row.extra.len();
        }
        self.word(extra as u32);
        next = rows.len();
        for (index, row) in rows.iter().enumerate() {
            let mut back = index as u32;
            let mut last = 0;
            for (i, k) in row.extra.iter().enumerate() {
                let f = frame(k);
                ensure!(
                    f > last && f <= self.end,
                    "PMM のキー時刻が重複または範囲外です　{f} F"
                );
                let start = self.bytes.len();
                self.word(next as u32);
                self.word(f);
                self.word(back);
                back = next as u32;
                next += 1;
                self.word(if i + 1 == row.extra.len() {
                    0
                } else {
                    next as u32
                });
                value(self, index, f, k)?;
                ensure!(
                    self.bytes.len() == start + 4 + width,
                    "PMM 追加レコードの長さが不正です"
                );
                last = f;
            }
        }
        Ok(())
    }
}
impl Output {
    fn parent_id(
        scene: &Scene,
        slots: &[Option<u8>],
        owner: Option<u8>,
        value: Option<(usize, usize)>,
    ) -> Result<(u32, u32)> {
        let Some((index, bone)) = value else {
            return Ok((u32::MAX, 0));
        };
        let id = slots
            .get(index)
            .copied()
            .flatten()
            .context("親モデルが見つかりません")?;
        ensure!(
            Some(id) != owner && bone < scene.actors[index].model.bones.len(),
            "親モデルまたは親ボーンが不正です"
        );
        Ok((id.into(), bone as u32))
    }
    fn camera_light(&mut self, scene: &Scene, current: Camera, slots: &[Option<u8>]) -> Result<()> {
        let camera = Row::new(
            &scene.camera,
            CameraKey {
                frame: 0,
                parent: None,
                distance: current.distance,
                target: current.target,
                rotation: current.rotation,
                perspective: current.perspective,
                fov: current.fov,
                curves: [LINE; 6],
                ..Default::default()
            },
            |k| k.frame,
        );
        self.rows(
            &[camera],
            78,
            1,
            |k| k.frame,
            |o, _, _, k| {
                ensure!(
                    k.fov.is_finite() && (1.0..=179.).contains(&k.fov),
                    "PMM の画角は 1 〜 179 度です"
                );
                o.float(k.distance)?;
                o.xyz(k.target)?;
                o.xyz(k.rotation)?;
                ensure!(
                    k.mount == crate::motion::CameraMount::default(),
                    "カメラ親の位置・回転の補正は焼き込みが必要です　{} F",
                    k.frame
                );
                let (parent, bone) = Self::parent_id(scene, slots, None, k.parent)?;
                o.word(parent);
                o.word(bone);
                o.curves(&k.curves);
                o.flag(!k.perspective);
                o.word(k.fov.round() as u32);
                o.flag(false);
                Ok(())
            },
        )?;
        self.xyz(current.target)?;
        self.zeros(8);
        self.float(current.distance)?;
        self.xyz(current.rotation)?;
        self.flag(!current.perspective);
        let light = Row::new(
            &scene.lights,
            LightKey {
                frame: 0,
                color: current.color,
                direction: current.light,
            },
            |k| k.frame,
        );
        self.rows(
            &[light],
            37,
            1,
            |k| k.frame,
            |o, _, _, k| {
                o.xyz(k.color)?;
                o.xyz(k.direction)?;
                o.flag(false);
                Ok(())
            },
        )?;
        self.xyz(current.color)?;
        self.xyz(current.light)?;
        Ok(())
    }
    fn accessory(
        &mut self,
        scene: &Scene,
        slots: &[Option<u8>],
        a: &Actor,
        asset: &str,
        id: u8,
        draw_rank: u8,
        cursor: u32,
        surface: SurfaceOptions,
    ) -> Result<()> {
        self.byte(id);
        self.field(accessory_name(a), 100, "アクセサリ名")?;
        self.field(asset, 256, "アクセサリ参照先")?;
        self.byte(draw_rank);
        let state = |o: &mut Self, k: &AccessoryKey, current: bool| -> Result<()> {
            ensure!(
                (0.0..=1.0).contains(&k.opacity),
                "アクセサリ不透明度は 0 〜 1 です"
            );
            let alpha = ((1. - k.opacity) * 100.).round() as u8;
            o.byte((alpha << 1) | u8::from(!k.hidden && !a.motion.hidden_all));
            if let Some((model, bone)) = k.parent {
                let slot = slots
                    .get(model)
                    .copied()
                    .flatten()
                    .context("アクセサリの親モデルが見つかりません")?;
                ensure!(
                    bone < scene.actors[model].model.bones.len(),
                    "アクセサリの親ボーンが見つかりません"
                );
                o.word(slot.into());
                o.word(bone as u32);
            } else {
                o.word(u32::MAX);
                o.word(0);
            }
            // The live state and keyed records use different field order.
            if !current {
                o.xyz(k.pos)?;
            }
            o.xyz(k.rotation)?;
            o.float(k.scale)?;
            if current {
                o.xyz(k.pos)?;
            }
            o.flag(k.shadow);
            o.flag(current && surface.additive);
            Ok(())
        };
        let keys = crate::track::accessory_export_keys(&a.accessory);
        let row = Row::new(
            &keys,
            AccessoryKey {
                scale: 1.,
                opacity: 1.,
                ..Default::default()
            },
            |k| k.frame,
        );
        let mut initial = row.head.clone();
        if let Some((a, b, t)) = crate::scene::between(&a.accessory, cursor as f32, |k| k.frame) {
            initial = a.clone();
            let (pos, end, r) = crate::scene::accessory_motion(a, b, t);
            initial.pos = pos;
            initial.rotation = crate::scene::accessory_angles(a.rotation, end, r);
            initial.scale = a.scale + (b.scale - a.scale) * t;
            initial.opacity = a.opacity + (b.opacity - a.opacity) * t;
        }
        self.rows(&[row], 51, 1, |k| k.frame, |o, _, _, k| state(o, k, false))?;
        state(self, &initial, true)
    }
    fn settings(
        &mut self,
        d: &Document,
        view: &View,
        current: Camera,
        pmd_color: u32,
        before: u32,
        slots: &[Option<u8>],
        root: Option<&Path>,
    ) -> Result<()> {
        let scene = &d.scene;
        let (focus, model, bone) = if let Some((i, bone)) = d.follow.tracked {
            let slot = slots
                .get(i)
                .copied()
                .flatten()
                .context("編集視点の追従先にモデルを選んでください")?;
            ensure!(
                bone.is_none_or(|b| b < scene.actors[i].model.bones.len()),
                "編集視点の追従先ボーンが見つかりません"
            );
            (
                if bone.is_some() { 2 } else { 1 },
                u32::from(slot),
                bone.unwrap_or(0) as u32,
            )
        } else {
            (0, u32::MAX, 0)
        };
        self.word(d.frame);
        self.word(0);
        let display_end = view.display_end.max(self.end).min(1_000_000);
        self.word(display_end);
        // Editing mode belongs to the document, even if the actor slots changed.
        self.word(d.pmm_view.export_editing_mode());
        self.byte(focus);
        self.flag(d.looped);
        self.flag(view.move_cursor);
        self.flag(view.play_from_cursor);
        self.word(d.start);
        self.word(self.playback_end);
        let sound = d
            .output
            .audio
            .as_deref()
            .map(|path| asset_path(path, &["wav"], root))
            .transpose()?;
        self.flag(sound.is_some());
        self.field(sound.as_deref().unwrap_or(""), 256, "WAV 音声")?;
        let plate = d
            .output
            .plate
            .as_deref()
            .map(|path| asset_path(path, &["avi", "png", "jpg", "jpeg", "bmp", "tif", "tiff"], root))
            .transpose()?;
        let is_movie = plate
            .as_deref()
            .is_some_and(|s| s.to_ascii_lowercase().ends_with(".avi"));
        let still = d.output.still_plate.as_ref();
        let still_path = still
            .map(|layer| asset_path(&layer.path, &["png", "jpg", "jpeg", "bmp", "tif", "tiff"], root))
            .transpose()?;
        ensure!(
            still.is_none() || plate.is_none() || is_movie,
            "PMM の背景は動画1本と静止画1枚までです"
        );
        if let Some(layer) = still {
            ensure!(
                !d.output.still_on_top || !is_movie,
                "静止画を動画の手前に置く設定は .m3we で保存してください"
            );
            ensure!(
                !layer.cover && !layer.flip && layer.opacity == 1.,
                "静止画のカバー・反転・不透明度は .m3we で保存してください"
            );
        }
        ensure!(
            sound.is_none() || d.output.offset == 0,
            "音声開始フレームのずれは .m3we で保存してください"
        );
        ensure!(
            plate.is_none()
                || (!d.output.plate_cover
                    && !d.output.plate_flip
                    && d.output.plate_opacity == 1.
                    && d.output.plate_offset == 0),
            "背景のカバー・反転・不透明度・開始ずれは .m3we で保存してください"
        );
        let pixels = |index: usize, value: i32, size: u32, job: u32| -> Result<u32> {
            let base = d.output.plate_base[index];
            let base = if base > 0 {
                base
            } else if job > 0 {
                job
            } else {
                size
            };
            let n = (value as f64 * size as f64 / base as f64).round();
            ensure!(
                n.abs() <= size as f64 * 10.,
                "背景の位置が出力サイズの10倍を超えています。位置を調整するか .m3we で保存してください"
            );
            Ok(n as i32 as u32)
        };
        for movie in [true, false] {
            let (path, x, y, scale, enabled) = if !movie && let Some(layer) = still {
                (
                    still_path.as_deref().unwrap_or(""),
                    layer.x,
                    layer.y,
                    layer.scale,
                    layer.visible,
                )
            } else if movie == is_movie
                && let Some(path) = plate.as_deref()
            {
                (
                    path,
                    d.output.plate_x,
                    d.output.plate_y,
                    d.output.plate_scale,
                    d.output.plate_visible,
                )
            } else {
                ("", 0, 0, 1., false)
            };
            let visible = d.output.use_plate && enabled;
            self.word(pixels(0, x, scene.width, d.output.width)?);
            self.word(pixels(1, y, scene.height, d.output.height)?);
            ensure!((0.01..=100.).contains(&scale), "背景の倍率が範囲外です");
            self.float(scale)?;
            self.field(path, 256, "背景")?;
            if movie {
                self.word(visible.into())
            } else {
                self.flag(visible)
            }
        }
        self.flag(view.info);
        self.flag(view.axes);
        self.flag(
            d.output.style.ground && !matches!(d.output.style.shadows, crate::render::Shadows::Off),
        );
        self.float(if d.preview_hz == 0 {
            1000.
        } else {
            d.preview_hz as f32
        })?;
        self.word(d.output.style.screen_mode.clamp(0, 3) as u32);
        self.word(before);
        let style = &d.output.style;
        ensure!(
            (0.0..=2.0).contains(&style.ground_brightness),
            "地面影の明るさは 0 ～ 2 の範囲です"
        );
        ensure!(
            (style.ground_opacity == 0.5 || style.ground_opacity == 1.)
                && style.ground_translucency == 0.5,
            "PMM の地面影は 50% と 100% のみです。任意の不透明度は .m3we で保存してください"
        );
        self.float(style.ground_brightness)?;
        self.flag(style.ground_opacity == 0.5);
        self.byte(match d.physics.mode {
            Mode::Off => 0,
            Mode::Always => 1,
            Mode::Playback => 2,
            Mode::Trace => 3,
        });
        let strength = |k: &GravityKey| -> Result<u32> {
            ensure!(
                k.direction.length_squared() >= 1.0e-12,
                "重力方向ベクトルが短すぎます"
            );
            ensure!(
                (0.0..=1000.).contains(&k.noise_strength) && k.noise_strength.fract() == 0.,
                "重力のノイズ量は整数にしてください"
            );
            Ok(k.noise_strength as u32)
        };
        let g = GravityKey {
            frame: 0,
            acceleration: d.physics.acceleration,
            direction: d.physics.direction,
            noise: d.physics.noise,
            noise_strength: d.physics.noise_strength,
        };
        self.float(g.acceleration)?;
        self.word(strength(&g)?);
        self.xyz(g.direction)?;
        self.flag(g.noise);
        let mut gravity = Row::new(&d.physics.gravity, g, |k| k.frame);
        if gravity.head.frame != 0 {
            gravity.head = g;
        }
        self.rows(
            &[gravity],
            34,
            1,
            |k| k.frame,
            |o, _, _, k| {
                o.flag(k.noise);
                o.word(strength(k)?);
                o.float(k.acceleration)?;
                o.xyz(k.direction)?;
                o.flag(false);
                Ok(())
            },
        )?;
        self.flag(current.shadow_mode != 0);
        self.float(current.shadow_distance)?;
        let shadow = Row::new(
            &scene.shadows,
            ShadowKey {
                frame: 0,
                mode: current.shadow_mode,
                distance: current.shadow_distance,
            },
            |k| k.frame,
        );
        self.rows(
            &[shadow],
            18,
            1,
            |k| k.frame,
            |o, _, _, k| {
                ensure!(k.mode <= 2, "セルフ影のモードは 0、1、2 のいずれかです");
                o.byte(k.mode);
                o.float(k.distance)?;
                o.flag(false);
                Ok(())
            },
        )?;
        self.word(pmd_color >> 16);
        self.word((pmd_color >> 8) & 255);
        self.word(pmd_color & 255);
        self.flag(d.output.background == [0; 3]);
        self.word(model);
        self.word(bone);
        for i in 0..16 {
            self.float(if i % 5 == 0 { 1. } else { 0. })?
        }
        self.flag(d.follow.edit);
        self.flag(false);
        self.flag(d.physics.floor);
        self.word(d.frame);
        // MMD 9.32 emits one slot and one 32-bit value per model after the
        // current frame. For 0001 upgrades use the value MMD writes on import.
        let count = slots.iter().flatten().count();
        self.flag(count > 0);
        for (i, &slot) in slots.iter().flatten().enumerate() {
            self.byte(slot);
            self.word(view.model_extension.get(i).copied().unwrap_or(3));
        }
        Ok(())
    }
}
impl Output {
    fn model(
        &mut self,
        a: &Actor,
        slot: u8,
        ranks: (u8, u8),
        path: &str,
        cursor: u32,
        scene: &Scene,
        slots: &[Option<u8>],
        surface: SurfaceOptions,
        model_switch: bool,
        ui: Option<&ModelUi>,
        source: Option<(&[u8], &spans::Model)>,
    ) -> Result<()> {
        let m = &a.model;
        let motion = &a.motion;
        let bones = m.bones.iter().map(|b| b.name.as_str()).collect::<Vec<_>>();
        // Some PMM writers omit the PMD base shape. A copy must retain the
        // original channel count, even if the model normally has a base.
        let base = m.pmm_base.as_deref().filter(|_| {
            source.is_none_or(|(_, layout)| layout.face_count == m.morphs.len() + 1)
        });
        let faces = base
            .into_iter()
            .chain(m.morphs.iter().map(|v| v.name.as_str()))
            .collect::<Vec<_>>();
        let mut ik = m
            .bones
            .iter()
            .enumerate()
            .filter_map(|(i, b)| b.ik.map(|_| i))
            .collect::<Vec<_>>();
        let mut parents = std::iter::once(u32::MAX)
            .chain(
                m.bones
                    .iter()
                    .enumerate()
                    .filter_map(|(i, b)| b.pmm_parent.then_some(i as u32)),
            )
            .collect::<Vec<_>>();
        if let Some((raw, layout)) = source {
            ensure!(
                bones.len() == layout.bone_count && faces.len() == layout.face_count,
                "元の PMM とボーンまたは表情の数が異なります。新規 PMM に書き出してください"
            );
            let ids = |bytes: &[u8]| bytes.chunks_exact(4)
                .map(|b| u32::from_le_bytes(b.try_into().unwrap())).collect::<Vec<_>>();
            ik = ids(&raw[layout.ik_ids.clone()]).into_iter().map(|v| v as usize).collect();
            ensure!(ik.iter().all(|&id| id < bones.len()), "元の PMM の IK 番号が不正です");
            parents = ids(&raw[layout.parent_ids.clone()]);
        }
        ensure!(
            bones.len() <= 65535
                && faces.len() <= 65535
                && parents.len() <= 65535
                && m.pmm_displays <= 255,
            "ボーン・表情・外部親・表示枠の数が PMM の上限を超えています"
        );
        let known = bones.iter().copied().collect::<BTreeSet<_>>();
        let known_faces = faces.iter().copied().collect::<BTreeSet<_>>();
        let known_ik = ik.iter().map(|&i| bones[i]).collect::<BTreeSet<_>>();
        for (name, keys) in &motion.bones {
            ensure!(
                keys.is_empty() || known.contains(name.as_str()),
                "モデルに未割り当てのボーン　{name}"
            );
        }
        for (name, keys) in &motion.faces {
            ensure!(
                keys.is_empty() || known_faces.contains(name.as_str()),
                "モデルに未割り当ての表情　{name}"
            );
        }
        for k in &motion.switches {
            for name in k.ik.keys() {
                ensure!(
                    known_ik.contains(name.as_str()),
                    "モデルに未割り当ての IK　{name}"
                );
            }
        }
        let displays = m.pmm_displays as u8;
        self.byte(slot);
        self.label(&m.name, 255, "モデル名")?;
        let english = m.label(true);
        self.label(
            if english == m.name || SHIFT_JIS.encode(english).2 {
                ""
            } else {
                english
            },
            255,
            "英語モデル名",
        )?;
        self.field(path, 256, "モデル参照先")?;
        self.byte(displays);
        let raw_bones = (0..m.bones.len())
            .map(|i| m.bone_source(i))
            .collect::<Vec<_>>();
        let raw_faces = base
            .into_iter()
            .chain((0..m.morphs.len()).map(|i| m.face_source(i)))
            .collect::<Vec<_>>();
        self.names(&raw_bones, "ボーン名")?;
        self.names(&raw_faces, "表情名")?;
        self.word(ik.len() as u32);
        for &index in &ik {
            self.word(index as u32)
        }
        self.word(parents.len() as u32);
        for &id in &parents {
            self.word(id)
        }
        let first = SwitchKey {
            frame: 0,
            visible: true,
            ..Default::default()
        };
        let current = motion
            .switches
            .iter()
            .rev()
            .find(|k| k.frame <= cursor && !k.parent_only)
            .unwrap_or(&first);
        self.byte(ranks.0);
        self.flag(current.visible && !motion.hidden_all);
        for i in 0..5 {
            let limit = if i == 0 {
                raw_bones.len()
            } else {
                raw_faces.len()
            };
            let selected = ui
                .and_then(|x| x.selection.get(i).copied())
                .filter(|&n| n == 0 || (n as usize) < limit);
            self.word(selected.unwrap_or(u32::MAX));
        }
        self.byte(displays);
        for i in 0..displays as usize {
            self.flag(ui.and_then(|x| x.expanded.get(i)).copied().unwrap_or(false));
        }
        self.word(ui.map_or(0, |x| x.scroll.min(65535)));
        self.word(ui.filter(|_| source.is_some()).map_or(self.end, |x| {
            x.duration.min(self.end).max(motion.last_frame())
        }));
        let off = |name: &str, f: u32| {
            motion
                .physics_off
                .get(name)
                .is_some_and(|v| v.binary_search(&f).is_ok())
        };
        let bone_keys = |name: &str| motion.bones.get(name).map_or(&[][..], Vec::as_slice);
        let face_keys = |name: &str| motion.faces.get(name).map_or(&[][..], Vec::as_slice);
        let bones_rows = bones
            .iter()
            .map(|&name| {
                Row::new(
                    bone_keys(name),
                    BoneKey {
                        frame: 0,
                        pos: Vec3::ZERO,
                        rot: Quat::IDENTITY,
                        curves: [LINE; 4],
                        ..Default::default()
                    },
                    |k| k.frame,
                )
            })
            .collect::<Vec<_>>();
        self.rows(
            &bones_rows,
            58,
            1,
            |k| k.frame,
            |o, index, f, k| {
                o.curves(&k.curves);
                o.pose(k)?;
                o.flag(false);
                o.flag(off(bones[index], f));
                Ok(())
            },
        )?;
        let reference = match (base, source) {
            (Some(_), Some((raw, layout))) => {
                rows::reference_morph(&raw[layout.faces.clone()], layout.face_count)?
            }
            _ => Vec::new(),
        };
        let face_rows = faces
            .iter()
            .enumerate()
            .map(|(i, &name)| {
                let keys = if i == 0 && base.is_some() { &reference[..] } else { face_keys(name) };
                Row::new(keys, FaceKey::default(), |k| k.frame)
            })
            .collect::<Vec<_>>();
        self.rows(
            &face_rows,
            17,
            1,
            |k| k.frame,
            |o, _, _, k| {
                o.float(k.value)?;
                o.flag(false);
                Ok(())
            },
        )?;
        let mut switches = Row::new(&motion.switches, first.clone(), |k| k.frame);
        if switches.head.frame != 0 {
            switches.head = first.clone()
        }
        let mut bindings = vec![(u32::MAX, 0u32); parents.len()];
        let mut active = bindings.clone();
        let mut visible = true;
        let (mut from, mut until) = (0, self.end);
        let mut enabled = vec![true; ik.len()];
        let mut cursor_ik = enabled.clone();
        let known = parents
            .iter()
            .enumerate()
            .map(|(index, &child)| (child as i32, index))
            .collect::<std::collections::BTreeMap<_, _>>();
        self.rows(
            &[switches],
            14 + ik.len() + 8 * parents.len(),
            1 + ik.len(),
            |k| k.frame,
            |o, _, frame, k| {
                // Parent-only edits have no visibility channel. PMM stores
                // both on a single row, so carry the last keyed state.
                if !k.parent_only {
                    visible = k.visible;
                }
                o.flag(visible && !motion.hidden_all);
                for (j, &id) in ik.iter().enumerate() {
                    if let Some(&on) = k.ik.get(bones[id]) {
                        enabled[j] = on;
                    }
                    o.flag(enabled[j]);
                }
                if let Some(links) = &k.parents {
                    bindings.fill((u32::MAX, 0));
                    for (&child, link) in links {
                        let i = *known
                            .get(&child)
                            .with_context(|| format!("外部親の対象外のボーンです　{child}"))?;
                        ensure!(
                            link.offset == Vec3::ZERO && link.basis == Quat::IDENTITY,
                            "外部親の位置と回転の補正は焼き込みが必要です"
                        );
                        bindings[i] = if link.ground {
                            ensure!(
                                link.parent.is_none(),
                                "地面と親ボーンを同時に指定できません"
                            );
                            (u32::MAX - 1, 0)
                        } else {
                            Self::parent_id(scene, slots, Some(slot), link.parent)?
                        };
                    }
                }
                for &(id, bone) in &bindings {
                    o.word(id);
                    o.word(bone);
                }
                if frame <= cursor {
                    from = frame;
                    active.clone_from(&bindings);
                    cursor_ik.clone_from(&enabled);
                } else {
                    until = until.min(frame);
                }
                o.flag(false);
                Ok(())
            },
        )?;
        for &name in &bones {
            let keys = bone_keys(name);
            let (pos, rot) = crate::scene::bone(keys, cursor as f32);
            self.pose(&BoneKey {
                pos,
                rot,
                ..Default::default()
            })?;
            self.flag(
                keys.iter()
                    .rev()
                    .find(|k| k.frame <= cursor)
                    .is_some_and(|k| off(name, k.frame)),
            );
            self.zeros(2);
        }
        for (i, &name) in faces.iter().enumerate() {
            self.float(if i == 0 && base.is_some() { 0. } else {
                crate::scene::face(face_keys(name), cursor as f32)
            })?;
        }
        for on in cursor_ik {
            self.flag(on)
        }
        for (id, bone) in active {
            self.word(from);
            self.word(until);
            self.word(id);
            self.word(bone);
        }
        self.flag(surface.additive);
        self.float(surface.width)?;
        // Preserve the per-model switch adjacent to the line width. It is
        // independent of material options and the global shadow key.
        self.flag(model_switch);
        self.byte(ranks.1);
        Ok(())
    }
}
fn asset_path(path: &Path, formats: &[&str], root: Option<&Path>) -> Result<String> {
    let full = path
        .canonicalize()
        .with_context(|| format!("参照先がありません　{}", path.display()))?;
    ensure!(
        full.is_file()
            && full
                .extension()
                .is_some_and(|ext| formats.iter().any(|s| ext.eq_ignore_ascii_case(s))),
        "PMM に指定できない素材です　{}",
        path.display()
    );
    let raw = full.to_str().context("素材のファイル名を変換できません")?;
    let value = raw.strip_prefix(r"\\?\").unwrap_or(raw);
    #[cfg(windows)]
    ensure!(
        value.as_bytes().get(1) == Some(&b':') && value.as_bytes()[0].is_ascii_alphabetic(),
        "ローカルドライブの素材を選択してください"
    );
    // A Mac volume has no Windows drive letter. Keep links below the
    // destination in MMD notation, including when the Mac home isn't CP932.
    #[cfg(target_os = "macos")]
    let portable = root.and_then(|dir| full.strip_prefix(dir).ok())
        .and_then(Path::to_str).map(|s| s.replace('/', "\\"));
    #[cfg(target_os = "macos")]
    let value = portable.as_deref().unwrap_or(value);
    if let Some(root) = root {
        // Do this before publishing any bytes. A portable copy with the same
        // name can otherwise silently replace the user's selected asset.
        if let Some(found) = crate::relink::pmm_asset(root, value, formats)? {
            let resolved = found.to_string_lossy();
            ensure!(
                found.canonicalize()? == full,
                "この保存先では別の同名ファイルが読み込まれます。保存先を変更してください。\n使用中　{value}\n再読込　{}",
                resolved.strip_prefix(r"\\?\").unwrap_or(&resolved)
            );
        }
        if formats == ["wav"] {
            ensure!(
                full.starts_with(root),
                "WAV のあるフォルダーか、その親フォルダーに PMM を保存してください。\n{value}"
            );
        }
    }
    Ok(value.to_string())
}
pub(crate) fn encoding_notice(d: &Document) -> Option<String> {
    let count = d.scene.actors.iter().filter(|a| a.model.utf8_pmx)
        .map(|a| &a.model.path).collect::<BTreeSet<_>>().len();
    (count > 0).then(|| if d.english_ui {
        format!("MMD may not open the UTF-8 PMX files in this project ({count}). Exporting the PMM leaves the model files unchanged.")
    } else {
        format!("UTF-8 の PMX が {count} 件あります。MMD で読み込めない場合があります。元のモデルの文字コードは変更しません。")
    })
}

/// Check the live scene before an export snapshot drops the extra tracks.
/// The PMM writer can store only one camera and one directional light.
pub(crate) fn check_scene(d: &Document) -> Result<()> {
    let en = d.english_ui;
    ensure!(!d.is_sequence(), "{}", if en {
        "Open the scene you want to export. PMM cannot store a sequence."
    } else {
        "PMMにシーケンスは保存できません。書き出すシーンを開いてください。"
    });
    let rig = &d.scene.rig;
    if rig.standard() {
        return Ok(());
    }
    let mut reasons = Vec::new();
    let mut add = |present: bool, ja, english| {
        if present { reasons.push(if en { english } else { ja }); }
    };
    add(rig.cameras.len() != 1, "複数のカメラ", "multiple cameras");
    add(!rig.cuts.is_empty(), "カメラの切り替え", "camera cuts");
    add(!rig.targets.is_empty(), "ターゲットカメラ", "target cameras");
    add(!rig.motion.is_empty(), "カメラリグ", "camera rigs");
    add(rig.lights.len() != 1, "追加のライト", "additional lights");
    add(rig.lights.first().is_some_and(|light| light.off), "ライトの非表示", "a disabled light");
    add(!rig.gaze.is_empty(), "視線の追従", "gaze tracking");
    anyhow::bail!("{}", if en {
        format!("PMM cannot store {}. Save this project as .m3we to keep these settings.", reasons.join(", "))
    } else {
        format!("{}はPMMに書き出せません。設定を残すには、作品を.m3weで保存してください。", reasons.join("、"))
    })
}

fn is_accessory(actor: &Actor) -> bool {
    !actor.accessory.is_empty()
        || actor.model.path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("x"))
}

fn outline_changes(s: SurfaceOptions, pmx: bool, en: bool) -> String {
    let mut changes = Vec::new();
    if !s.edges {
        changes.push(if en { "none → per material" } else { "輪郭なし → 材質ごと" }.to_owned());
    } else if s.all_edges {
        changes.push(if en { "all → per material" } else { "全材質 → 材質ごと" }.to_owned());
    }
    if s.fixed_width {
        // The PMM writer stores the model multiplier even in fixed-pixel mode.
        changes.push(if en {
            format!("fixed {} px → {}×", s.width_px, s.width)
        } else {
            format!("{}px固定 → {}倍", s.width_px, s.width)
        });
    }
    if pmx && s.line_color.is_some() {
        changes.push(if en { "custom color → material color" } else { "指定色 → 材質色" }.to_owned());
    }
    changes.join(if en { ", " } else { "、" })
}

fn surface_omissions(d: &Document, items: &mut Vec<String>) {
    let en = d.english_ui;
    let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
    let mut other = 0;
    for &(index, mut surface) in &d.output.surfaces {
        let Some(actor) = d.scene.actors.get(index) else {
            other += 1;
            continue;
        };
        let prop = is_accessory(actor);
        let defaults = SurfaceOptions::for_actor(prop);
        if !prop {
            let change = outline_changes(surface, actor.model.pmx, en);
            if !change.is_empty() {
                if let Some((_, ids)) = groups.iter_mut().find(|(key, _)| *key == change) {
                    ids.push(index + 1);
                } else {
                    groups.push((change, vec![index + 1]));
                }
            }
            // Only count unrelated overrides below. An inactive pixel width is not a change.
            surface = SurfaceOptions {
                edges: defaults.edges, all_edges: defaults.all_edges, width: defaults.width,
                fixed_width: defaults.fixed_width, width_px: defaults.width_px,
                line_color: defaults.line_color, ..surface
            };
        }
        surface.additive = defaults.additive;
        other += usize::from(surface != defaults);
    }
    // Keep the native confirmation usable even with many distinct widths.
    for (_, ids) in &mut groups { ids.sort_unstable(); }
    groups.sort_by_key(|(_, ids)| ids[0]);
    for (change, ids) in groups.iter().take(5) {
        let mut numbers = ids.iter().take(5).map(usize::to_string).collect::<Vec<_>>()
            .join(if en { ", " } else { "、" });
        if ids.len() > 5 {
            let n = ids.len() - 5;
            numbers += &if en { format!(" and {n} more") } else { format!("ほか{n}体") };
        }
        items.push(if en {
            let label = if ids.len() == 1 { "Model" } else { "Models" };
            format!("{label} {numbers} outlines ({change})")
        } else {
            format!("モデル{numbers}のエッジ（{change}）")
        });
    }
    let rest = groups.iter().skip(5).map(|(_, ids)| ids.len()).sum::<usize>();
    if rest > 0 {
        items.push(if en { format!("Other model outlines ({rest})") } else { format!("ほか{rest}体のエッジ設定") });
    }
    if other > 0 {
        items.push(if en { format!("Unsupported surface overrides ({other})") } else { format!("PMM非対応の材質設定 {other} 件") });
    }
}

/// Summarize omissions on the UI thread before making a lightweight export
/// snapshot. Keep credits, notes, filenames and marker text out of the dialog.
pub(crate) fn omissions(d: &Document) -> Vec<String> {
    let en = d.english_ui;
    let mut items = Vec::new();
    let mut count = |ja: &str, english: &str, n: usize| {
        if n > 0 {
            items.push(if en { format!("{english} ({n})") } else { format!("{ja} {n} 件") });
        }
    };
    count("元のテクスチャへの参照（画像はモデル側に必要です）","External texture links (images needed alongside models)",
        d.scene.actors.iter().map(|a|a.model.texture_links.len()).sum());
    count("アクセサリの追従切替前の姿勢（前のフレームにキーを追加）",
        "Accessory transitions (saved as an extra key on the preceding frame)",
        d.scene.actors.iter().map(|a| a.accessory.windows(2).filter(|p| crate::track::accessory_needs_boundary(p)).count()).sum());
    count("モデル別クレジット", "Model credits", d.credits.values().filter(|s| !s.trim().is_empty()).count());
    count("修正レイヤー（元のキーのみ保存）", "Correction layers (base keys only)",
        d.scene.actors.iter().filter(|a| a.motion.overlays.is_empty()).map(|a| a.motion.corrections.len()).sum());
    count("修正レイヤーの編集情報（キーに変換）", "Editable correction layers (converted to keys)",
        d.scene.actors.iter().filter(|a| !a.motion.overlays.is_empty()).map(|a| a.motion.corrections.len()).sum());
    let layers = &d.output.compositing.layers;
    let titles = layers.iter().filter(|layer| layer.text.is_some()).count();
    count("テキストレイヤー", "Text layers", titles);
    count("調整レイヤー（コンポジット）", "Adjustment layers (compositing)", layers.len() - titles);
    count("公開クレジット", "Public credits", usize::from(!d.credit_sheet[0].trim().is_empty()));
    count("非公開メモ", "Private notes", usize::from(!d.credit_sheet[1].trim().is_empty()));
    count("モーションのファイル名", "Motion filenames", d.credit_sheet[2].lines().filter(|s| !s.trim().is_empty()).count());
    count("モデル別マット", "Model mattes", d.output.mattes.iter()
        .filter(|(_, mode)| !matches!(mode, crate::export::MatteMode::None)).count());
    count("マーカー", "Markers", d.markers.len());
    count("口パクの編集範囲", "Lip sync ranges", d.lyrics.regions.len());
    count("クリップの編集情報", "Editable clips", d.clips.len());
    count("未登録の変更", "Unregistered edits", d.draft_count());
    surface_omissions(d, &mut items);
    let mut flag = |ja: &str, english: &str, set: bool| {
        if set { items.push(if en { english } else { ja }.to_owned()); }
    };
    flag("他のシーンとシーケンス（現在のシーンのみ保存）",
        "Other scenes and the sequence (only the current scene is saved)",
        d.book.as_ref().is_some_and(|b| b.meta.names.len() > 1 || !b.meta.edit.cuts.is_empty()));
    flag("透視オフの構図（MMDではカメラの距離が画面の横幅になります）",
        "Orthographic framing (MMD uses the camera distance as the visible width)",
        d.scene.camera.iter().any(|key| !key.perspective && !key.mmd_ortho));
    let defaults = crate::physics::Options::default();
    flag("物理のシード値", "Physics seed", d.physics.seed != defaults.seed);
    flag("物理の計算頻度", "Physics frequency", d.physics.hz != defaults.hz);
    flag("物理演算の詳細モード", "Detailed physics", d.physics.modern);
    flag("風・モデル別の重力設定", "Wind and per-model gravity", !d.scene.wind.is_empty() || d.physics.forces != defaults.forces);
    flag("物理演算の固定", "Frozen physics", d.cache.frozen().is_some());
    flag("描画スタイル", "Rendering style", d.output.style.look != crate::render::Look::Mmd);
    flag("ソフトシャドウ", "Soft shadows", d.output.style.shadows == crate::render::Shadows::Soft);
    flag("レイトレーシングの影と反射", "Ray-traced shadows and reflections", d.output.style.requires_dxr());
    flag("高解像度セルフ影", "High-resolution self shadows", d.output.style.high_resolution_shadows);
    items
}

fn validate_model(a: &Actor, current: &crate::model::Model) -> Result<()> {
    // PMM reopens the original file in MMD, including references ignored by the editor.
    ensure!(
        !current.stale_material_index,
        "材質モーフが存在しない材質を参照しているため、PMM に書き出せません。PMX の参照先を修正してください　{}",
        current.name
    );
    // The display count and row IDs must still match the asset on disk.
    let model = &a.model;
    fn sig(b: &crate::model::Bone) -> (&str, bool, bool) {
        (&b.name, b.ik.is_some(), b.pmm_parent)
    }
    ensure!(
        current.pmm_displays == model.pmm_displays
            && current.utf8_pmx == model.utf8_pmx
            && current.pmm_base == model.pmm_base
            && current.pmm_bone_names == model.pmm_bone_names
            && current.pmm_face_names == model.pmm_face_names
            && current
                .bones
                .iter()
                .map(sig)
                .eq(model.bones.iter().map(sig))
            && current
                .morphs
                .iter()
                .map(|f| &f.name)
                .eq(model.morphs.iter().map(|f| &f.name)),
        "モデルのボーン、表情、表示枠、IK の構成が変わりました。読み直してください　{}",
        model.name
    );
    Ok(())
}
// In selection mode MMD suppresses ground shadows and outlines. NONE lets
// a newly exported project open with its full shading.
const NO_EDIT: u32 = 2;

pub(crate) fn editing_mode(value: u32) -> u32 {
    match value {
        0..=4 => value,
        _ => NO_EDIT,
    }
}

/// Per-scene playback, viewport and PMM editor settings.
/// Object references stay in PMM slot order and are checked at output time.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct View {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) origin: Option<origin::Reference>,
    pub display_end: u32,
    // Keep the existing .m3we key so saved selections survive round trips.
    #[serde(rename = "display_offset")]
    pub editing_mode: u32,
    pub info: bool,
    pub axes: bool,
    pub selected_model: u8,
    pub selected_accessory: u8,
    pub accessory_scroll: u32,
    pub move_cursor: bool,
    pub play_from_cursor: bool,
    pub panel_width: u32,
    pub panes: [bool; 6],
    pub camera: Option<bool>,
    pub model_switches: Vec<bool>,
    pub models: Vec<ModelUi>,
    pub model_extension: Vec<u32>,
}
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ModelUi {
    pub selection: [u32; 5],
    pub expanded: Vec<bool>,
    pub scroll: u32,
    pub duration: u32,
}
impl View {
    fn export_editing_mode(&self) -> u32 {
        // PMM imports always carry the camera/model selector. Native projects
        // saved by earlier versions have a zero placeholder, not a selection.
        if self.camera.is_some() || self.origin.is_some() {
            editing_mode(self.editing_mode)
        } else {
            NO_EDIT
        }
    }
}

impl Default for View {
    fn default() -> Self {
        Self {
            origin: None,
            display_end: 0,
            editing_mode: NO_EDIT,
            info: true,
            axes: true,
            selected_model: 0,
            selected_accessory: 0,
            accessory_scroll: 0,
            move_cursor: true,
            play_from_cursor: true,
            panel_width: 300,
            panes: [true; 6],
            camera: None,
            model_switches: Vec::new(),
            models: Vec::new(),
            model_extension: Vec::new(),
        }
    }
}

fn accessory_name(a: &Actor) -> &str {
    if a.motion.name.trim().is_empty() {
        &a.model.name
    } else {
        &a.motion.name
    }
}
struct Ranks {
    models: Vec<(u8, u8)>,
    accessories: Vec<u8>,
    before: u32,
}

fn ranks(slots: &[Option<u8>], draw: &[usize], calculation: &[usize]) -> Result<Ranks> {
    // PMM stores independent permutations for models and props. Leave the
    // original slot numbers alone, because parents refer to those numbers.
    let order = |requested: &[usize]| -> Result<Vec<usize>> {
        ensure!(
            requested.iter().all(|&i| i < slots.len()),
            "描画順・計算順の参照先が不正です"
        );
        let mut seen = vec![false; slots.len()];
        Ok(requested
            .iter()
            .copied()
            .chain(0..slots.len())
            .filter(|&i| !std::mem::replace(&mut seen[i], true))
            .collect())
    };
    let draw = order(draw)?;
    let count = slots.iter().flatten().count();
    let before = draw.iter().take_while(|&&i| slots[i].is_none()).count();
    ensure!(
        draw[before..before + count]
            .iter()
            .all(|&i| slots[i].is_some()),
        "PMM ではモデル間にアクセサリを挟めません。全モデルの前後に移すか .m3we で保存してください"
    );
    let mut models = vec![(0, 0); count];
    let mut props = vec![0u8; slots.len()];
    let mut x = 0;
    for (pos, &index) in draw.iter().enumerate() {
        if let Some(slot) = slots[index] {
            models[usize::from(slot)].0 = (pos - before + 1) as u8;
        } else {
            props[index] = x;
            x += 1;
        }
    }
    for (position, slot) in order(calculation)?
        .into_iter()
        .filter_map(|i| slots[i])
        .enumerate()
    {
        models[usize::from(slot)].1 = (position + 1) as u8;
    }
    let accessories = props
        .into_iter()
        .zip(slots)
        .filter_map(|(rank, slot)| slot.is_none().then_some(rank))
        .collect();
    Ok(Ranks {
        models,
        accessories,
        before: before as u32,
    })
}

#[cfg(test)]
pub(crate) fn encode_project(d: &Document) -> Result<Vec<u8>> {
    encode_at(d, None)
}

fn encode_at(d: &Document, root: Option<&Path>) -> Result<Vec<u8>> {
    encode_with_layout(d, root, None, d.scene.end)
}

fn encode_with_layout(
    d: &Document, root: Option<&Path>, original: Option<(&[u8], &spans::Layout)>,
    playback_end: u32,
) -> Result<Vec<u8>> {
    let s = &d.scene;
    ensure!(
        (1..=8192).contains(&s.width) && (1..=8192).contains(&s.height),
        "PMM の画像サイズを確認してください"
    );
    ensure!(
        (1..=1_000_000).contains(&s.end)
            && d.frame <= s.end
            && d.start <= d.last
            && d.last <= s.end,
        "再生範囲と現在フレームを確認してください"
    );
    let mut models = Vec::new();
    let mut accessories = Vec::new();
    let mut slots = Vec::new();
    let mut model_surfaces = Vec::new();
    let mut accessory_surfaces = Vec::new();
    let mut pmd_color = None;
    for (index, a) in s.actors.iter().enumerate() {
        let is_x = is_accessory(a);
        let surface = d
            .output
            .surfaces
            .iter()
            .find(|(id, _)| *id == index)
            .map(|(_, v)| *v)
            .unwrap_or_else(|| SurfaceOptions::for_actor(is_x));
        ensure!(surface.is_valid(), "{} の材質設定が不正です", a.model.name);
        if is_x {
            accessory_surfaces.push(surface);
            ensure!(accessories.len() < 255, "PMM のアクセサリは255件までです");
            slots.push(None);
            accessories.push((a, asset_path(&a.model.path, &["x"], root)?));
        } else {
            ensure!(models.len() < 255, "PMM のモデルは255件までです");
            slots.push(Some(models.len() as u8));
            if !a.model.pmx {
                let rgb = surface.line_color.unwrap_or(0);
                ensure!(
                    pmd_color.is_none_or(|old| old == rgb),
                    "PMM の PMD 輪郭色は全モデルで共通です"
                );
                pmd_color = Some(rgb);
            }
            model_surfaces.push(surface);
            models.push((a, asset_path(&a.model.path, &["pmx", "pmd"], root)?));
            // Copying already validated this snapshot against the models
            // decoded from the verified original. Only a new export needs I/O.
            if original.is_none() {
                validate_model(a, &crate::model::load(&a.model.path)?)?;
            }
        }
    }
    let order = ranks(&slots, &s.draw_order, &s.calculation_order)?;
    // Ordinal positions are used for the rank arrays. The parent references
    // in the records themselves use the file's original (possibly sparse) IDs.
    if let Some((_, layout)) = original {
        ensure!(layout.models.len() == models.len() && layout.accessories.len() == accessories.len(),
            "元の PMM とモデル構成が異なります。新規 PMM に書き出してください");
        for (slot, model) in slots.iter_mut().flatten().zip(&layout.models) {
            *slot = model.slot;
        }
    }
    let current = crate::scene::local_view(s, d.frame as f32);
    // A changed actor list can have the same length as the original. Never
    // transfer slot-specific state to a different model or mutate the tab.
    let reset;
    let view = if original.is_none() && structure_changed(d) {
        reset = View::default();
        &reset
    } else {
        &d.pmm_view
    };
    let mut out = Output {
        bytes: Vec::new(),
        remaining: MAX_KEYS,
        playback_end,
        end: s.end,
    };
    out.bytes.extend(b"Polygon Movie maker 0002");
    out.zeros(6);
    out.word(s.width);
    out.word(s.height);
    out.word(view.panel_width.clamp(100, 8192));
    out.float(current.fov)?;
    // View::camera is the imported flag. Export the view at the time of
    // the snapshot, just as a native project save does.
    out.flag(models.is_empty() || d.starts_in_camera_view());
    for pane in view.panes {
        out.flag(pane)
    }
    out.byte(
        view
            .selected_model
            .min(models.len().saturating_sub(1) as u8),
    );
    out.byte(models.len() as u8);
    for (i, (actor, asset)) in models.iter().enumerate() {
        out.model(
            actor,
            original.map_or(i as u8, |(_, l)| l.models[i].slot),
            order.models[i],
            asset,
            d.frame,
            s,
            &slots,
            model_surfaces[i],
            if view.model_switches.len() == models.len() {
                view.model_switches[i]
            } else {
                true
            },
            view
                .models
                .get(i)
                .filter(|_| view.models.len() == models.len()),
            original.map(|(bytes, l)| (bytes, &l.models[i])),
        )
        .with_context(|| format!("モデル {}", actor.model.name))?;
    }
    out.camera_light(s, current, &slots)?;
    let selected = match d.target {
        crate::track::Target::Accessory(index) if slots.get(index) == Some(&None) => {
            slots[..index].iter().filter(|v| v.is_none()).count() as u8
        }
        _ => view
            .selected_accessory
            .min(accessories.len().saturating_sub(1) as u8),
    };
    out.byte(selected);
    out.word(view.accessory_scroll.min(accessories.len() as u32));
    out.byte(accessories.len() as u8);
    for (a, _) in &accessories {
        out.field(accessory_name(a), 100, "アクセサリ名")?;
    }
    for (i, (actor, asset)) in accessories.iter().enumerate() {
        out.accessory(
            s,
            &slots,
            actor,
            asset,
            original.map_or(i as u8, |(_, l)| l.accessories[i].slot),
            order.accessories[i],
            d.frame,
            accessory_surfaces[i],
        )?;
    }
    out.settings(d, view, current, pmd_color.unwrap_or(0), order.before, &slots, root)?;
    ensure!(out.bytes.len() <= LIMIT, "PMM の容量が上限を超えています");
    Ok(out.bytes)
}

pub fn write(d: &Document, path: &Path) -> Result<()> {
    check_scene(d)?;
    ensure!(
        path.extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("pmm")),
        "出力先の拡張子は .pmm を指定してください"
    );
    let target = crate::project::local(path, true)?;
    let root = target.parent().context("PMM の保存先を確認してください")?.canonicalize()?;
    let data = encode_at(d, Some(&root))?;
    crate::project::write_new_bytes(path, &data)
        .with_context(|| format!("新しい PMM を保存できません　{}", path.display()))
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn pmm_rejects_stale_material_indices_in_the_external_model() -> Result<()> {
        let scene = crate::test_scene::scene();
        let actor = &scene.actors[0];
        let mut current = actor.model.clone();
        validate_model(actor, &current)?;
        current.stale_material_index = true;
        assert!(validate_model(actor, &current).is_err());
        Ok(())
    }

    #[test]
    fn accessory_parent_cut_exports_the_previous_placement_for_pmm_only() {
        let start = AccessoryKey { opacity: 1., scale: 1., ..Default::default() };
        let end = AccessoryKey {
            frame: 50, parent: Some((0, 0)), pos: glam::Vec3::Z * 10.,
            incoming: Some((glam::Vec3::X * 50., glam::Vec3::ZERO)), ..start.clone()
        };
        let live = [start, end];
        let pmm = crate::track::accessory_export_keys(&live);
        assert_eq!(pmm.len(), 3);
        assert_eq!((pmm[1].frame, pmm[1].parent), (49, None));
        assert!((pmm[1].pos.x - 49.).abs() < 1e-5);
        assert_eq!(pmm[2], live[1]);
        assert_eq!(crate::track::accessory_export_keys(&pmm).len(), 3);
    }

    #[test]
    fn pmm_warns_about_text_and_effects_without_including_content() -> Result<()> {
        let mut d = Document::new(crate::scene::blank(), None);
        let layer = serde_json::json!({
            "id":1, "name":"private", "enabled":true, "start":0, "end":4, "target":-1,
            "mode":"normal", "opacity":{"value":100}, "effects":[]
        });
        let mut title = layer.clone();
        title["id"] = 2.into();
        title["text"] = serde_json::json!({
            "body":"private", "font":"Arial", "bold":false, "size":20, "spacing":0,
            "leading":0, "align":"center", "fill":[255,255,255], "outline":[0,0,0],
            "stroke":0, "shadow":0, "x":{"value":0}, "y":{"value":0},
            "rotation":{"value":0}, "scale":{"value":100}
        });
        d.output.compositing = serde_json::from_value(serde_json::json!({"layers":[title,layer]}))?;
        d.english_ui = false;
        assert_eq!(omissions(&d), ["テキストレイヤー 1 件", "調整レイヤー（コンポジット） 1 件"]);
        d.english_ui = true;
        assert_eq!(omissions(&d), ["Text layers (1)", "Adjustment layers (compositing) (1)"]);
        Ok(())
    }

    #[test]
    fn pmm_outline_notice_tracks_the_exported_scale_and_model_format() {
        let mut d = Document::new(crate::test_scene::scene(), None);
        d.scene.actors[0].model.pmx = false;
        d.output.surfaces = vec![(0, SurfaceOptions {
            width: 0.65, width_px: 2., line_color: Some(0x28c5d3), ..Default::default()
        })];
        let mut items = Vec::new();
        surface_omissions(&d, &mut items);
        assert!(items.is_empty());
        d.output.surfaces[0].1.fixed_width = true;
        surface_omissions(&d, &mut items);
        assert_eq!(items, ["モデル1のエッジ（2px固定 → 0.65倍）"]);
        d.scene.actors[0].model.pmx = true;
        items.clear();
        surface_omissions(&d, &mut items);
        assert_eq!(items, ["モデル1のエッジ（2px固定 → 0.65倍、指定色 → 材質色）"]);
        d.english_ui = true;
        d.output.surfaces[0].1.fixed_width = false;
        items.clear();
        surface_omissions(&d, &mut items);
        assert_eq!(items, ["Model 1 outlines (custom color → material color)"]);
        d.output.surfaces[0].1.line_color = None;
        items.clear();
        surface_omissions(&d, &mut items);
        assert!(items.is_empty());
    }

    #[test]
    fn pmm_outline_notice_groups_model_numbers_and_separates_other_overrides() {
        let mut d = Document::new(crate::test_scene::scene(), None);
        d.scene.actors.resize(3, d.scene.actors[0].clone());
        let off = SurfaceOptions { edges: false, ..Default::default() };
        d.output.surfaces = vec![
            (2, SurfaceOptions { textures: false, ..off }),
            (1, SurfaceOptions { all_edges: true, ..Default::default() }),
            (0, off),
        ];
        let mut items = Vec::new();
        surface_omissions(&d, &mut items);
        assert_eq!(items, [
            "モデル1、3のエッジ（輪郭なし → 材質ごと）", "モデル2のエッジ（全材質 → 材質ごと）",
            "PMM非対応の材質設定 1 件",
        ]);
        d.english_ui = true;
        items.clear();
        surface_omissions(&d, &mut items);
        assert_eq!(items, [
            "Models 1, 3 outlines (none → per material)", "Model 2 outlines (all → per material)",
            "Unsupported surface overrides (1)",
        ]);
    }

    #[test]
    fn pmm_omissions_only_describe_excluded_items_and_never_print_private_text() {
        let mut d = Document::new(crate::scene::blank(), None);
        d.english_ui = false;
        assert!(omissions(&d).is_empty());
        d.credits.insert(0, "private-author".into());
        d.markers.insert(0, "private-marker".into());
        d.credit_sheet = ["public".into(), "private-note".into(), "private.vmd\n\npose.vpd".into()];
        d.output.mattes = vec![(0, crate::export::MatteMode::Visible), (1, crate::export::MatteMode::None)];
        d.output.style.high_resolution_shadows = true;
        d.physics.seed = 42;
        d.physics.hz = 120;
        let items = omissions(&d);
        assert_eq!(items, [
            "モデル別クレジット 1 件", "公開クレジット 1 件", "非公開メモ 1 件",
            "モーションのファイル名 2 件", "モデル別マット 1 件", "マーカー 1 件",
            "物理のシード値", "物理の計算頻度", "高解像度セルフ影",
        ]);
        d.english_ui = true;
        let translated = omissions(&d).join(", ");
        assert!(translated.contains("Motion filenames (2)") && !translated.contains("private"));
    }

    #[test]
    fn pmm_reopens_local_media_and_rejects_shadowed_files_before_writing() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("m3we-media-{}", std::process::id()));
        fs::create_dir(&dir)?;
        let sub = dir.join("素材");
        fs::create_dir(&sub)?;
        let mut d = Document::new(crate::scene::blank(), None);
        let files = [sub.join("歌.wav"), sub.join("動画.avi"), sub.join("背景.png")];
        // The PMM reader resolves links only. Playback decodes the actual files.
        for file in &files {
            fs::write(file, b"pmm reference")?;
        }
        d.output.audio = Some(files[0].clone());
        d.output.plate = Some(files[1].clone());
        d.output.use_plate = true;
        d.output.plate_visible = true;
        d.output.plate_x = -90;
        d.output.plate_scale = 1.25;
        d.output.still_plate = Some(crate::export::PlateLayer {
            path: files[2].clone(), visible: false, x: 37, y: 53, scale: 0.75,
            opacity: 1., ..Default::default()
        });
        let pmm = dir.join("local.pmm");
        write(&d, &pmm)?;
        let (_, loaded) = crate::motion::open_pmm(&pmm)?;
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
        let j = loaded.job;
        assert_eq!(j.audio.unwrap().canonicalize()?, files[0].canonicalize()?);
        assert_eq!(j.plate.unwrap().canonicalize()?, files[1].canonicalize()?);
        assert_eq!((j.plate_x, j.plate_scale, j.plate_visible), (-90, 1.25, true));
        let still = j.still_plate.unwrap();
        assert_eq!(still.path.canonicalize()?, files[2].canonicalize()?);
        assert_eq!((still.x, still.y, still.scale, still.visible), (37, 53, 0.75, false));

        let other = dir.join("別の保存先");
        fs::create_dir(&other)?;
        let rejected = other.join("conflict.pmm");
        assert!(write(&d, &rejected).unwrap_err().to_string().contains("WAV"));
        assert!(!rejected.exists());
        let duplicate = other.join("歌.wav");
        fs::write(&duplicate, b"different file")?;
        assert!(write(&d, &rejected).unwrap_err().to_string().contains("同名"));
        assert!(!rejected.exists());
        fs::remove_file(duplicate)?;
        for file in files {
            fs::remove_file(file)?;
        }
        fs::remove_file(pmm)?;
        fs::remove_dir(other)?;
        fs::remove_dir(sub)?;
        fs::remove_dir(dir)?;
        Ok(())
    }
    #[test]
    fn draw_order_keeps_parent_slot_numbers() -> Result<()> {
        let slots = [Some(0), None, Some(1), None];
        let r = ranks(&slots, &[3, 2, 0, 1], &[0, 2])?;
        assert_eq!(r.models, vec![(2, 1), (1, 2)]);
        assert_eq!(r.accessories, vec![1, 0]);
        assert_eq!(r.before, 1);
        assert!(ranks(&slots, &[0, 1, 2, 3], &[]).is_err());
        Ok(())
    }
    #[test]
    fn pmm_editing_mode_does_not_depend_on_timeline_length() -> Result<()> {
        let mut scene = crate::scene::blank();
        scene.end = 1;
        let mut d = Document::new(scene, None);
        assert_eq!(d.pmm_view.editing_mode, 2);
        let legacy: View = serde_json::from_value(serde_json::json!({"display_offset": 0}))?;
        assert_eq!(legacy.export_editing_mode(), 2);
        let path = std::env::temp_dir().join("mode.pmm");
        for mode in [2, 0, 1, 3, 4, u32::MAX] {
            d.pmm_view = serde_json::from_value(serde_json::json!({
                "camera": false, "display_offset": mode
            }))?;
            assert_eq!(serde_json::to_value(&d.pmm_view)?["display_offset"], mode);
            let bytes = encode_project(&d)?;
            let (_, settings) = crate::motion::decode_pmm(&path, &bytes, &Default::default(), None)?;
            assert_eq!(settings.pmm_view.editing_mode, if mode <= 4 { mode } else { 2 });
            assert_eq!(settings.pmm_view.display_end, 1);
        }
        Ok(())
    }

    #[test]
    fn camera_light_shadow_new_file_roundtrip() -> Result<()> {
        let mut s = crate::scene::blank();
        let first = CameraKey {
            frame: 14,
            distance: -40.,
            fov: 27.,
            perspective: true,
            curves: [LINE; 6],
            ..Default::default()
        };
        s.camera = vec![
            first.clone(),
            CameraKey {
                frame: 27,
                distance: -35.,
                ..first
            },
        ];
        s.lights = vec![LightKey {
            frame: 47,
            direction: Vec3::NEG_Y,
            color: Vec3::ONE,
        }];
        s.shadows = vec![ShadowKey {
            frame: 55,
            mode: 2,
            distance: 0.013,
        }];
        let mut d = Document::new(s, None);
        d.frame = 20;
        d.output.style.ground = false;
        d.output.style.ground_brightness = 1.25;
        d.output.style.ground_opacity = 1.;
        d.output.background = [0; 3];
        d.pmm_view = View {
            info: false,
            axes: true,
            panel_width: 250,
            move_cursor: false,
            play_from_cursor: false,
            camera: Some(true),
            panes: [false, true, true, false, true, false],
            ..Default::default()
        };
        d.physics.floor = false;
        d.physics.gravity.push(GravityKey {
            frame: 21,
            acceleration: 10.2,
            direction: Vec3::NEG_Y,
            noise: false,
            noise_strength: 2.,
        });
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos();
        let target =
            std::env::temp_dir().join(format!("m3we-camera-{}-{stamp}.pmm", std::process::id()));
        write(&d, &target)?;
        assert!(write(&d, &target).is_err());
        let expected_digest = origin::digest(&fs::read(&target)?)?;
        // Windows can return a short (8.3) TEMP path. Compare the resolved
        // files while both paths still exist, including on a symlinked TEMP.
        let read = crate::motion::open_pmm(&target);
        let paths = read.as_ref().ok().and_then(|(_, settings)| {
            settings.pmm_view.origin.as_ref().map(|entry|
                (entry.file_name.canonicalize(), target.canonicalize()))
        });
        fs::remove_file(&target)?;
        let (got, mut settings) = read?;
        let origin = settings.pmm_view.origin.take().unwrap();
        let (loaded, expected) = paths.unwrap();
        assert_eq!(loaded?, expected?);
        let identity = serde_json::to_value(origin)?;
        assert_eq!(identity["Digest"], expected_digest);
        assert_eq!(identity["Actors"], serde_json::json!([]));
        assert!(!settings.job.style.ground);
        assert_eq!(settings.job.style.ground_brightness, 1.25);
        assert_eq!(settings.job.style.ground_opacity, 1.);
        assert_eq!(settings.job.background, [0; 3]);
        assert_eq!(
            settings.pmm_view,
            View {
                display_end: d.scene.end,
                ..d.pmm_view.clone()
            }
        );
        assert!(!settings.job.physics.floor);
        assert_eq!(
            got.camera.iter().map(|k| k.frame).collect::<Vec<_>>(),
            [0, 14, 27]
        );
        assert_eq!(got.camera[2].distance, -35.);
        assert!(got.camera.iter().all(|key| key.mmd_ortho));
        assert_eq!(got.shadows[1].mode, 2);
        assert_eq!(got.shadows[1].frame, 55);
        assert_eq!(got.lights[1].frame, 47);
        assert_eq!(got.end, d.scene.end);
        assert_eq!(d.scene.camera[0].frame, 14);
        Ok(())
    }
}
