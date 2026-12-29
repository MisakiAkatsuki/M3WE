//! MMD motion interchange. Paths in a PMM refer to local assets, never to
//! the drive, user profile or network share on the machine that authored it.
use anyhow::{Context, Result, bail, ensure};
use encoding_rs::SHIFT_JIS;
use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

const MAX_KEYS: usize = 1_500_000;
const MAX_BYTES: u64 = 256 * 1024 * 1024;

#[path = "motion_tracks.rs"]
mod motion_tracks;
pub use motion_tracks::TrackMap;

fn read_file(path: &Path) -> Result<Vec<u8>> {
    read_limited(path, MAX_BYTES)
}

fn read_limited(path: &Path, max: u64) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    File::open(path)
        .with_context(|| path.display().to_string())?
        .take(max + 1)
        .read_to_end(&mut data)?;
    ensure!(data.len() as u64 <= max, "ファイルが大きすぎます");
    Ok(data)
}

struct Input<'a>(&'a [u8]);

impl<'a> Input<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        ensure!(n <= self.0.len(), "ファイルが途中で切れています");
        let (value, rest) = self.0.split_at(n);
        self.0 = rest;
        Ok(value)
    }

    fn bytes<const N: usize>(&mut self) -> Result<[u8; N]> {
        Ok(self.take(N)?.try_into()?)
    }

    fn byte(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn int(&mut self) -> Result<i32> {
        Ok(i32::from_le_bytes(self.bytes()?))
    }
    fn uint(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.bytes()?))
    }
    fn number(&mut self) -> Result<f32> {
        let n = f32::from_le_bytes(self.bytes()?);
        ensure!(n.is_finite(), "無効な数値です");
        Ok(n)
    }

    fn count(&mut self, width: usize, limit: usize) -> Result<usize> {
        let n = self.uint()? as usize;
        ensure!(
            n <= limit && n <= self.0.len() / width,
            "データ件数が不正です ({n})"
        );
        Ok(n)
    }

    fn field(&mut self, length: usize) -> Result<String> {
        let data = self
            .take(length)?
            .split(|&x| x == 0)
            .next()
            .unwrap_or_default();
        let (s, invalid) = SHIFT_JIS.decode_without_bom_handling(data);
        ensure!(!invalid, "Shift_JIS の文字列を読み取れません");
        Ok(s.into_owned())
    }

    fn label(&mut self) -> Result<String> {
        let n = self.byte()?;
        self.field(n as usize)
    }

    fn names(&mut self, model: Vec<(&str, &str)>) -> Result<Vec<String>> {
        let n = self.count(1, 65535)?;
        // MMD shortens names at byte 19, sometimes halfway through a
        // two-byte CP932 character. Only restore complete model names if
        // every raw entry matches the referenced model in the same order.
        let mut fields = Vec::with_capacity(n);
        for _ in 0..n {
            let length = self.byte()? as usize;
            fields.push(self.take(length)?);
        }
        if n == model.len()
            && model.iter().zip(&fields).all(|((name, _), raw)| {
                let (encoded, _, bad) = SHIFT_JIS.encode(name);
                !bad && &encoded[..encoded.len().min(19)] == *raw
            })
        {
            return Ok(model.into_iter().map(|(_, key)| key.to_owned()).collect());
        }
        fields
            .into_iter()
            .map(|raw| Input(raw).field(raw.len()))
            .collect()
    }
}

pub(crate) const PMM_VIDEO: &[&str] = &["avi", "mp4", "m4v", "mov", "wmv", "mkv"];
pub(crate) const PMM_IMAGE: &[&str] = &["jpeg", "jpg", "bmp", "png", "tga", "tiff", "tif"];

pub(crate) fn missing_pmm_assets(file: &Path) -> Result<Vec<PathBuf>> {
    let bytes = read_file(file)?;
    let root = file.parent().context("PMM の親フォルダーがありません")?;
    let mut missing = Vec::new();
    for (field, allowed) in crate::pmm_out::asset_fields(&bytes)? {
        let raw = Input(field).field(256)?;
        if !raw.trim().is_empty() && matches!(crate::relink::pmm_asset(root, &raw, allowed), Ok(None)) {
            missing.push(raw.into());
        }
    }
    Ok(missing)
}

use crate::model::{self, Model};
use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone)]
pub struct Scene {
    pub rig: crate::rig::Rig,
    pub actors: Vec<Actor>,
    pub draw_order: Vec<usize>,
    pub calculation_order: Vec<usize>,
    pub camera: Vec<CameraKey>,
    pub lights: Vec<LightKey>,
    pub wind: Vec<crate::physics::WindKey>,
    pub shadows: Vec<ShadowKey>,
    pub end: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone)]
pub struct Actor {
    pub model: Model,
    pub motion: Motion,
    pub accessory: Vec<AccessoryKey>,
}

#[derive(Clone, Default, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Motion {
    #[serde(skip)]
    pub(crate) phrases: std::sync::Arc<Vec<crate::lip::Layer>>,
    #[serde(skip)]
    pub(crate) overlays: std::sync::Arc<crate::clips::layers::Playback>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub corrections: Vec<crate::corrections::Layer>,
    pub name: String,
    /// Persistent scene-wide visibility. Individual switch keys are kept
    /// intact so turning a model back on restores its authored animation.
    pub hidden_all:bool,
    pub bones: TrackMap<BoneKey>,
    pub faces: TrackMap<FaceKey>,
    pub camera: Vec<CameraKey>,
    pub lights: Vec<LightKey>,
    pub switches: Vec<SwitchKey>,
    pub shadows: Vec<ShadowKey>,
    pub physics_off: BTreeMap<String, Vec<u32>>,
}

#[derive(Clone, Default, Debug, Serialize, Deserialize, PartialEq)]
pub struct BoneKey {
    pub frame: u32,
    pub pos: Vec3,
    pub rot: Quat,
    pub curves: [[u8; 4]; 4],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) vmd_layout: Option<VmdLayout>,
}

/// Store the encoding with the key so retiming, clipboard and undo keep it.
/// Ordinary VMD rows are reconstructible from the four editable curves.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) enum VmdLayout {
    PhysicsFlag,
    Original(std::sync::Arc<[[u8; 16]; 4]>),
}

#[derive(Clone, Default, Debug, Serialize, Deserialize, PartialEq)]
pub struct FaceKey {
    pub frame: u32,
    pub value: f32,
}

#[derive(Clone, Default, Debug, Serialize, Deserialize, PartialEq)]
pub struct CameraKey {
    #[serde(default)]
    pub parent: Option<(usize, usize)>,
    #[serde(default)]
    pub mount: CameraMount,
    pub frame: u32,
    pub target: Vec3,
    pub rotation: Vec3,
    pub distance: f32,
    pub fov: f32,
    pub perspective: bool,
    /// PMM/VMD use the camera distance as the visible width. A missing flag
    /// in an existing project keeps its original field-of-view based scale.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mmd_ortho: bool,
    pub curves: [[u8; 4]; 6],
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CameraMount {
    pub orient: bool,
    pub offset: Vec3,
    pub basis: Quat,
}
impl Default for CameraMount {
    fn default() -> Self {
        Self {
            orient: true,
            offset: Vec3::ZERO,
            basis: Quat::IDENTITY,
        }
    }
}

#[derive(Clone, Default, Debug, Serialize, Deserialize, PartialEq)]
pub struct LightKey {
    pub frame: u32,
    pub color: Vec3,
    pub direction: Vec3,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct AccessoryKey {
    pub frame: u32,
    pub pos: Vec3,
    pub rotation: Vec3,
    #[serde(default = "accessory_linear", skip_serializing_if = "accessory_is_linear")]
    pub curves: [[u8; 4]; 4],
    pub scale: f32,
    pub opacity: f32,
    #[serde(default)]
    pub hidden:bool,
    pub parent: Option<(usize, usize)>,
    /// The end of the preceding segment in its own parent's coordinates.
    /// At the cut itself pos/rotation are already in the new parent's space.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub incoming: Option<(Vec3, Vec3)>,
    #[serde(default)]
    pub shadow: bool,
}

fn accessory_linear() -> [[u8; 4]; 4] {
    [crate::scene::LINE; 4]
}
fn accessory_is_linear(curves: &[[u8; 4]; 4]) -> bool {
    *curves == accessory_linear()
}
impl Default for AccessoryKey {
    fn default() -> Self {
        Self {
            frame: 0,
            pos: Vec3::ZERO,
            rotation: Vec3::ZERO,
            curves: accessory_linear(),
            incoming: None,
            scale: 0.,
            opacity: 0.,
            hidden: false,
            parent: None,
            shadow: false,
        }
    }
}

#[derive(Clone, Default, Debug, Serialize, Deserialize, PartialEq)]
pub struct SwitchKey {
    #[serde(default)]
    pub parent_only:bool,
    /// None inherits prior assignments. Some(empty) explicitly releases all.
    #[serde(default)]
    pub parents: Option<BTreeMap<i32, ParentLink>>,
    pub frame: u32,
    pub visible: bool,
    pub ik: BTreeMap<String, bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ParentLink {
    pub parent: Option<(usize, usize)>,
    pub ground: bool,
    pub offset: Vec3,
    pub basis: Quat,
}

#[derive(Clone, Default, Debug, Serialize, Deserialize, PartialEq)]
pub struct ShadowKey {
    pub frame: u32,
    pub mode: u8,
    pub distance: f32,
}

// A valid f32 rotation can alternate between two representations when it is
// normalized on every load and save. Preserve its exact components when its
// length is within the roundoff of a unit quaternion. Callers validate input.
pub(crate) fn unit_rotation(q: Quat) -> Quat {
    if (q.length_squared() - 1.).abs() <= 4. * f32::EPSILON {
        q
    } else {
        q.normalize()
    }
}

impl Input<'_> {
    fn xyz(&mut self) -> Result<Vec3> {
        Ok(Vec3::new(self.number()?, self.number()?, self.number()?))
    }

    fn rotation(&mut self) -> Result<Quat> {
        let q = Quat::from_xyzw(
            self.number()?,
            self.number()?,
            self.number()?,
            self.number()?,
        );
        if q.length_squared() < 1e-14 {
            return Ok(Quat::IDENTITY);
        }
        ensure!(q.length_squared().is_finite(), "回転の値が大きすぎます");
        Ok(unit_rotation(q))
    }

    fn curves<const N: usize>(&mut self) -> Result<[[u8; 4]; N]> {
        let mut curves = [[0; 4]; N];
        for c in &mut curves {
            *c = self.bytes::<4>()?.map(|v| v.min(127));
        }
        Ok(curves)
    }

    fn frame(&mut self) -> Result<u32> {
        let t = self.uint()?;
        ensure!(t <= 1_000_000, "フレーム番号が範囲外です ({t})");
        Ok(t)
    }

    // Initial records are positional. Further records carry sparse IDs and
    // can occur in any physical order. Removing consumed IDs rejects cycles.
    fn channels(
        &mut self,
        count: usize,
        stride: usize,
        budget: &mut usize,
        mut visit: impl FnMut(usize, u32, &mut Input<'_>) -> Result<()>,
    ) -> Result<()> {
        self.channels_indexed(count, stride, budget, |channel, frame, _, record| {
            visit(channel, frame, record)
        })
    }
    fn channels_indexed(
        &mut self,
        count: usize,
        stride: usize,
        budget: &mut usize,
        mut visit: impl FnMut(usize, u32, u32, &mut Input<'_>) -> Result<()>,
    ) -> Result<()> {
        ensure!(count <= *budget, "PMM のキーが多すぎます");
        let heads = self.take(count * stride)?;
        let n = self.count(stride + 4, *budget - count)?;
        *budget -= count + n;
        let mut extra = HashMap::with_capacity(n);
        for _ in 0..n {
            let id = self.uint()?;
            ensure!(
                id >= count as u32 && extra.insert(id, self.take(stride)?).is_none(),
                "PMM のキー番号が重複しています"
            );
        }
        for (channel, head) in heads.chunks_exact(stride).enumerate() {
            let mut record = Input(head);
            let mut id = channel as u32;
            let mut previous = None;
            loop {
                let t = record.frame()?;
                let back = record.uint()?;
                let next = record.uint()?;
                if let Some((last, time)) = previous {
                    ensure!(last == back && time < t, "PMM のキー順が不正です");
                }
                visit(channel, t, id, &mut record)?;
                ensure!(record.0.is_empty(), "PMM レコード長が一致しません");
                if next == 0 {
                    break;
                }
                previous = Some((id, t));
                id = next;
                record = Input(
                    extra
                        .remove(&next)
                        .context("PMM のキー参照に欠落または循環があります")?,
                );
            }
        }
        ensure!(extra.is_empty(), "PMM に未接続のキーがあります");
        Ok(())
    }
}

// A PMM numbers models from 1 and accessories from 0. Never reorder actors:
// camera mounts, parent links, material overrides and mattes refer to IDs.
#[derive(Default)]
struct PmmOrder {
    draw: Vec<u8>,
    calculation: Vec<u8>,
    model_switches: Vec<bool>,
    accessories: Vec<u8>,
    before_models: i32,
}
impl PmmOrder {
    fn resolve(self, warnings: &mut Vec<String>) -> (Vec<usize>, Vec<usize>) {
        fn ranks(values: &[u8], first: usize) -> Option<Vec<usize>> {
            let mut ids: Vec<_> = (0..values.len()).collect();
            ids.sort_unstable_by_key(|&i| values[i]);
            ids.iter()
                .enumerate()
                .all(|(j, &i)| values[i] as usize == first + j)
                .then_some(ids)
        }
        let natural = |order: Vec<usize>| {
            if order.iter().copied().eq(0..order.len()) {
                vec![]
            } else {
                order
            }
        };
        let calculation = match ranks(&self.calculation, 1) {
            Some(order) => natural(order),
            None => {
                warnings.push("PMM の計算順の番号が不正なため、モデルを読み込み順に計算します".into());
                vec![]
            }
        };
        let (Some(models), Some(accessories)) = (ranks(&self.draw, 1), ranks(&self.accessories, 0))
        else {
            warnings.push("PMM の描画順の番号が不正なため、読み込み順に描画します".into());
            return (vec![], calculation);
        };
        let at = (self.before_models.max(0) as usize).min(accessories.len());
        if at as i32 != self.before_models {
            warnings.push(format!(
                "PMM でモデルより先に描画するアクセサリの数が範囲外のため、{} から {at} に調整しました",
                self.before_models
            ));
        }
        let count = models.len();
        let mut draw = Vec::with_capacity(count + accessories.len());
        draw.extend(accessories[..at].iter().map(|&i| i + count));
        draw.extend(models);
        draw.extend(accessories[at..].iter().map(|&i| i + count));
        (natural(draw), calculation)
    }
}

fn pmm_actor(
    r: &mut Input<'_>,
    root: &Path,
    session: &mut crate::relink::Session<'_>,
    slot: usize,
    v1: bool,
    budget: &mut usize,
    end: &mut u32,
    order: &mut PmmOrder,
    view:&mut crate::pmm_out::View,
) -> Result<(Actor, crate::render::SurfaceOptions)> {
    let title = if v1 {
        r.field(20)?
    } else {
        let jp = r.label()?;
        r.label()?;
        jp
    };
    let reference = r.field(256)?;
    let (file, selected) = session.resolve(root, slot, &title, &reference, &["pmd", "pmx"])?;
    let model = model::load(&file).with_context(|| format!("モデル {title}"))?;
    if selected {
        crate::relink::verify_kind(&file, &model, false)?;
        if v1 {
            ensure!(!model.pmx, "PMM 0001 には元の PMD を指定してください");
            session.notices.push(format!(
                "「{title}」は PMM 0001 のため元のボーン名を照合できません。動作を確認してください"
            ));
        }
    }
    let (bones, faces, controls, children): (Vec<String>, Vec<String>, Vec<usize>, Vec<i32>) = if v1
    {
        // V1 indexes every PMD morph, including the non-animatable base.
        let b = model.bones.iter().map(|x| x.name.clone()).collect();
        let mut f: Vec<_> = model.morphs.iter().map(|x| x.name.clone()).collect();
        if model.has_base {
            f.insert(0, String::new());
        }
        // Here the bit set is indexed by bone order, not PMD solver order.
        let mut controls: Vec<_> = model.iks.iter().map(|x| x.target).collect();
        controls.sort_unstable();
        (b, f, controls, vec![])
    } else {
        r.byte()?;
        let b = r.names(
            model
                .bones
                .iter()
                .enumerate()
                .map(|(i, b)| (model.bone_source(i), b.name.as_str()))
                .collect(),
        )?;
        // Match PMD name tables with and without their reference shape. The
        // full table must match before restoring truncated or duplicate names.
        let include_base = r.0.first_chunk::<4>().is_some_and(|count| {
            u32::from_le_bytes(*count) as usize == model.morphs.len() + 1
        });
        let f = r.names(
            model
                .pmm_base
                .as_deref()
                .filter(|_| include_base)
                .into_iter()
                .map(|base| (base, base))
                .chain(
                    model
                        .morphs
                        .iter()
                        .enumerate()
                        .map(|(i, m)| (model.face_source(i), m.name.as_str())),
                )
                .collect(),
        )?;
        let n = r.count(4, 65535)?;
        let controls = (0..n)
            .map(|_| Ok(r.uint()? as usize))
            .collect::<Result<_>>()?;
        let parents = r.count(4, 65535)?;
        let children = (0..parents).map(|_| r.int()).collect::<Result<Vec<_>>>()?;
        (b, f, controls, children)
    };
    if selected && !v1 {
        crate::relink::verify_pmm(&model, &bones, &faces, &controls)?;
    }
    ensure!(
        controls.iter().all(|&i| i < bones.len()),
        "IK の参照先が不正です"
    );
    order.draw.push(r.byte()?);
    r.byte()?;
    let mut selection=[0;5];
    for item in &mut selection{*item=r.uint()?;}
    let rows = r.byte()? as usize;
    let expanded=r.take(rows)?.iter().map(|&v|v!=0).collect();
    let scroll=r.uint()?;
    let duration=r.frame()?;
    *end = (*end).max(duration);
    view.models.push(crate::pmm_out::ModelUi{selection,expanded,scroll,duration});
    let mut motion = Motion {
        name: title,
        ..Default::default()
    };
    r.channels(
        bones.len(),
        if v1 { 57 } else { 58 },
        budget,
        |i, frame, k| {
            let key = BoneKey {
                frame,
                curves: k.curves()?,
                pos: k.xyz()?,
                rot: k.rotation()?,
                ..Default::default()
            };
            k.byte()?;
            if !v1 && k.byte()? != 0 {
                motion
                    .physics_off
                    .entry(bones[i].clone())
                    .or_default()
                    .push(frame);
            }
            motion.bones.entry(bones[i].clone()).or_default().push(key);
            Ok(())
        },
    )
    .context("ボーン")?;
    let pmd_base = model.has_base
        && faces.len() == model.morphs.len() + 1
        && faces.first().is_some_and(|name| {
            name.is_empty() || model.pmm_base.as_deref() == Some(name.as_str())
        });
    r.channels(faces.len(), 17, budget, |i, frame, k| {
        let value = k.number()?;
        k.byte()?;
        if pmd_base && i == 0 {
            *end = (*end).max(frame);
            return Ok(());
        }
        if !faces[i].is_empty() {
            motion
                .faces
                .entry(faces[i].clone())
                .or_default()
                .push(FaceKey { frame, value });
        }
        Ok(())
    })
    .context("表情")?;
    let mut ik_budget = *budget;
    let links = children.len();
    let mut linked = 0usize;
    r.channels(1, 14 + controls.len() + 8 * links, budget, |_, frame, k| {
        ik_budget = ik_budget
            .checked_sub(controls.len())
            .context("IK キーが多すぎます")?;
        let visible = k.byte()? != 0;
        let mut ik = BTreeMap::new();
        for &bone in &controls {
            ik.insert(bones[bone].clone(), k.byte()? != 0);
        }
        let mut parents = BTreeMap::new();
        for &child in &children {
            let id = k.int()?;
            let bone = k.int()?;
            if id == -1 || child < -1 {
                continue;
            }
            if child >= 0
                && !model
                    .bones
                    .get(child as usize)
                    .is_some_and(|b| bones.get(child as usize) == Some(&b.name))
            {
                continue;
            }
            ensure!(
                parents.len() < 4096 && linked < 1_000_000,
                "外部親の登録が多すぎます"
            );
            let link = match id {
                -2 => ParentLink {
                    ground: true,
                    ..Default::default()
                },
                0..=255 if bone >= 0 => ParentLink {
                    parent: Some((id as usize, bone as usize)),
                    ..Default::default()
                },
                _ => continue,
            };
            parents.insert(child, link);
            linked += 1;
        }
        k.byte()?;
        motion.switches.push(SwitchKey {
            frame,
            visible,
            ik,
            parent_only:false,
            parents: (links != 0).then_some(parents),
        });
        Ok(())
    })
    .context("表示・IK")?;
    *budget = budget
        .checked_sub(motion.switches.len() * controls.len() + linked)
        .context("IK キーが多すぎます")?;
    r.take(bones.len() * if v1 { 34 } else { 31 })?;
    r.take(4 * faces.len() + controls.len() + 16 * links)?;
    let mut surface = crate::render::SurfaceOptions::for_actor(false);
    if !v1 {
        surface.additive = r.byte()? != 0;
        surface.width = r.number()?.clamp(0., 100.);
        order.model_switches.push(r.byte()? != 0);
        order.calculation.push(r.byte()?);
    } else {
        order.calculation.push(order.draw.len() as u8);
    }
    Ok((
        Actor {
            model,
            motion,
            accessory: vec![],
        },
        surface,
    ))
}

fn accessory_path(
    root: &Path,
    raw: &str,
    session: &mut crate::relink::Session<'_>,
    slot: usize,
    name: &str,
) -> Result<(PathBuf, bool, Option<String>)> {
    let (path, selected) = session.resolve(root, slot, name, raw, &["vac", "x"])?;
    if path
        .extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("vac"))
    {
        // VAC line 2 names the mesh. PMM already carries the transform.
        let mut bytes = Vec::new();
        File::open(&path)?.take(16384).read_to_end(&mut bytes)?;
        let (text, _) = SHIFT_JIS.decode_without_bom_handling(&bytes);
        let mesh = text.lines().nth(1).context("VAC の参照先がありません")?;
        let (mesh, replaced) = session.resolve(
            path.parent().context("VAC の親がありません")?,
            slot,
            name,
            mesh.trim(),
            &["x"],
        )?;
        let placement = path.file_name().filter(|_| !replaced)
            .map(|file| file.to_string_lossy().into_owned());
        return Ok((mesh, selected || replaced, placement));
    }
    Ok((path, selected, None))
}

pub fn load_pmm(path: &Path) -> Result<Scene> {
    open_pmm(path).map(|v| v.0)
}
pub fn open_pmm(path: &Path) -> Result<(Scene, crate::project::Settings)> {
    open_pmm_with(path, &crate::relink::Choices::default())
}
pub(crate) fn open_pmm_with(
    path: &Path,
    choices: &crate::relink::Choices,
) -> Result<(Scene, crate::project::Settings)> {
    let file = crate::project::local(path, false)?.canonicalize()?;
    let bytes = read_file(&file)?;
    let (scene, mut settings) = decode_pmm(&file, &bytes, choices, None)?;
    settings.job.resolve_toon(Some(&file), &scene.actors);
    Ok((scene, settings))
}

// Duplicate export parses the exact bytes whose hash was verified. Do not
// reopen the PMM or reconnect background files skipped on the first import.
pub(crate) fn decode_pmm(
    file: &Path, bytes: &[u8], choices: &crate::relink::Choices, imported: Option<[bool; 3]>,
) -> Result<(Scene, crate::project::Settings)> {
    let mut settings = crate::project::Settings::default();
    let mut session = crate::relink::Session {
        source: file,
        choices,
        notices: vec![],
        selected_slots: Default::default(),
    };
    let root = file.parent().context("PMM の親フォルダーがありません")?;
    let mut r = Input(bytes);
    let v1 = match r.field(30)?.as_str() {
        "Polygon Movie maker 0001" => true,
        "Polygon Movie maker 0002" => false,
        _ => bail!("未対応の PMM 形式です"),
    };
    if v1 {
        settings.warnings.push("PMM 0001 は元モデルのボーン・表情順で読み込みました。PMM の保存先は新規の 0002 ファイルになります".into());
    }
    let (width, height) = (r.uint()?, r.uint()?);
    ensure!(
        (1..=8192).contains(&width) && (1..=8192).contains(&height),
        "PMM の画像サイズが不正です"
    );
    settings.pmm_view.panel_width = r.uint()?.clamp(100, 8192);
    r.take(4)?; // current field of view
    settings.pmm_view.camera=Some(r.byte()?!=0);
    for pane in settings.pmm_view.panes.iter_mut().take(if v1 {5} else {6}) {
        *pane=r.byte()?!=0;
    }
    settings.pmm_view.selected_model = r.byte()?;
    let count = r.byte()? as usize;
    if v1 {
        r.take(count * 20)?;
    }
    let mut actors = Vec::new();
    let mut order = PmmOrder::default();
    let mut slots = HashMap::new();
    let mut budget = MAX_KEYS;
    let mut end = 1;
    for i in 0..count {
        let id = r.byte()? as i32;
        ensure!(
            slots.insert(id, i).is_none(),
            "PMM のモデル番号が重複しています"
        );
        let (actor, surface) = pmm_actor(
            &mut r,
            root,
            &mut session,
            i,
            v1,
            &mut budget,
            &mut end,
            &mut order,
            &mut settings.pmm_view,
        )
        .with_context(|| format!("PMM モデル {}", i + 1))?;
        actors.push(actor);
        if surface != crate::render::SurfaceOptions::for_actor(false) {
            settings.job.surfaces.push((i, surface));
        }
    }
    // PMM uses file-local model IDs. Resolve them only after all model
    // records are known, including links to models loaded later.
    let sizes: Vec<_> = actors.iter().map(|a| a.model.bones.len()).collect();
    let resolve = |owner: i32, bone: usize| {
        slots
            .get(&owner)
            .copied()
            .filter(|&i| bone < sizes[i])
            .map(|i| (i, bone))
    };
    for (i, a) in actors.iter_mut().enumerate() {
        for key in &mut a.motion.switches {
            if let Some(links) = &mut key.parents {
                links.retain(|_, link| {
                    let Some((owner, bone)) = link.parent else {
                        return link.ground;
                    };
                    link.parent = resolve(owner as i32, bone).filter(|p| p.0 != i);
                    link.parent.is_some()
                });
            }
        }
    }
    let mut camera = Vec::new();
    let mut camera_ids = HashMap::new();
    let mut warned_camera_parent = false;
    r.channels_indexed(
        1,
        if v1 { 70 } else { 78 },
        &mut budget,
        |_, frame, id, k| {
            // Legacy projects keep parents in a separate table keyed by record
            // number. This is not necessarily the row's time or sorted index.
            if v1 {
                camera_ids.insert(id, camera.len());
            }
            let distance = k.number()?;
            let target = k.xyz()?;
            let rotation = k.xyz()?;
            let parent = if v1 {
                None
            } else {
                let id = k.int()?;
                let bone = k.int()?;
                let parent = resolve(id, bone as usize);
                if id != -1 && parent.is_none() {
                    ensure!(imported.is_none(),
                        "元の PMM の {frame} F のカメラの親を解決できません（モデル ID {id}、ボーン {bone}）。親を設定し直して新規 PMM に書き出してください");
                    if !warned_camera_parent {
                        settings.warnings.push(format!(
                            "{frame} F のカメラは親参照を解決できないため親なしで読み込みました"
                        ));
                        warned_camera_parent = true;
                    }
                }
                parent
            };
            let curves = k.curves()?;
            let perspective = k.byte()? == 0;
            let fov = k.uint()? as f32;
            k.byte()?;
            camera.push(CameraKey {
                parent,
                mount: Default::default(),
                frame,
                target,
                rotation,
                distance,
                fov,
                perspective,
                mmd_ortho: true,
                curves,
            });
            Ok(())
        },
    )
    .context("PMM カメラ")?;
    r.take(37)?;
    let mut lights = Vec::new();
    r.channels(1, 37, &mut budget, |_, frame, k| {
        lights.push(LightKey {
            frame,
            color: k.xyz()?,
            direction: k.xyz()?,
        });
        k.byte()?;
        Ok(())
    })
    .context("PMM 照明")?;
    r.take(24)?;
    settings.pmm_view.selected_accessory=r.byte()?;
    settings.pmm_view.accessory_scroll=r.uint()?;
    let accessories = r.byte()? as usize;
    r.take(100 * accessories)?;
    for i in 0..accessories {
        r.byte()?;
        let name = r.field(100)?;
        let raw = r.field(256)?;
        order.accessories.push(r.byte()?);
        let mut accessory = Vec::new();
        let mut warned_parent = false;
        r.channels(1, 51, &mut budget, |_, frame, k| {
            let flags = k.byte()?;
            let owner = k.int()?;
            let bone = k.uint()? as usize;
            let parent = slots
                .get(&owner)
                .copied()
                .filter(|&i| bone < actors[i].model.bones.len())
                .map(|i| (i, bone));
            if owner != -1 && parent.is_none() && !v1 {
                ensure!(imported.is_none(),
                    "元の PMM の {frame} F のアクセサリ「{name}」の親を解決できません（モデル ID {owner}、ボーン {bone}）。親を設定し直して新規 PMM に書き出してください");
                if !warned_parent {
                    settings.warnings.push(format!("{frame} F のアクセサリ「{name}」は親を解決できないため親なしで読み込みました"));
                    warned_parent = true;
                }
            }
            let pos = k.xyz()?;
            let rotation = k.xyz()?;
            let scale = k.number()?;
            let shadow = k.byte()? != 0;
            k.byte()?;
            let opacity = 100u8.saturating_sub(flags >> 1) as f32 / 100.0;
            accessory.push(AccessoryKey {
                hidden:flags&1==0,
                curves: accessory_linear(),
                incoming: None,
                frame,
                pos,
                rotation,
                scale,
                opacity,
                parent,
                shadow,
            });
            Ok(())
        })
        .with_context(|| format!("PMM アクセサリ {}", i + 1))?;
        r.take(38)?;
        if !v1 && r.byte()? != 0 {
            settings.job.surfaces.push((
                actors.len(),
                crate::render::SurfaceOptions {
                    additive: true,
                    ..crate::render::SurfaceOptions::for_actor(true)
                },
            ));
        }
        let (mesh, selected, placement) = accessory_path(root, &raw, &mut session, actors.len(), &name)
            .with_context(|| format!("アクセサリ {name}"))?;
        let mut model = model::load(&mesh).with_context(|| format!("アクセサリ {name}"))?;
        model.vac_source = placement;
        if selected {
            crate::relink::verify_kind(&mesh, &model, true)?;
            session.notices.push(format!(
                "「{name}」の元の形状は PMM から照合できません。配置を確認してください"
            ));
        }
        actors.push(Actor {
            model,
            accessory,
            motion: Motion {
                name,
                ..Default::default()
            },
        });
    }
    settings.frame = r.uint()?.min(1_000_000);
    r.take(4)?;
    settings.pmm_view.display_end=r.uint()?.min(1_000_000);
    settings.pmm_view.editing_mode = crate::pmm_out::editing_mode(r.uint()?);
    let follow_target = r.byte()?;
    settings.looped = Some(r.byte()? != 0);
    settings.pmm_view.move_cursor=r.byte()?!=0;
    settings.pmm_view.play_from_cursor=r.byte()?!=0;
    let start = r.int()?;
    // The optional playback end can be unset. It must never shorten the
    // scene below its model duration or the last authored key.
    let playback_end = r.int()?;
    if (1..=1_000_000).contains(&playback_end) {
        end = end.max(playback_end as u32);
    }
    for actor in &actors {
        end = end
            .max(actor.motion.last_frame())
            .max(actor.accessory.last().map_or(0, |k| k.frame));
    }
    end = end
        .max(camera.last().map_or(0, |k| k.frame))
        .max(lights.last().map_or(0, |k| k.frame));
    settings.job.plate_base = [width, height];
    let shadows = pmm_shadows(
        &mut r,
        v1,
        count,
        accessories,
        &mut budget,
        &session,
        &mut settings,
        &mut order,
        imported.unwrap_or([true; 3]),
    )?;
    if !v1 {
        settings.pmm_view.model_switches=std::mem::take(&mut order.model_switches);
    }
    let (draw_order, calculation_order) = order.resolve(&mut settings.warnings);
    // PMM uses a single RGB override for all PMD outlines. PMX materials
    // retain their own animated edge colors. The legacy tail is optional.
    if !r.0.is_empty() && (!v1 || r.byte()? != 0) {
        let mut channel = || r.int().map(|v| v.clamp(0, 255) as u32);
        let rgb = (channel()? << 16) | (channel()? << 8) | channel()?;
        if rgb != 0 {
            let surfaces = &mut settings.job.surfaces;
            for (i, actor) in actors[..count].iter().enumerate() {
                if actor.model.pmx {
                    continue;
                }
                if let Some((_, surface)) = surfaces.iter_mut().find(|(id, _)| *id == i) {
                    surface.line_color = Some(rgb);
                } else {
                    surfaces.push((
                        i,
                        crate::render::SurfaceOptions {
                            line_color: Some(rgb),
                            ..crate::render::SurfaceOptions::for_actor(false)
                        },
                    ));
                }
            }
        }
    }
    if v1 && !r.0.is_empty() && r.byte()? != 0 && r.byte()? != 0 {
        settings.job.background = [0; 3];
    }
    if !v1 && r.0.len() >= 80 {
        if r.byte()? != 0 {
            settings.job.background = [0; 3];
        }
        // Work-view pivot. The PMM model ID here uses the same slot
        // table as the camera keys, but this is not an authored mount.
        let owner = r.int()?;
        let bone = r.int()? as usize;
        let follow = match follow_target {
            1 => resolve(owner, 0).map(|(i, _)| (i, None)),
            2 => resolve(owner, bone).map(|(i, b)| (i, Some(b))),
            _ => None,
        };
        if follow_target != 0 && follow.is_none() {
            settings.warnings.push("編集視点の追従先を特定できません".into());
        }
        r.take(64)?;
        settings.follow = crate::camera_follow::State::from_import(r.byte()? != 0, follow);
        r.byte()?;
        settings.job.physics.floor = r.byte()? != 0;
        r.take(4)?;
        if !r.0.is_empty() && r.byte()? != 0 {
            settings.pmm_view.model_extension=vec![3;count];
            for _ in 0..count {
                let slot=r.byte()? as i32;
                let value=r.uint()?;
                if let Some(&i)=slots.get(&slot) {
                    settings.pmm_view.model_extension[i]=value;
                }
            }
        }
    }
    if v1 && !r.0.is_empty() && r.byte()? != 0 {
        let maximum = camera.len();
        let mut read_parent = |id, r: &mut Input<'_>| -> Result<()> {
            let slot = camera_ids
                .remove(&id)
                .context("PMM のカメラ親キーに重複または不明な番号があります")?;
            let model = r.int()?;
            camera[slot].parent = resolve(model, r.int()? as usize);
            if model != -1 && camera[slot].parent.is_none() {
                settings.warnings.push(format!(
                    "{} F のカメラは親参照を解決できないため親なしで読み込みました",
                    camera[slot].frame
                ));
            }
            Ok(())
        };
        read_parent(0, &mut r)?;
        let n = r.count(12, maximum)?;
        for _ in 0..n {
            read_parent(r.uint()?, &mut r)?;
        }
        r.take(8)?; // Camera parent in the unregistered editor state.
    }
    if v1 && r.0.len() == 69 && r.0[0] == 1 {
        // The optional v8 editor transform and floor block follows the
        // sparse camera-parent table, and is not an animation record.
        let mut optional = Input(r.0);
        optional.byte()?;
        let mut identity = true;
        for i in 0..16 {
            identity &= optional.number()? == if i % 5 == 0 { 1. } else { 0. };
        }
        let follow = optional.byte()?;
        let suppress = optional.byte()?;
        if follow <= 1 && suppress <= 1 && optional.byte()? == 1 {
            let floor = optional.byte()?;
            if floor <= 1 {
                settings.follow.edit = follow != 0;
                settings.job.physics.floor = floor != 0;
                if !identity || suppress != 0 {
                    settings.warnings.push(
                        "編集画面の追従姿勢は復元せず、カメラの登録キーを使用しました".into(),
                    );
                }
                r.take(69)?;
            }
        }
    }
    if v1 && !r.0.is_empty() {
        settings.warnings.push(format!(
            "PMM 0001 末尾の拡張データ {} バイトを読み飛ばしました",
            r.0.len()
        ));
    }
    end = end.max(shadows.last().map_or(0, |k| k.frame))
        .max(settings.job.physics.gravity.last().map_or(0, |k| k.frame))
        .max(settings.frame);
    if (0..=1_000_000).contains(&start) && (playback_end <= 0 || start <= playback_end) {
        // PMM can specify just an in point. Resolve its open end only after
        // all tracks, including gravity and shadow, have contributed their end.
        let start = start as u32;
        end = end.max(start);
        if (1..=1_000_000).contains(&playback_end) {
            settings.range = Some((start, playback_end as u32));
        } else if start > 0 {
            settings.range = Some((start, end));
        }
    } else {
        settings.warnings.push("再生範囲が不正なため全区間に設定しました".into());
    }
    if imported.is_none() && !v1 && actors.len() <= 256 && bytes.len() <= 192 * 1024 * 1024 {
        let mut identify = || -> Result<_> {
            use crate::pmm_out::origin::{Reference, digest};
            let mut selected = BTreeMap::new();
            for &slot in &session.selected_slots {
                let actor = actors.get(slot).context("再指定した素材が見つかりません")?;
                selected.insert(slot, digest(&read_file(&actor.model.path)?)?);
            }
            Reference::capture(file, bytes, &mut actors, &settings.job, &selected)
        };
        match identify() {
            Ok(origin) => settings.pmm_view.origin = Some(origin),
            Err(error) => settings.warnings.push(format!("元の PMM の照合情報を保存できません　{error}")),
        }
    }
    settings.warnings.extend(session.notices);
    Ok((
        Scene {
            rig: Default::default(),
            actors,
            draw_order,
            calculation_order,
            camera,
            lights,
            wind: vec![],
            shadows,
            end,
            width,
            height,
        },
        settings,
    ))
}

fn backdrop_transform(
    x: i32, y: i32, scale: f32, size: [u32; 2], kind: &str, warnings: &mut Vec<String>,
) -> (i32, i32, f32) {
    let scale = if (0.01..=100.).contains(&scale) {
        scale
    } else {
        warnings.push(format!("{kind}の倍率が範囲外のため100%に戻しました"));
        1.
    };
    if x.unsigned_abs() > size[0] * 10 || y.unsigned_abs() > size[1] * 10 {
        warnings.push(format!("{kind}の位置が範囲外のため中央に戻しました"));
        (0, 0, scale)
    } else {
        (x, y, scale)
    }
}

fn pmm_shadows(
    r: &mut Input<'_>,
    v1: bool,
    models: usize,
    accessories: usize,
    budget: &mut usize,
    session: &crate::relink::Session<'_>,
    settings: &mut crate::project::Settings,
    order: &mut PmmOrder,
    imported: [bool; 3],
) -> Result<Vec<ShadowKey>> {
    let mut keys = Vec::new();
    if r.0.is_empty() {
        return Ok(keys);
    }
    let job = &mut settings.job;
    let sound = r.byte()? != 0;
    let wav = r.field(256)?;
    if sound && imported[0] {
        job.audio = session.optional(&wav, &["wav"])?;
        if job.audio.is_none() {
            settings
                .warnings
                .push("WAV の参照先が見つかりません。タイムラインの音声トラックから読み込み直してください".into());
        }
    }
    fn plate(r: &mut Input<'_>) -> Result<(i32, i32, f32, String)> {
        Ok((
            r.int()?,
            r.int()?,
            f32::from_le_bytes(r.bytes()?),
            r.field(256)?,
        ))
    }
    let video = plate(r)?;
    let state = r.int()?;
    let image = plate(r)?;
    let show = r.byte()? != 0;
    for ((x, y, scale, path), active, ext, movie) in [
        (&video, state == 1, PMM_VIDEO, true),
        (&image, show, PMM_IMAGE, false),
    ] {
        // 64 and 65 denote unused movie records. Do not probe their paths.
        // A real record at state 0 keeps its media, transform and visibility.
        if !imported[if movie { 1 } else { 2 }] || (movie && !matches!(state, 0 | 1)) {
            continue;
        }
        let which = if movie { "背景動画" } else { "背景画像" };
        if path.trim().is_empty() {
            if active {
                settings.warnings.push(format!("{which}の参照先が空です"));
            }
            continue;
        }
        if let Some(file) = session.optional(path, ext)? {
            let (x, y, scale) = backdrop_transform(
                *x, *y, *scale, job.plate_base, which, &mut settings.warnings,
            );
            if job.plate.is_some() {
                job.still_plate = Some(crate::export::PlateLayer {
                    path: file,
                    x,
                    y,
                    scale,
                    opacity: 1.,
                    visible: active,
                    ..Default::default()
                });
                job.use_plate |= active;
                continue;
            }
            job.plate = Some(file);
            job.plate_visible = active;
            job.use_plate = active;
            job.plate_x = x;
            job.plate_y = y;
            job.plate_scale = scale;
        } else {
            settings.warnings.push(format!(
                "{which}の参照先が見つかりません。背景パネルで再指定してください"
            ));
        }
    }
    settings.pmm_view.info=r.byte()?!=0;
    settings.pmm_view.axes=r.byte()?!=0;
    job.style.ground = r.byte()? != 0;
    settings.preview_hz = Some(match r.number()? as i32 {
        60 => 60,
        1000 => 0,
        _ => 30,
    });
    job.style.screen_mode = match r.int()? {
        m @ 0..=3 => m,
        _ => 0,
    };
    order.before_models = r.int()?;
    job.style.ground_brightness = r.number()?.clamp(0., 2.);
    job.style.ground_opacity = 1.;
    if v1 {
        let flags = models + accessories + 6 + 4 * models + 1 + 22;
        let fixed = flags + 6;
        if r.0.len() != fixed && r.0.len() < fixed + models {
            settings.warnings.push(
                "この PMM 0001 の追加設定は合成・輪郭線・物理・セルフ影に反映されません".into(),
            );
            r.take(r.0.len())?;
            return Ok(keys);
        }
        // Late PMM 0001 stores the blend switches as a single block, in
        // model-then-accessory order. In 0002 they follow each object's keys.
        let additive = r.take(models + accessories)?;
        r.take(6)?;
        for (index, &blend) in additive.iter().enumerate() {
            let base = crate::render::SurfaceOptions::for_actor(index >= models);
            let mut surface = base;
            surface.additive = blend != 0;
            if index < models {
                surface.width = r.number()?.clamp(0., 100.);
            }
            if surface != base {
                job.surfaces.push((index, surface));
            }
        }
        job.style.ground_opacity = if r.byte()? != 0 { 0.5 } else { 1. };
        use crate::physics::Mode;
        let physics = &mut job.physics;
        physics.mode = match r.byte()? {
            1 => Mode::Always,
            2 => Mode::Playback,
            0 => Mode::Off,
            _ => {
                settings
                    .warnings
                    .push("PMM 0001 の不明な物理モードをオフにしました".into());
                Mode::Off
            }
        };
        physics.acceleration = r.number()?;
        physics.noise_strength = r.int()? as f32;
        physics.direction = r.xyz()?;
        physics.noise = r.byte()? != 0;
        *physics = physics.sanitized();
        let enabled = r.byte()? != 0;
        let mode = r.byte()?;
        let distance = r.number()?;
        let toggles=r.take(models.min(r.0.len()))?;
        if toggles.len()==models {
            settings.pmm_view.model_switches=toggles.iter().map(|&v|v!=0).collect();
        }
        if r.0.is_empty() || r.byte()? == 0 {
            if mode <= 2 {
                keys.push(ShadowKey {
                    frame: 0,
                    mode: if enabled { mode } else { 0 },
                    distance,
                });
            } else {
                settings
                    .warnings
                    .push("PMM 0001 のセルフ影方式が不明のため無効にしました".into());
            }
            return Ok(keys);
        }
    } else {
        use crate::physics::{GravityKey, Mode};
        job.style.ground_opacity = if r.byte()? != 0 { 0.5 } else { 1. };
        let p = &mut job.physics;
        p.mode = match r.byte()? {
            1 => Mode::Always,
            2 => Mode::Playback,
            3 => Mode::Trace,
            _ => Mode::Off,
        };
        p.acceleration = r.number()?;
        p.noise_strength = r.int()? as f32;
        p.direction = r.xyz()?;
        p.noise = r.byte()? != 0;
        r.channels(1, 34, budget, |_, frame, k| {
            let noise = k.byte()? != 0;
            let noise_strength = k.int()? as f32;
            p.gravity.push(GravityKey {
                frame,
                noise,
                noise_strength,
                acceleration: k.number()?,
                direction: k.xyz()?,
            });
            k.take(1)?;
            Ok(())
        })?;
        *p = p.sanitized();
        r.take(5)?;
    }
    r.channels(1, 18, budget, |_, frame, k| {
        let mode = k.byte()?;
        ensure!(!v1 || mode <= 2, "PMM 0001 のセルフ影キーが不正です");
        keys.push(ShadowKey {
            frame,
            mode,
            distance: k.number()?,
        });
        k.byte()?;
        Ok(())
    })
    .context("PMM セルフ影")?;
    Ok(keys)
}

impl Motion {
    pub fn last_frame(&self) -> u32 {
        self.bones
            .values()
            .flatten()
            .map(|x| x.frame)
            .chain(self.faces.values().flatten().map(|x| x.frame))
            .chain(self.camera.iter().map(|x| x.frame))
            .chain(self.lights.iter().map(|x| x.frame))
            .chain(self.shadows.iter().map(|x| x.frame))
            .chain(self.switches.iter().map(|x| x.frame))
            .max()
            .unwrap_or(0)
    }
}

fn bone_curves(bytes: &[u8; 64]) -> [[u8; 4]; 4] {
    // Each shifted block owns one curve. Some older writers emit only
    // the first one or two blocks, sharing bytes 2 and 3 with physics.
    let has_flag = matches!((bytes[2], bytes[3]), (0, 0) | (99, 15));
    std::array::from_fn(|lane| {
        let read = |base: usize| std::array::from_fn(|p| bytes[base + 4 * p].min(127));
        let curve = read(lane * 16);
        if lane == 0 || curve != [0; 4] {
            return curve;
        }
        let mut fallback = read(lane);
        if lane >= 2 && has_flag {
            fallback[0] = bytes[15 + lane].min(127);
        }
        fallback
    })
}

fn encode_bone_curves(curves: &[[u8; 4]; 4], off: bool, marked: bool) -> [u8; 64] {
    let mut data = [0; 64];
    for (i, byte) in data[..16].iter_mut().enumerate() {
        *byte = curves[i % 4][i / 4].min(127);
    }
    for row in 1..4 {
        data.copy_within(row..16, row * 16);
    }
    if off {
        data[2..4].copy_from_slice(&[99, 15]);
    } else if marked || data[2..4] == [99, 15] {
        // Don't let two ordinary control points turn physics off.
        data[2..4].fill(0);
    }
    data
}

impl VmdLayout {
    fn detect(data: &[u8; 64], curves: &[[u8; 4]; 4]) -> Option<Self> {
        let off = data[2..4] == [99, 15];
        let marked = off || data[2..4] == [0, 0];
        if *data == encode_bone_curves(curves, off, marked) {
            return marked.then_some(Self::PhysicsFlag);
        }
        let mut rows = [[0; 16]; 4];
        rows.as_flattened_mut().copy_from_slice(data);
        Some(Self::Original(std::sync::Arc::new(rows)))
    }
}

impl BoneKey {
    fn vmd_curves(&self, off: bool) -> [u8; 64] {
        let marked = match &self.vmd_layout {
            Some(VmdLayout::Original(rows)) => {
                let mut original = [0; 64];
                original.copy_from_slice(rows.as_flattened());
                let was_off = original[2..4] == [99, 15];
                if was_off == off && bone_curves(&original) == self.curves {
                    return original;
                }
                was_off || original[2..4] == [0, 0]
            }
            Some(VmdLayout::PhysicsFlag) => true,
            None => false,
        };
        encode_bone_curves(&self.curves, off, marked)
    }
}

#[path = "vmd_names.rs"]
mod vmd_names;
pub(crate) use vmd_names::{resolve_vmd_names,VmdNames};

pub fn load_vmd(path: &Path) -> Result<Motion> {
    Ok(load_vmd_details(path)?.motion)
}

pub(crate) struct LoadedVmd {
    pub motion: Motion,
    pub name_bytes: usize,
    pub duplicates: usize,
    /// VMD 0002 can contain vendor data after the complete display/IK section.
    /// Old headers still require an exact end to distinguish 10 and 15 bytes.
    pub trailing_bytes: usize,
}

pub(crate) fn load_vmd_details(path: &Path) -> Result<LoadedVmd> {
    decode_vmd(&read_file(path)?)
}

// V1 files exist with both field widths. Validate section boundaries first,
// without allocating keys or interpreting text from either candidate.
fn legacy_vmd_width(data: &[u8]) -> Result<usize> {
    fn fits(data: &[u8], name_bytes: usize) -> Option<()> {
        let mut r = Input(data.get(name_bytes..)?);
        let mut left = MAX_KEYS;
        for stride in [111, 23, 61, 28, 9] {
            let n = r.count(stride, left).ok()?;
            left -= n;
            r.take(n * stride).ok()?;
            // The first count is required. Subsequent sections are optional.
            if r.0.is_empty() {
                return Some(());
            }
        }
        let switches = r.count(9, left).ok()?;
        left -= switches;
        for _ in 0..switches {
            r.take(5).ok()?;
            let count = r.count(21, left).ok()?;
            left -= count;
            r.take(count * 21).ok()?;
        }
        r.0.is_empty().then_some(())
    }
    match (fits(data, 10), fits(data, 15)) {
        (Some(()), None) => Ok(10),
        (None, Some(())) => Ok(15),
        (Some(()), Some(())) => bail!("旧 VMD のモデル名欄が 10 バイトと 15 バイトの両方に一致します。読み込みを中止しました"),
        (None, None) => bail!("旧 VMD のキー件数とファイル末尾が一致しません"),
    }
}

// A VMD may be unsorted and contain several records for one frame.
// Stable sort and compact in place, retaining the last record in file order.
fn order_vmd_keys<T>(track: &mut Vec<T>, frame: impl Fn(&T) -> u32) -> usize {
    let count = track.len();
    track.sort_by_key(&frame);
    track.dedup_by(|later, earlier| {
        if frame(later) != frame(earlier) {
            return false;
        }
        std::mem::swap(later, earlier);
        true
    });
    count - track.len()
}

fn decode_vmd(bytes: &[u8]) -> Result<LoadedVmd> {
    let mut r = Input(bytes);
    let size = match r.field(30)?.as_str() {
        "Vocaloid Motion Data 0002" => 20,
        "Vocaloid Motion Data file" => legacy_vmd_width(r.0)?,
        _ => bail!("VMD のヘッダーが不正です"),
    };
    // A legacy writer may split a multibyte character at the end of the
    // descriptive label. Only the channel identifiers are used for binding.
    let label = r.take(size)?.split(|&b| b == 0).next().unwrap_or_default();
    let mut motion = Motion {
        name: SHIFT_JIS.decode_without_bom_handling(label).0.into_owned(),
        ..Default::default()
    };
    let mut budget = MAX_KEYS;
    let mut section = |r: &mut Input<'_>, width: usize| -> Result<usize> {
        if r.0.is_empty() {
            return Ok(0);
        }
        let n = r.count(width, budget)?;
        budget -= n;
        Ok(n)
    };
    ensure!(!r.0.is_empty(), "VMD にキーの件数がありません");
    let mut channels = vmd_names::Reader::<15>::new();
    let mut disabled = HashMap::<String, std::collections::HashSet<u32>>::new();
    let mut duplicates = 0;
    for _ in 0..section(&mut r, 111)? {
        let name = channels.name(&mut r)?;
        let frame = r.frame()?;
        let pos = r.xyz()?;
        let rot = r.rotation()?;
        let bytes = r.bytes::<64>()?;
        let curves = bone_curves(&bytes);
        if (bytes[2], bytes[3]) == (99, 15) {
            disabled.entry(name.clone()).or_default().insert(frame);
        } else if let Some(flags) = disabled.get_mut(&name) {
            flags.remove(&frame);
        }
        motion.bones.entry(name).or_default().push(BoneKey {
            frame,
            pos,
            rot,
            curves,
            vmd_layout: VmdLayout::detect(&bytes, &curves),
        });
    }
    for _ in 0..section(&mut r, 23)? {
        let name = channels.name(&mut r)?;
        motion.faces.entry(name).or_default().push(FaceKey {
            frame: r.frame()?,
            value: r.number()?,
        });
    }
    for _ in 0..section(&mut r, 61)? {
        let frame = r.frame()?;
        let distance = r.number()?;
        let target = r.xyz()?;
        let rotation = r.xyz()?;
        let curves = r.curves::<6>()?.map(|[a, b, c, d]| [a, c, b, d]);
        let fov = r.uint()? as f32;
        ensure!((1.0..=179.0).contains(&fov), "{frame}F のカメラ画角が範囲外です");
        let perspective = r.byte()? == 0;
        motion.camera.push(CameraKey {
            parent: None,
            mount: Default::default(),
            frame,
            distance,
            target,
            rotation,
            curves,
            fov,
            perspective,
            mmd_ortho: true,
        });
    }
    for _ in 0..section(&mut r, 28)? {
        motion.lights.push(LightKey {
            frame: r.frame()?,
            color: r.xyz()?,
            direction: r.xyz()?,
        });
    }
    for _ in 0..section(&mut r, 9)? {
        motion.shadows.push(ShadowKey {
            frame: r.frame()?,
            mode: r.byte()?,
            distance: r.number()?,
        });
    }
    let switches = section(&mut r, 9)?;
    let mut ik_names = vmd_names::Reader::<20>::new();
    for _ in 0..switches {
        let frame = r.frame()?;
        let visible = r.byte()? != 0;
        let mut ik = BTreeMap::new();
        let n = r.count(21, budget)?;
        budget -= n;
        for _ in 0..n {
            let name = ik_names.name(&mut r)?;
            if ik.insert(name, r.byte()? != 0).is_some() {
                duplicates += 1;
            }
        }
        motion.switches.push(SwitchKey {
            frame,
            visible,
            ik,
            parent_only:false,
            parents: None,
        });
    }
    let trailing_bytes = r.0.len();
    for keys in motion.bones.values_mut() {
        duplicates += order_vmd_keys(keys, |k| k.frame);
    }
    for keys in motion.faces.values_mut() {
        duplicates += order_vmd_keys(keys, |k| k.frame);
    }
    for (name, flags) in disabled {
        if !flags.is_empty() {
            let mut keys = flags.into_iter().collect::<Vec<_>>();
            keys.sort_unstable();
            motion.physics_off.insert(name, keys);
        }
    }
    duplicates += order_vmd_keys(&mut motion.camera, |k| k.frame);
    duplicates += order_vmd_keys(&mut motion.lights, |k| k.frame);
    duplicates += order_vmd_keys(&mut motion.shadows, |k| k.frame);
    duplicates += order_vmd_keys(&mut motion.switches, |k| k.frame);
    Ok(LoadedVmd { motion, name_bytes: size, duplicates, trailing_bytes })
}

fn vmd_name<const N: usize>(s: &str) -> Result<[u8; N]> {
    ensure!(!s.trim().is_empty(), "名前が空のキーを VMD に保存できません");
    let (bytes, _, invalid) = SHIFT_JIS.encode(s);
    ensure!(
        !invalid
            && !s.contains('\0')
            && bytes.len() <= N
            && SHIFT_JIS.decode_without_bom_handling(&bytes).0 == s,
        "「{s}」を Shift_JIS {N} バイトで保存できません。名称を変更してください"
    );
    let mut field = [0; N];
    field[..bytes.len()].copy_from_slice(&bytes);
    Ok(field)
}

// The VMD header is descriptive. Never truncate bone, morph or IK names.
fn vmd_model_label(name: &str) -> Result<[u8; 20]> {
    ensure!(!name.contains('\0'), "VMD のモデル名にヌル文字は使用できません");
    let mut field = [0; 20];
    let mut used = 0;
    for ch in name.chars() {
        if used == field.len() {
            break;
        }
        let mut buf = [0; 4];
        let text = ch.encode_utf8(&mut buf);
        let (bytes, _, bad) = SHIFT_JIS.encode(text);
        ensure!(!bad, "VMD のモデル名「{ch}」を Shift_JIS で保存できません");
        let end = used + bytes.len();
        if end > field.len() {
            break;
        }
        field[used..end].copy_from_slice(&bytes);
        used = end;
    }
    Ok(field)
}

pub(crate) fn encode_vmd(motion: &Motion) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let camera_only = motion.bones.values().all(Vec::is_empty)
        && motion.faces.values().all(Vec::is_empty)
        && motion.switches.iter().all(|k| k.parent_only)
        && !(motion.camera.is_empty() && motion.lights.is_empty() && motion.shadows.is_empty());
    let name = if camera_only {
        "カメラ・照明"
    } else {
        &motion.name
    };
    bytes.extend(vmd_name::<30>("Vocaloid Motion Data 0002")?);
    bytes.extend(vmd_model_label(name)?);
    let bone_count = motion.bones.values().map(Vec::len).sum::<usize>();
    let face_count = motion.faces.values().map(Vec::len).sum::<usize>();
    ensure!(
        bone_count
            + face_count
            + motion.camera.len()
            + motion.lights.len()
            + motion.shadows.len()
            + motion
                .switches
                .iter()
                .map(|k| 1 + k.ik.len())
                .sum::<usize>()
            <= MAX_KEYS,
        "VMD のキーが多すぎます"
    );
    ensure!(
        motion.last_frame() <= 1_000_000,
        "VMD のフレーム番号が大きすぎます"
    );
    fn numbers<const N: usize>(out: &mut Vec<u8>, components: [f32; N]) -> Result<()> {
        for value in components {
            ensure!(value.is_finite(), "VMD に無効な数値があります");
            out.extend(value.to_le_bytes());
        }
        Ok(())
    }
    bytes.extend((bone_count as u32).to_le_bytes());
    for (name, track) in &motion.bones {
        if track.is_empty() {
            continue;
        }
        let label = vmd_name::<15>(name)?;
        let disabled = motion
            .physics_off
            .get(name)
            .map(|v| v.iter().copied().collect::<std::collections::HashSet<_>>());
        for k in track {
            bytes.extend(label);
            bytes.extend(k.frame.to_le_bytes());
            numbers(&mut bytes, k.pos.to_array())?;
            numbers(&mut bytes, k.rot.to_array())?;
            let off = disabled.as_ref().is_some_and(|set| set.contains(&k.frame));
            bytes.extend(k.vmd_curves(off));
        }
    }
    bytes.extend((face_count as u32).to_le_bytes());
    for (name, track) in &motion.faces {
        if track.is_empty() {
            continue;
        }
        let label = vmd_name::<15>(name)?;
        for k in track {
            bytes.extend(label);
            bytes.extend(k.frame.to_le_bytes());
            numbers(&mut bytes, [k.value])?;
        }
    }
    bytes.extend((motion.camera.len() as u32).to_le_bytes());
    for k in &motion.camera {
        bytes.extend(k.frame.to_le_bytes());
        numbers(&mut bytes, [k.distance])?;
        numbers(&mut bytes, k.target.to_array())?;
        numbers(&mut bytes, k.rotation.to_array())?;
        for [a, b, c, d] in k.curves {
            bytes.extend([a, c, b, d].map(|v| v.min(127)));
        }
        ensure!(
            (1.0..=179.0).contains(&k.fov),
            "画角は 1～179 度にしてください"
        );
        bytes.extend((k.fov.round() as u32).to_le_bytes());
        bytes.push((!k.perspective) as u8);
    }
    bytes.extend((motion.lights.len() as u32).to_le_bytes());
    for k in &motion.lights {
        bytes.extend(k.frame.to_le_bytes());
        numbers(&mut bytes, k.color.to_array())?;
        numbers(&mut bytes, k.direction.to_array())?;
    }
    bytes.extend((motion.shadows.len() as u32).to_le_bytes());
    for k in &motion.shadows {
        bytes.extend(k.frame.to_le_bytes());
        bytes.push(k.mode);
        numbers(&mut bytes, [k.distance])?;
    }
    bytes.extend((motion.switches.iter().filter(|k|!k.parent_only).count() as u32).to_le_bytes());
    for k in motion.switches.iter().filter(|k|!k.parent_only) {
        bytes.extend(k.frame.to_le_bytes());
        bytes.push(k.visible as u8);
        bytes.extend((k.ik.len() as u32).to_le_bytes());
        for (name, active) in &k.ik {
            bytes.extend(vmd_name::<20>(name)?);
            bytes.push(*active as u8);
        }
    }
    Ok(bytes)
}

pub(crate) fn validate_vmd_names(actor: &Actor) -> Result<()> {
    validate_vmd_channels(&actor.model, &actor.motion)
}
pub(crate) fn validate_vmd_channels(m: &Model, motion: &Motion) -> Result<()> {
    VmdNames::new(m).check(motion)?;
    // PMM slots can distinguish repeated names. A VMD has only the name,
    // so exporting an editor-generated label would create a disconnected key.
    for (&i, original) in &m.pmm_bone_names {
        let key = &m.bones[i].name;
        ensure!(
            motion.bones.get(key).is_none_or(Vec::is_empty)
                && motion
                    .switches
                    .iter()
                    .all(|s| !s.ik.contains_key(key)),
            "VMD は同名ボーン「{original}」を区別できません。PMM 0002 または .m3we で保存してください"
        );
    }
    for (&i, original) in &m.pmm_face_names {
        ensure!(
            motion.faces
                .get(&m.morphs[i].name)
                .is_none_or(Vec::is_empty),
            "VMD は同名表情「{original}」を区別できません。PMM 0002 または .m3we で保存してください"
        );
    }
    Ok(())
}
pub fn save_vmd(path: &Path, motion: &Motion) -> Result<()> {
    save_new(path, &encode_vmd(motion)?, "VMD")
}

fn save_new(path: &Path, data: &[u8], format: &str) -> Result<()> {
    crate::project::write_new_bytes(path, data).with_context(|| {
        format!(
            "{format} を新規作成できません。別の保存先を選んでください ({})",
            path.display()
        )
    })
}

/// Only channel names and their sampled local values cross the thread boundary.
pub(crate) struct PoseSnapshot {
    owner: String,
    bones: Vec<(String, glam::Vec3, glam::Quat)>,
    faces: Vec<(String, f32)>,
}
impl PoseSnapshot {
    pub(crate) fn capture(
        actor: &Actor,
        frame: u32,
        current: Option<(usize, &crate::pose_edit::Draft)>,
    ) -> Result<Self> {
        use std::collections::HashSet;
        fn ambiguous<'a>(names: impl Iterator<Item = &'a str>) -> HashSet<&'a str> {
            let mut seen = HashSet::new();
            names
                .filter(|&name| name.is_empty() || !seen.insert(name))
                .collect()
        }
        fn check_label(label: &str) -> Result<()> {
            ensure!(
                !label.is_empty()
                    && label == label.trim()
                    && !label.contains("//")
                    && !label.contains(['\0', '\n', '\r', '{', '}', ';']),
                "VPD に記録できない名前です ({label})"
            );
            Ok(())
        }
        let model = &actor.model;
        // A pose captures the visible values without committing them as keyframes.
        // Ignore preview values belonging to another model or another time.
        let current = current.filter(|(_, draft)| draft.frame == frame);
        let owner = if model.name.is_empty() {
            model
                .path
                .file_stem()
                .and_then(|n| n.to_str())
                .unwrap_or("model")
        } else {
            model.name.as_str()
        };
        check_label(owner)?;
        if !actor.accessory.is_empty() {
            use crate::track::Channel;
            let key = current
                .and_then(|(id, draft)| draft.accessories.get(&id))
                .cloned()
                .unwrap_or_else(|| AccessoryKey::sample(&actor.accessory, frame as f32));
            let rot = crate::scene::rotate(key.rotation);
            ensure!(key.pos.is_finite() && rot.is_finite(), "アクセサリの姿勢が不正です");
            return Ok(Self {
                owner: owner.into(),
                bones: vec![(crate::transfer::X_CENTER.into(), key.pos, rot)],
                faces: Vec::new(),
            });
        }
        let mut bones = Vec::with_capacity(model.bones.len());
        // VPD stores a complete local pose. Explicit neutral records reset
        // transforms and expressions that may be active on the receiving model.
        let ambiguous_bones = ambiguous((0..model.bones.len()).map(|i| model.bone_source(i)));
        for (i, bone) in model.bones.iter().enumerate() {
            let name = model.bone_source(i);
            let track = actor
                .motion
                .bones
                .get(&bone.name)
                .map(Vec::as_slice)
                .unwrap_or_default();
            let preview =
                current.and_then(|(id, draft)| draft.changes.get(&(id, bone.name.clone())));
            if ambiguous_bones.contains(name) {
                ensure!(
                    track.is_empty() && preview.is_none(),
                    "VPD は空欄または同名のボーン「{name}」を区別できません。PMM 0002 または .m3we で保存してください"
                );
                continue;
            }
            check_label(name)?;
            let (p, q) = preview
                .map(|key| (key.pos, key.rot))
                .unwrap_or_else(|| crate::scene::bone(track, frame as f32));
            let (p, q) = actor.motion.corrected_bone(&bone.name, frame as f32, p, q);
            ensure!(
                p.is_finite() && q.is_finite(),
                "ボーン「{name}」の姿勢が不正です"
            );
            bones.push((name.to_owned(), p, q));
        }
        let mut faces = Vec::with_capacity(model.morphs.len());
        let ambiguous_faces = ambiguous((0..model.morphs.len()).map(|i| model.face_source(i)));
        for (i, morph) in model.morphs.iter().enumerate() {
            let name = model.face_source(i);
            let track = actor
                .motion
                .faces
                .get(&morph.name)
                .map(Vec::as_slice)
                .unwrap_or_default();
            let preview =
                current.and_then(|(id, draft)| draft.faces.get(&(id, morph.name.clone())));
            if ambiguous_faces.contains(name) {
                ensure!(
                    track.is_empty() && preview.is_none(),
                    "VPD は空欄または同名の表情「{name}」を区別できません。PMM 0002 または .m3we で保存してください"
                );
                continue;
            }
            check_label(name)?;
            let value = preview
                .copied()
                .unwrap_or_else(|| crate::scene::face(track, frame as f32));
            let value = actor.motion.corrected_face(&morph.name, frame as f32, value);
            ensure!(value.is_finite(), "表情「{name}」の値が不正です");
            faces.push((name.to_owned(), value));
        }
        ensure!(
            !bones.is_empty() || !faces.is_empty(),
            "VPD に保存できるボーンや表情がありません。モデル内の名称を確認してください"
        );
        Ok(Self {
            owner: owner.to_owned(),
            bones,
            faces,
        })
    }
    fn encode(&self) -> Result<Vec<u8>> {
        use std::fmt::Write;
        let mut records = String::new();
        for (bones, (name, p, q)) in self.bones.iter().enumerate() {
            write!(
                records,
                "Bone{bones}{{{name}\r\n  {},{},{};\r\n  {},{},{},{};\r\n}}\r\n\r\n",
                p.x, p.y, p.z, q.x, q.y, q.z, q.w
            )?;
        }
        for (faces, (name, value)) in self.faces.iter().enumerate() {
            write!(records, "Morph{faces}{{{name}\r\n  {value};\r\n}}\r\n\r\n")?;
        }
        let owner = &self.owner;
        let bones = self.bones.len();
        let text =
            format!("Vocaloid Pose Data file\r\n\r\n{owner}.osm;\r\n{bones};\r\n\r\n{records}");
        let (data, _, invalid) = SHIFT_JIS.encode(&text);
        ensure!(
            !invalid && SHIFT_JIS.decode_without_bom_handling(&data).0 == text.as_str(),
            "モデル、ボーンまたは表情の名前を Shift_JIS で保存できません"
        );
        ensure!(data.len() <= 16 * 1024 * 1024, "VPD が大きすぎます");
        Ok(data.into_owned())
    }

    pub(crate) fn write(&self, path: &Path) -> Result<()> {
        save_new(path, &self.encode()?, "VPD")
    }
}
#[cfg(test)]
fn encode_vpd(
    actor: &Actor,
    frame: u32,
    current: Option<(usize, &crate::pose_edit::Draft)>,
) -> Result<Vec<u8>> {
    PoseSnapshot::capture(actor, frame, current)?.encode()
}

pub fn load_vpd(path: &Path) -> Result<Motion> {
    decode_vpd_bytes(&read_limited(path, 16 * 1024 * 1024)?)
}

fn decode_vpd_bytes(bytes: &[u8]) -> Result<Motion> {
    // Detect BOM-less UTF-8 before CP932. A valid UTF-8 morph name can
    // also be valid CP932, but map to a completely different track.
    let text = match std::str::from_utf8(bytes) {
        Ok(text) => std::borrow::Cow::Borrowed(text.trim_start_matches('\u{feff}')),
        Err(_) if bytes.starts_with(&[0xef, 0xbb, 0xbf]) => bail!("VPD の UTF-8 が不正です"),
        Err(_) => SHIFT_JIS
            .decode_without_bom_handling_and_without_replacement(bytes)
            .context("VPD の文字コードが不正です")?,
    };
    let mut motion = decode_vpd(&text)?;
    // VPD stores a file label, while presets and imported tracks use a model name.
    let end = motion.name.len().saturating_sub(4);
    if motion.name.get(end..).is_some_and(|s| s.eq_ignore_ascii_case(".osm")) {
        motion.name.truncate(end);
    }
    Ok(motion)
}

fn decode_vpd(text: &str) -> Result<Motion> {
    fn components<const N: usize>(line: &str) -> Result<[f32; N]> {
        let mut tokens = line
            .strip_suffix(';')
            .context("VPD の数値末尾に ; がありません")?
            .split(',');
        let mut values = [0.0f32; N];
        for v in &mut values {
            *v = tokens
                .next()
                .context("VPD の数値が不足しています")?
                .trim()
                .parse()?;
            ensure!(v.is_finite(), "VPD の数値が不正です");
        }
        ensure!(tokens.next().is_none(), "VPD の数値が多すぎます");
        Ok(values)
    }
    let mut lines = text
        .split(['\r', '\n'])
        .map(|s| s.split_once("//").map_or(s, |(code, _)| code).trim())
        .filter(|s| !s.is_empty());
    ensure!(
        lines.next() == Some("Vocaloid Pose Data file"),
        "VPD のヘッダーが不正です"
    );
    let owner = lines
        .next()
        .and_then(|s| s.strip_suffix(';'))
        .context("VPD の対象名がありません")?;
    let n: usize = lines
        .next()
        .and_then(|s| s.strip_suffix(';'))
        .context("VPD の件数がありません")?
        .trim()
        .parse()?;
    ensure!(n <= 65_535, "VPD のボーン数が多すぎます");
    let mut motion = Motion {
        name: owner.trim().into(),
        ..Default::default()
    };
    while let Some(header) = lines.next() {
        ensure!(motion.bones.len() + motion.faces.len() < 2 * 65_535, "VPD の項目数が多すぎます");
        let (id, name) = header.split_once('{').context("VPD の項目名がありません")?;
        let index = id.strip_prefix("Bone").or_else(|| id.strip_prefix("Morph"))
            .with_context(|| format!("未対応の VPD 項目です ({id})"))?;
        ensure!(index.trim().parse::<i32>().is_ok_and(|n| n >= 0), "VPD の項目番号が不正です ({id})");
        let name = name.trim();
        ensure!(!name.is_empty(), "VPD の名前が空です");
        let value = lines.next().context("VPD の値がありません")?;
        if id.starts_with("Bone") {
            let [x, y, z] = components(value)?;
            let [qx, qy, qz, qw] = components(lines.next().context("VPD の回転がありません")?)?;
            let rot = Quat::from_xyzw(qx, qy, qz, qw);
            ensure!(
                rot.length_squared().is_finite() && rot.length_squared() > 1e-14,
                "VPD の回転が不正です"
            );
            let key = BoneKey {
                frame: 0,
                pos: Vec3::new(x, y, z),
                rot: rot.normalize(),
                curves: [[20, 20, 107, 107]; 4],
                ..Default::default()
            };
            ensure!(
                motion.bones.insert(name.into(), vec![key]).is_none(),
                "ボーン名「{name}」が重複しています"
            );
        } else {
            let [value] = components(value)?;
            ensure!(
                motion
                    .faces
                    .insert(name.into(), vec![FaceKey { frame: 0, value }])
                    .is_none(),
                "表情名「{name}」が重複しています"
            );
        }
        ensure!(lines.next() == Some("}"), "VPD の項目末尾が不正です");
    }
    ensure!(motion.bones.len() == n, "VPD のボーン件数が一致しません");
    Ok(motion)
}

#[cfg(test)]
mod tests {
    #[test]
    fn motion_rotation_does_not_drift_when_already_normalized() {
        let q = glam::Quat::from_xyzw(0., -0.2474039, 0., 0.9689124);
        assert_eq!(super::unit_rotation(q), q);
        let scaled = super::unit_rotation(q * 2.);
        assert!(scaled.is_normalized());
        assert_eq!(super::unit_rotation(scaled), scaled);
    }

    #[test]
    fn duplicate_model_slots_restore_their_independent_track_ids() -> anyhow::Result<()> {
        let mut m = crate::model::Model::default();
        m.bones = ["先", "先", "先 [1]"]
            .into_iter()
            .map(|s| crate::model::Bone {
                name: s.into(),
                ..Default::default()
            })
            .collect();
        m.distinguish_channels();
        assert_eq!(m.bone_source(1), "先");
        assert_ne!(m.bones[0].name, m.bones[1].name);
        assert_ne!(m.bones[2].name, m.bones[1].name);
        let mut bytes = 3u32.to_le_bytes().to_vec();
        let names: Vec<_> = m
            .bones
            .iter()
            .enumerate()
            .map(|(i, b)| (m.bone_source(i), b.name.as_str()))
            .collect();
        for (wire, _) in &names {
            let (encoded, _, _) = super::SHIFT_JIS.encode(wire);
            bytes.push(encoded.len() as u8);
            bytes.extend(&*encoded);
        }
        let read = super::Input(&bytes).names(names)?;
        assert_eq!(
            read,
            m.bones.iter().map(|b| b.name.clone()).collect::<Vec<_>>()
        );
        Ok(())
    }
    #[test]
    fn pmm_backdrop_bounds_follow_the_actual_output_size() {
        let mut notes = Vec::new();
        let check = super::backdrop_transform;
        assert_eq!(check(-6400, 3600, 0.01, [640, 360], "背景動画", &mut notes), (-6400, 3600, 0.01));
        assert!(notes.is_empty());
        assert_eq!(check(2, -3601, 1.25, [640, 360], "背景画像", &mut notes), (0, 0, 1.25));
        assert_eq!(notes.len(), 1);
        assert!(notes[0].contains("背景画像の位置"));
        assert_eq!(check(i32::MIN, 5, f32::NAN, [1920, 1080], "背景動画", &mut notes), (0, 0, 1.));
        assert_eq!(notes.len(), 3);
    }
    #[test]
    fn pmm_ranks_keep_actor_slots_and_split_accessories() {
        let order = super::PmmOrder {
            draw: vec![2, 1],
            calculation: vec![2, 1],
            accessories: vec![1, 0],
            before_models: 1,
            ..Default::default()
        };
        let mut warnings = vec![];
        assert_eq!(order.resolve(&mut warnings), (vec![3, 1, 0, 2], vec![1, 0]));
        assert!(warnings.is_empty());
        let malformed = super::PmmOrder {
            draw: vec![1, 1],
            calculation: vec![2, 1],
            ..Default::default()
        };
        assert_eq!(malformed.resolve(&mut warnings), (vec![], vec![1, 0]));
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("描画順"));
    }

    #[test]
    fn pmm_ranks_warn_only_for_the_invalid_orders() {
        let mut warnings = vec![];
        let order = super::PmmOrder {
            draw: vec![2, 1],
            calculation: vec![0, 2],
            ..Default::default()
        };
        assert_eq!(order.resolve(&mut warnings), (vec![1, 0], vec![]));
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("計算順"));

        let order = super::PmmOrder {
            draw: vec![1, 2],
            calculation: vec![1, 2],
            accessories: vec![0, 0],
            ..Default::default()
        };
        assert_eq!(order.resolve(&mut warnings), (vec![], vec![]));
        assert_eq!(warnings.len(), 2);
        assert!(warnings[1].contains("描画順"));
    }

    #[test]
    fn pmm_ranks_warn_when_accessory_split_is_clamped() {
        for (before_models, expected) in [(-1, vec![]), (2, vec![1, 0])] {
            let order = super::PmmOrder {
                draw: vec![1],
                calculation: vec![1],
                accessories: vec![0],
                before_models,
                ..Default::default()
            };
            let mut warnings = vec![];
            assert_eq!(order.resolve(&mut warnings), (expected, vec![]));
            assert_eq!(warnings.len(), 1);
            assert!(warnings[0].contains("アクセサリの数"));
        }
    }

    use super::*;

    #[test]
    fn vmd_preserves_sparse_curve_rows_until_curve_or_physics_changes() -> Result<()> {
        let mut source = Motion::default();
        source.bones.insert("腕".into(), vec![BoneKey {
            frame: 12, rot: Quat::IDENTITY, ..Default::default()
        }]);
        let mut data = encode_vmd(&source)?;
        let mut sparse = [0u8; 64];
        sparse[..16].copy_from_slice(&[1,2,99,15, 5,6,7,8, 9,10,11,12, 13,14,15,16]);
        sparse[16..19].copy_from_slice(&[22, 33, 44]);
        sparse[63] = 173;
        data[101..165].copy_from_slice(&sparse);
        let decoded = decode_vmd(&data)?.motion;
        let key = &decoded.bones["腕"][0];
        assert_eq!(key.curves, [[1,5,9,13], [22,0,0,0], [33,7,11,15], [44,8,12,16]]);
        assert_eq!(decoded.physics_off["腕"], [12]);
        let mut reopened: Motion = serde_json::from_slice(&serde_json::to_vec(&decoded)?)?;
        let key = &mut reopened.bones.get_mut("腕").unwrap()[0];
        key.frame = 18;
        reopened.physics_off.insert("腕".into(), vec![18]);
        assert_eq!(&encode_vmd(&reopened)?[101..165], &sparse);
        reopened.physics_off.clear();
        let enabled = decode_vmd(&encode_vmd(&reopened)?)?.motion;
        assert!(enabled.physics_off.is_empty());
        assert_eq!(enabled.bones["腕"][0].curves, decoded.bones["腕"][0].curves);
        let key = &mut reopened.bones.get_mut("腕").unwrap()[0];
        key.curves[2][0] = 99;
        key.curves[3][0] = 15;
        let changed = decode_vmd(&encode_vmd(&reopened)?)?.motion;
        assert!(changed.physics_off.is_empty());
        assert_eq!(changed.bones["腕"][0].curves, reopened.bones["腕"][0].curves);
        Ok(())
    }

    #[test]
    fn vmd_header_and_trailer_do_not_change_key_names_or_accept_partial_keys() -> Result<()> {
        let mut m = Motion { name: "1234567890123456789あい".into(), ..Default::default() };
        m.faces.insert("あ".into(), vec![FaceKey { frame: 3, value: 0.8 }]);
        let mut data = encode_vmd(&m)?;
        let standard_len = data.len();
        assert!(decode_vmd(&data[..standard_len - 1]).is_err());
        data.extend_from_slice(b"EXTRA");
        let vmd = decode_vmd(&data)?;
        assert_eq!(vmd.motion.name, "1234567890123456789");
        assert_eq!(vmd.trailing_bytes, 5);
        assert_eq!(vmd.motion.faces["あ"][0].value, 0.8);
        assert_eq!(encode_vmd(&vmd.motion)?, data[..standard_len]);
        m.faces.insert("123456789012345あ".into(), vec![FaceKey::default()]);
        assert!(encode_vmd(&m).is_err());
        m.faces.clear();
        m.camera.push(CameraKey { fov: 45., ..Default::default() });
        let mut camera = encode_vmd(&m)?;
        assert_eq!(decode_vmd(&camera)?.motion.name, "カメラ・照明");
        camera[118..122].copy_from_slice(&180u32.to_le_bytes());
        assert!(decode_vmd(&camera).is_err());
        Ok(())
    }

    #[test]
    fn legacy_vmd_layout() -> Result<()> {
        let header = vmd_name::<30>("Vocaloid Motion Data file")?;
        let mut early = header.to_vec();
        early.extend(vmd_name::<10>("試験モデル")?);
        early.extend(0u32.to_le_bytes());
        early.extend(1u32.to_le_bytes());
        early.extend(vmd_name::<15>("まばたき")?);
        early.extend(12u32.to_le_bytes());
        early.extend(0.5f32.to_le_bytes());
        let decoded = decode_vmd(&early)?;
        assert_eq!(decoded.name_bytes, 10);
        assert_eq!(decoded.motion.name, "試験モデル");
        assert_eq!(decoded.motion.faces["まばたき"][0].value, 0.5);

        let mut wide = header.to_vec();
        wide.extend(b"ABCDEFGHIJKLMNO");
        wide.extend(&early[40..]);
        wide.extend([0; 12]); // No camera, light or shadow keys.
        wide.extend(1u32.to_le_bytes());
        wide.extend(15u32.to_le_bytes());
        wide.push(0);
        wide.extend(1u32.to_le_bytes());
        wide.extend(vmd_name::<20>("左足ＩＫ")?);
        wide.push(0);
        let decoded = decode_vmd(&wide)?;
        assert_eq!(decoded.name_bytes, 15);
        assert_eq!(decoded.motion.name, "ABCDEFGHIJKLMNO");
        let converted = decode_vmd(&encode_vmd(&decoded.motion)?)?;
        assert_eq!(converted.name_bytes, 20);
        assert_eq!(converted.motion.faces["まばたき"][0].frame, 12);
        assert!(!converted.motion.switches[0].ik["左足ＩＫ"]);
        assert!(decode_vmd(&wide[..wide.len() - 1]).is_err());

        // Seven morph records and sixteen shadow records can end at
        // the same offset when the start positions differ by five bytes.
        let mut ambiguous = [0u8; 209];
        ambiguous[..30].copy_from_slice(&header);
        ambiguous[44] = 7;
        ambiguous[61] = 16;
        assert!(decode_vmd(&ambiguous).err().unwrap().to_string().contains("両方"));
        Ok(())
    }

    #[test]
    fn vmd_duplicate_frames() -> Result<()> {
        let mut source = Motion::default();
        let frames = [12, 3, 12, 3, 12];
        let mut bones = Vec::new();
        let mut faces = Vec::new();
        for (n, frame) in frames.into_iter().enumerate() {
            bones.push(BoneKey {
                frame,
                pos: Vec3::X * n as f32,
                rot: Quat::IDENTITY,
                curves: [[n as u8; 4]; 4],
                ..Default::default()
            });
            faces.push(FaceKey { frame, value: 0.1 * n as f32 });
        }
        source.bones.insert("腕".into(), bones);
        source.faces.insert("あ".into(), faces);
        let mut bytes = encode_vmd(&source)?;
        for n in [0, 3] {
            let offset = 103 + n * 111;
            bytes[offset..offset + 2].copy_from_slice(&[99, 15]);
        }
        let decoded = decode_vmd(&bytes)?;
        assert_eq!(decoded.duplicates, 6);
        let back = decoded.motion;
        assert_eq!(back.physics_off["腕"], [3]);
        assert_eq!(back.bones["腕"].len(), 2);
        assert_eq!(back.bones["腕"][0].frame, 3);
        assert_eq!(back.bones["腕"][0].pos.x, 3.);
        assert_eq!(back.bones["腕"][1].curves, [[4; 4]; 4]);
        assert_eq!(back.faces["あ"][1].value, 0.4);
        Ok(())
    }

    #[test]
    fn vmd_tracks_and_switches() -> Result<()> {
        let mut source = Motion {
            name: "試験".into(),
            ..Default::default()
        };
        let curves = [
            [17, 18, 80, 90],
            [6, 2, 91, 80],
            [4, 8, 70, 43],
            [12, 19, 76, 24],
        ];
        source.bones.insert(
            "腕".into(),
            vec![BoneKey {
                frame: 7,
                pos: Vec3::new(4., 2., -3.),
                rot: Quat::IDENTITY,
                curves,
                ..Default::default()
            }],
        );
        source.faces.insert(
            "あ".into(),
            vec![FaceKey {
                frame: 2,
                value: 0.75,
            }],
        );
        source.physics_off.insert("腕".into(), vec![7]);
        source.switches.push(SwitchKey {
            parents: None,
            parent_only:false,
            frame: 5,
            visible: false,
            ik: BTreeMap::from([("腕IK".into(), true)]),
        });
        source.camera.push(CameraKey {
            parent: None,
            frame: 11,
            distance: -23.,
            fov: 35.,
            perspective: false,
            curves: [[2, 36, 73, 116]; 6],
            ..Default::default()
        });
        source.lights.push(LightKey {
            frame: 0,
            color: Vec3::ONE,
            direction: Vec3::NEG_Y,
        });
        source.shadows.push(ShadowKey {
            frame: 6,
            mode: 2,
            distance: 0.01,
        });
        let bytes = encode_vmd(&source)?;
        assert_eq!(&bytes[103..105], &[99, 15]);
        let back = decode_vmd(&bytes)?.motion;
        assert_eq!(back.bones["腕"][0].curves, curves);
        assert_eq!(back.physics_off["腕"], [7]);
        assert_eq!(back.faces["あ"][0].value, 0.75);
        assert_eq!(back.camera[0].curves, source.camera[0].curves);
        assert!(!back.camera[0].perspective);
        assert!(back.camera[0].mmd_ortho);
        assert_eq!(back.camera[0].fov, 35.);
        assert_eq!(back.lights[0].direction, Vec3::NEG_Y);
        assert_eq!(back.shadows[0].mode, 2);
        assert!(!back.switches[0].visible && back.switches[0].ik["腕IK"]);
        assert!(decode_vmd(&bytes[..bytes.len() - 1]).is_err());
        assert!(vmd_name::<15>("あいうえおかきく").is_err());
        Ok(())
    }

    #[test]
    fn vpd_complete_pose() -> Result<()> {
        let mut actor = Actor {
            model: Model {
                name: "検証".into(),
                bones: vec![model::Bone { name: "腕".into(), ..Default::default() }],
                morphs: ["あ", "笑い", "笑い"].into_iter().map(|name| model::Morph {
                    name: name.into(),
                    ..Default::default()
                }).collect(),
                ..Default::default()
            },
            motion: Motion::default(),
            accessory: vec![],
        };
        actor.model.distinguish_channels();
        let bytes = encode_vpd(&actor, 8, None)?;
        let pose = decode_vpd(&SHIFT_JIS.decode_without_bom_handling(&bytes).0)?;
        assert_eq!(pose.name, "検証.osm");
        assert_eq!(pose.bones["腕"][0].pos, Vec3::ZERO);
        assert_eq!(pose.bones["腕"][0].rot, Quat::IDENTITY);
        assert_eq!(pose.faces.len(), 1);
        assert_eq!(pose.faces["あ"][0].value, 0.);
        let mut draft = crate::pose_edit::Draft {frame:8, ..Default::default()};
        draft.faces.insert((2, "あ".into()),0.75);
        let mut key = pose.bones["腕"][0].clone();
        key.pos = Vec3::X;
        draft.changes.insert((2, "腕".into()),key);
        let shown = encode_vpd(&actor, 8, Some((2,&draft)))?;
        let shown = decode_vpd(&SHIFT_JIS.decode_without_bom_handling(&shown).0)?;
        assert_eq!(shown.faces["あ"][0].value, 0.75);
        assert_eq!(shown.bones["腕"][0].pos, Vec3::X);
        assert_eq!(encode_vpd(&actor, 8, Some((1,&draft)))?,bytes);
        assert_eq!(encode_vpd(&actor, 9, Some((2,&draft)))?,bytes);
        assert!(actor.motion.bones.is_empty() && actor.motion.faces.is_empty());
        let duplicate = actor.model.morphs[2].name.clone();
        actor.motion.faces.insert(duplicate, vec![FaceKey { frame: 8, value: 1. }]);
        assert!(encode_vpd(&actor, 8, None).is_err());
        Ok(())
    }

    #[test]
    fn vpd_utf8_and_cp932_import_the_same_named_pose_and_morph() -> Result<()> {
        let text = "Vocaloid Pose Data file\r検証モデル.OsM;\r1;\rBone0 {腕\r1,2,3;\r0,0,0,1;\r}\rMorph0{笑い\r0.625;\r}";
        let with_bom = format!("\u{feff}{text}");
        let (cp932, _, invalid) = SHIFT_JIS.encode(text);
        assert!(!invalid);
        for bytes in [text.as_bytes(), with_bom.as_bytes(), cp932.as_ref()] {
            let pose = decode_vpd_bytes(bytes)?;
            assert_eq!(pose.name, "検証モデル");
            assert_eq!(pose.bones["腕"][0].pos, Vec3::new(1., 2., 3.));
            assert_eq!(pose.faces["笑い"][0].value, 0.625);
        }
        for label in ["Morph", "Morph-1", "Morph1x"] {
            assert!(decode_vpd_bytes(text.replace("Morph0", label).as_bytes()).is_err());
        }
        Ok(())
    }

    #[test]
    fn pose_as_single_frame() -> Result<()> {
        let pose = decode_vpd(
            "Vocaloid Pose Data file\nmodel.pmd;\n1;\nBone0{親指\n1,2,3;\n0,0,0,1;\n}\nMorph0{あ\n0.5;\n}",
        )?;
        assert_eq!(pose.bones["親指"][0].pos.x, 1.);
        assert_eq!(pose.faces["あ"][0].value, 0.5);
        Ok(())
    }
}
