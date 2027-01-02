//! MMD model import. Coordinates, UVs and triangle order stay in file space.
use anyhow::{Context, Result, bail, ensure};
use encoding_rs::SHIFT_JIS;
use glam::{Quat, Vec2, Vec3, Vec4};
use std::{
    borrow::Cow,
    fs,
    io::Read,
    path::{Component, Path, PathBuf},
};

#[path="material_sources.rs"]
pub(crate) mod images;

pub(crate) const MAX_BYTES: usize = 512 << 20;
const MAX_VERTICES: usize = 4_000_000;
const MAX_INDICES: usize = 24_000_000;
const MAX_TABLE: usize = 100_000;

pub(crate) fn shared_toon_index(raw: &str) -> Option<u8> {
    let file = raw
        .strip_prefix(".\\")
        .or_else(|| raw.strip_prefix("./"))
        .unwrap_or(raw);
    (0u8..10).find(|i| file.eq_ignore_ascii_case(&format!("toon{:02}.bmp", i + 1)))
}

fn texture(root: &Path, filename: &str) -> Option<PathBuf> {
    let clean = filename.trim().replace('\\', "/");
    if clean.is_empty() || clean.contains([':', '\0']) || clean.starts_with('/') {
        return None;
    }
    let mut path = root.to_path_buf();
    let mut parts = Path::new(&clean).components().peekable();
    while let Some(part) = parts.next() {
        match part {
            Component::Normal(name) => {
                let part = name.to_str()?;
                if part.ends_with([' ', '.'])
                    || (parts.peek().is_some() && part.to_ascii_lowercase().contains("old"))
                {
                    return None;
                }
                path.push(name);
            }
            Component::CurDir => continue,
            _ => return None,
        }
        // Reject an escaping symlink even before walking its next component.
        // Some stages name a virtual monitor (screen.bmp) without a disk file.
        let metadata = match path.symlink_metadata() {
            Ok(meta) => meta,
            Err(e)
                if clean.eq_ignore_ascii_case("screen.bmp")
                    && e.kind() == std::io::ErrorKind::NotFound =>
            {
                return Some(path);
            }
            _ => return None,
        };
        if metadata.file_type().is_symlink() {
            return None;
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if metadata.file_attributes() & 0x400 != 0 {
                return None;
            }
        }
        path = path.canonicalize().ok()?;
        if !path.starts_with(root) {
            return None;
        }
    }
    path.is_file().then_some(path)
}

struct Binary<'a> {
    rest: &'a [u8],
    utf8: bool,
}

impl<'a> Binary<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8]> {
        ensure!(len <= self.rest.len(), "モデルデータが途中で切れています");
        let (chunk, rest) = self.rest.split_at(len);
        self.rest = rest;
        Ok(chunk)
    }
    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into()?))
    }
    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into()?))
    }
    fn f32(&mut self) -> Result<f32> {
        let value = f32::from_bits(self.u32()?);
        ensure!(value.is_finite(), "モデルに無効な数値があります");
        Ok(value)
    }
    fn count(&mut self, limit: usize, stride: usize) -> Result<usize> {
        let n = self.u32()? as usize;
        ensure!(
            n <= limit && n <= self.rest.len() / stride,
            "モデルの要素数が不正です ({n})"
        );
        Ok(n)
    }
    fn fixed(&mut self, width: usize) -> Result<String> {
        let bytes = self.take(width)?;
        let end = bytes.iter().position(|&b| b == 0).unwrap_or(width);
        Ok(SHIFT_JIS.decode(&bytes[..end]).0.into_owned())
    }
    // Only the model's human-readable header is decoded lossily. Preserve
    // replacement markers so two sides of a damaged credit or URL are not
    // accidentally concatenated. Keep path, key and array parsing strict.
    fn metadata(&mut self) -> Result<String> {
        let len = self.count(16 << 20, 1)?;
        let bytes = self.take(len)?;
        let mut value = if self.utf8 {
            String::from_utf8_lossy(bytes).into_owned()
        } else {
            let units = bytes
                .chunks_exact(2)
                .map(|b| u16::from_le_bytes([b[0], b[1]]));
            let mut text: String = char::decode_utf16(units)
                .map(|v| v.unwrap_or(char::REPLACEMENT_CHARACTER))
                .collect();
            if len % 2 != 0 {
                text.push(char::REPLACEMENT_CHARACTER)
            }
            text
        };
        value.truncate(value.trim_end_matches('\0').len());
        Ok(value)
    }
    fn text(&mut self) -> Result<String> {
        let len = self.count(16 << 20, 1)?;
        let bytes = self.take(len)?;
        if self.utf8 {
            Ok(std::str::from_utf8(bytes)?
                .trim_end_matches('\0')
                .to_owned())
        } else {
            ensure!(len % 2 == 0, "UTF-16 の長さが不正です");
            let units = bytes
                .chunks_exact(2)
                .map(|b| u16::from_le_bytes([b[0], b[1]]));
            Ok(char::decode_utf16(units)
                .collect::<Result<String, _>>()?
                .trim_end_matches('\0')
                .to_owned())
        }
    }
    fn index(&mut self, width: u8) -> Result<i32> {
        Ok(match width {
            1 => self.u8()? as i8 as i32,
            2 => self.u16()? as i16 as i32,
            4 => self.u32()? as i32,
            _ => bail!("PMX のインデックス幅が不正です"),
        })
    }
    fn vertex(&mut self, width: u8, count: usize) -> Result<u32> {
        let id = match width {
            1 => self.u8()? as u32,
            2 => self.u16()? as u32,
            4 => self.u32()?,
            _ => bail!("PMX の頂点番号幅が不正です"),
        };
        ensure!((id as usize) < count, "頂点の参照が範囲外です ({id})");
        Ok(id)
    }
}

#[derive(Clone, Debug, Default)]
pub struct Model {
    pub name: String,
    // FrameWeave identifies a scene instance independently of its asset path.
    // This is project metadata and must never be written back to a PMX/PMD.
    pub(crate) actor_guid: Option<String>,
    pub comment: String,
    pub english_name: String,
    pub english_comment: String,
    pub pmx: bool,
    pub(crate) utf8_pmx: bool,
    pub extra_uvs: Vec<[Vec4; 4]>,
    pub morph_order: Vec<usize>,
    pub deform_order: Vec<usize>,
    pub hierarchy: Vec<usize>,
    pub has_bone_morphs: bool,
    pub path: PathBuf,
    /// Attribution only. A loaded placement is baked into the accessory keys.
    /// Never resolve this name as a path when reopening the project.
    pub vac_source: Option<String>,
    pub vertices: Vec<Vertex>,
    pub(crate) root_sections: Vec<RootSection>,
    pub(crate) limb_surfaces: Vec<LimbSurface>,
    pub indices: Vec<u32>,
    pub materials: Vec<Material>,
    /// A nonnegative material morph index refers past the end of the original PMX.
    pub(crate) stale_material_index: bool,
    pub(crate) missing_x_materials: Vec<String>,
    pub(crate) texture_links: images::Links,
    pub bones: Vec<Bone>,
    pub morphs: Vec<Morph>,
    pub iks: Vec<Ik>,
    pub bodies: Vec<Body>,
    pub joints: Vec<JointLimit>,
    pub(crate) display_joint_counts: [usize; 4],
    pub impulses: Vec<(usize, Impulse)>,
    pub groups: Vec<DisplayGroup>,
    /// PMD's English-name section addresses the original slots, including empty
    /// groups. Only the editor uses the filtered, expression-first ordering.
    pub display_slots: Option<Vec<usize>>,
    pub has_base: bool,
    pub pmm_displays: usize,
    pub pmm_base: Option<String>,
    // PMM identifies channels by position, even if names repeat. The editor
    // uses unique labels for those tracks and writes the source names back.
    pub pmm_bone_names: std::collections::BTreeMap<usize, String>,
    pub pmm_face_names: std::collections::BTreeMap<usize, String>,
    pub(crate) pmd_layout: Option<PmdLayout>,
}
/// Offsets into the source file used only by the explicit PMD copy editor.
/// Keeping the digest avoids retaining another copy of the mesh in memory.
#[derive(Clone, Debug, Default)]
pub(crate) struct PmdLayout {
    pub digest: Option<[u8; 32]>,
    pub has_display: bool,
    pub groups: usize,
    pub english: usize,
    pub toons: usize,
    pub bodies: usize,
    pub end: usize,
    pub slots: Vec<u8>,
}
#[derive(Clone, Debug, Default)]
pub struct DisplayGroup {
    pub name: String,
    pub english_name: String,
    pub bones: Vec<usize>,
    pub faces: Vec<usize>,
    /// PMX can interleave bone and morph entries. Preserve the original order
    /// separately from the category filters used by the scene tree.
    pub members: Vec<DisplayMember>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DisplayMember {
    Bone(usize),
    Face(usize),
}

/// Bind-space cross section of a mesh shared by a simulated bone and
/// its animated parent. Animation-only snapshots need no mesh to use it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RootSection {
    pub bone: usize,
    pub parent: usize,
    pub center: Vec3,
    pub radius: f32,
    pub weight: f32,
    /// Extreme vertices of the blended section in bind space. The last
    /// component is the simulated weight (zero for unused slots).
    pub support: [[f32; 4]; 6],
}

/// Compact secondary capsule for a strip of clothing protruding on
/// one side of an animated limb, expressed in body-local coordinates.
#[derive(Clone, Copy, Debug)]
pub(crate) struct LimbSurface {
    pub body: usize,
    pub center: Vec3,
    pub radius: f32,
    pub height: f32,
}

impl Model {
    fn compute_limb_surfaces(&self) -> Vec<LimbSurface> {
        if self.root_sections.is_empty() {
            return Vec::new();
        }
        struct Range {
            index: usize,
            inverse: Quat,
            min: Vec3,
            max: Vec3,
            count: usize,
        }
        let mut bands: Vec<Option<Range>> = (0..self.bones.len()).map(|_| None).collect();
        for (index, body) in self.bodies.iter().enumerate() {
            if body.mode != 0 || body.shape != 2 || !body.size.is_finite()
                || body.size.x < 0.001 || body.size.y <= 0. {
                continue;
            }
            let Some(slot) = body.bone.and_then(|id| bands.get_mut(id)) else { continue };
            *slot = Some(Range {
                index, inverse: crate::scene::rotate(body.rotation).conjugate(),
                min: Vec3::splat(f32::INFINITY), max: Vec3::splat(f32::NEG_INFINITY), count: 0,
            });
        }
        if bands.iter().all(Option::is_none) { return Vec::new(); }
        for v in &self.vertices {
            if !matches!(v.skin, Skin::Linear) { continue; }
            let Some(i) = v.weights.iter().position(|&w| w >= 0.95) else { continue };
            let Some(Some(band)) = bands.get_mut(v.bones[i]) else { continue };
            let body = &self.bodies[band.index];
            let p = band.inverse * (v.pos - body.position);
            // Ignore distant attachments and vertices extending past the
            // joints. A normal sleeve already covered by the body needs no fit.
            let min = 1.25 * body.size.x;
            let max = 2. * body.size.x;
            let dist2 = p.x * p.x + p.z * p.z;
            if !p.is_finite() || p.y.abs() > body.size.y * 0.5 || !(min * min..=max * max).contains(&dist2) {
                continue;
            }
            band.min = band.min.min(p);
            band.max = band.max.max(p);
            band.count += 1;
        }
        bands.into_iter().flatten().filter_map(|s| {
            if s.count < 3 { return None; }
            let center = (s.min + s.max) * 0.5;
            let size = s.max - s.min;
            let r = self.bodies[s.index].size.x;
            // Only fit a one-sided extension. Symmetric or widely scattered
            // points would inflate the whole arm and change the intended gap.
            let width = size.x.hypot(size.z);
            if center.x.hypot(center.z) <= r || width > 2. * r { return None; }
            let radius = (0.5 * width).clamp(0.15 * r, 0.65 * r);
            Some(LimbSurface {
                body: s.index, center, radius, height: (size.y - radius).max(0.),
            })
        }).collect()
    }

    pub(crate) fn compute_root_sections(&self) -> Vec<RootSection> {
        if self.vertices.is_empty() || !self.bodies.iter().any(|b| b.mode == 1 && b.shape == 2) {
            return Vec::new();
        }
        // Bound the section by the first link. Vertices beyond the joint
        // (e.g. at the scalp) belong to a different part of the mesh.
        struct Section<'a> {
            body: &'a Body,
            parent: usize,
            lo: Vec3,
            hi: Vec3,
            sum: f32,
            count: u32,
            support: [[f32; 4]; 6],
        }
        let mut sections: Vec<Option<Section<'_>>> = (0..self.bones.len()).map(|_| None).collect();
        for body in &self.bodies {
            if body.mode != 1 || body.shape != 2 || body.size.y.abs() <= 2. * body.size.x.abs() {
                continue;
            }
            let Some(bone) = body.bone else { continue };
            let Some(parent) = self.bones.get(bone).and_then(|b| b.parent) else { continue };
            sections[bone] = Some(Section {
                body, parent,
                lo: Vec3::splat(f32::INFINITY),
                hi: Vec3::splat(f32::NEG_INFINITY),
                sum: 0.,
                count: 0,
                support: [[0.; 4]; 6],
            });
        }
        for v in &self.vertices {
            if !matches!(v.skin, Skin::Linear) {
                continue;
            }
            for (&bone, &w) in v.bones.iter().zip(&v.weights) {
                // Weak skin influences would magnify corrections by 1 / w.
                // Nearly rigid vertices already track the original capsule.
                if !(0.35..=0.85).contains(&w) {
                    continue;
                }
                let Some(Some(s)) = sections.get_mut(bone) else { continue };
                let distance = v.pos.distance_squared(s.body.position);
                let half = 0.5 * s.body.size.y.abs();
                if !distance.is_finite() || distance > (half + s.body.size.x.abs()).powi(2) {
                    continue;
                }
                // Do not approximate vertices shared across three or four bones.
                if !v.bones.iter().zip(&v.weights).any(|(&k, &u)| k == s.parent && (u + w - 1.).abs() < 1e-4) {
                    continue;
                }
                // Keep actual skin weights at the rim, including vertices
                // near the capsule caps. They must not change the centre
                // and mass response of the original physical section.
                for (j, slot) in s.support.iter_mut().enumerate() {
                    let axis = j / 2;
                    let beyond = if j % 2 == 0 { v.pos[axis] < slot[axis] } else { v.pos[axis] > slot[axis] };
                    if slot[3] == 0. || beyond {
                        *slot = v.pos.extend(w).to_array();
                    }
                }
                if distance > half * half {
                    continue;
                }
                s.lo = s.lo.min(v.pos);
                s.hi = s.hi.max(v.pos);
                s.sum += w;
                s.count += 1;
            }
        }
        sections.into_iter().enumerate().filter_map(|(bone, data)| {
            let s = data?;
            if s.count < 3 {
                return None;
            }
            Some(RootSection {
                bone,
                parent: s.parent,
                center: (s.lo + s.hi) * 0.5,
                radius: s.lo.distance(s.hi) * 0.5,
                weight: s.sum / s.count as f32,
                support: s.support,
            })
        }).collect()
    }
}

impl Model {
    /// Only immutable mesh data is needed on the GPU transfer thread.
    pub(crate) fn preview_copy(&self) -> Self {
        Self {
            name: self.name.clone(),
            path: self.path.clone(),
            vertices: self.vertices.clone(),
            extra_uvs: self.extra_uvs.clone(),
            indices: self.indices.clone(),
            materials: self.materials.clone(),
            // The deformation shader indexes the full resolved weight vector.
            // Keep slots (including group and material morphs) in source order.
            bones: self.bones.iter().map(|b|Bone{pos:b.pos,..Default::default()}).collect(),
            morphs: self.morphs.iter().map(|m|Morph{
                offsets:m.offsets.clone(), panel:m.panel, kind:m.kind,
                uvs:m.uvs.clone(), ..Default::default()
            }).collect(),
            ..Default::default()
        }
    }

    pub fn display_group_count(&self) -> usize {
        self.display_slots.as_ref().map_or(self.groups.len(), Vec::len)
    }
    pub fn display_group(&self, index: usize) -> Option<&DisplayGroup> {
        let slot = match &self.display_slots {
            Some(slots) => *slots.get(index)?,
            None => index,
        };
        self.groups.get(slot)
    }
}

impl DisplayGroup {
    pub fn ordered_members(&self) -> impl Iterator<Item = DisplayMember> + '_ {
        let fallback = self.members.is_empty().then_some(self);
        self.members.iter().copied().chain(fallback.into_iter().flat_map(|g| {
            g.bones.iter().copied().map(DisplayMember::Bone)
                .chain(g.faces.iter().copied().map(DisplayMember::Face))
        }))
    }
}

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Body {
    pub name: String,
    pub bone: Option<usize>,
    pub group: u8,
    pub mask: u16,
    pub shape: u8,
    pub size: Vec3,
    pub position: Vec3,
    pub rotation: Vec3,
    pub mass: f32,
    pub linear_drag: f32,
    pub angular_drag: f32,
    pub restitution: f32,
    pub friction: f32,
    pub mode: u8,
}

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct JointLimit {
    pub name: String,
    pub kind: u8,
    pub a: usize,
    pub b: usize,
    pub position: Vec3,
    pub rotation: Vec3,
    pub lower: Vec3,
    pub upper: Vec3,
    pub angle_min: Vec3,
    pub angle_max: Vec3,
    pub linear_spring: Vec3,
    pub angular_spring: Vec3,
}

impl JointLimit {
    pub(crate) fn supported(&self) -> bool {
        matches!(self.kind, 0..=2)
    }
}

impl Model {
    pub(crate) fn import_notice(&self, english: bool) -> Option<String> {
        if self.missing_x_materials.is_empty() {
            let list=self.missing_images();
            let other=self.joint_notice(english);
            if list.is_empty(){return other}
            let hint=list.iter().take(4).map(|x|x.as_str()).collect::<Vec<_>>().join(", ");
            let mut message=if english{format!("{} · Missing texture files ({})  {hint}",self.name,list.len())}
                else{format!("{}　テクスチャが{}件見つかりません　{hint}",self.name,list.len())};
            if let Some(note)=other{message.push('\n');message.push_str(&note);}
            return Some(message)
        }
        let names = self.missing_x_materials.join(", ");
        Some(if english {
            format!("{} · Using default material for missing X materials ({names})", self.name)
        } else {
            format!("{}　材質「{names}」が見つからないため標準材質で表示します", self.name)
        })
    }

    /// Keep non-simulated PMX connections available for the editor overlay.
    pub(crate) fn joint_notice(&self, english: bool) -> Option<String> {
        let counts = self.display_joint_counts;
        if counts == [0; 4] {
            return None;
        }
        let labels = [
            "ConeTwist",
            "Slider",
            "Hinge",
            if english { "Unknown" } else { "種類不明" },
        ];
        let formats = labels
            .into_iter()
            .zip(counts)
            .filter(|&(_, n)| n > 0)
            .map(|(label, n)| format!("{label} × {n}"))
            .collect::<Vec<_>>()
            .join(", ");
        Some(if english {
            format!(
                "{} · Display-only joints ({formats}) do not connect rigid bodies in simulation.",
                self.name
            )
        } else {
            format!(
                "{} のジョイント（{formats}）は表示のみで、物理演算では剛体を接続しません。",
                self.name
            )
        })
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Impulse {
    pub rigid: usize,
    pub local: bool,
    pub linear: Vec3,
    pub angular: Vec3,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Vertex {
    pub pos: Vec3,
    pub normal: Vec3,
    pub uv: Vec2,
    pub bones: [usize; 4],
    pub weights: [f32; 4],
    pub edge_scale: f32,
    pub skin: Skin,
}

#[derive(Clone, Copy, Debug, Default)]
pub enum Skin {
    #[default]
    Linear,
    Sdef {
        center: Vec3,
        half: Vec3,
    },
    Qdef,
}

#[derive(Clone, Debug)]
pub struct Material {
    pub name: String,
    /// No MeshMaterialList entry was supplied. The editor's fallback
    /// surface and the material reported by the X loader to an FX differ.
    pub(crate) implicit_x: bool,
    pub(crate) unresolved: Option<std::sync::Arc<images::Missing>>,
    pub edge_color: Vec4,
    pub edge_size: f32,
    pub tint: Vec4,
    pub sphere_tint: Vec4,
    pub toon_tint: Vec4,
    pub tint_add: Vec4,
    pub sphere_tint_add: Vec4,
    pub toon_tint_add: Vec4,
    pub sphere_mode: u8,
    pub toon: Option<PathBuf>,
    pub shared_toon: u8,
    /// PMD slot 0xff and PMX individual index -1 explicitly disable toon shading.
    /// Preview copies must preserve this even when the source layout is omitted.
    pub neutral_toon: bool,
    pub cast_ground: bool,
    pub cast_shadow: bool,
    pub receive_shadow: bool,
    pub diffuse: Vec4,
    pub ambient: Vec3,
    pub specular: Vec3,
    pub power: f32,
    pub texture: Option<PathBuf>,
    pub sphere: Option<PathBuf>,
    pub sphere_add: bool,
    pub count: u32,
    pub edge: bool,
    pub double_sided: bool,
}
impl Default for Material {
    fn default() -> Self {
        Self {
            name: String::new(),
            unresolved: None,
            implicit_x: false,
            edge_color: Vec4::W,
            edge_size: 1.,
            tint: Vec4::ONE,
            sphere_tint: Vec4::ONE,
            toon_tint: Vec4::ONE,
            tint_add: Vec4::ZERO,
            sphere_tint_add: Vec4::ZERO,
            toon_tint_add: Vec4::ZERO,
            sphere_mode: 0,
            toon: None,
            shared_toon: 255,
            neutral_toon: false,
            cast_ground: true,
            cast_shadow: true,
            receive_shadow: true,
            diffuse: Vec4::ZERO,
            ambient: Vec3::ZERO,
            specular: Vec3::ZERO,
            power: 0.,
            texture: None,
            sphere: None,
            sphere_add: false,
            count: 0,
            edge: false,
            double_sided: false,
        }
    }
}

#[test]
fn mmd_accessory_shadow_marker_is_not_an_opacity_cutoff() {
    let mut mat = Material::default();
    for alpha in [0.3, 0.58, 0.979, 0.98, 0.981, 1.] {
        mat.diffuse.w = alpha;
        for cast in [false, true] {
            mat.cast_shadow = cast;
            assert_eq!(mat.casts_mmd_shadow(true), alpha != 0.98);
            assert_eq!(mat.casts_mmd_shadow(false), cast);
        }
    }
}

impl Material {
    // PMD and X use the authored 0.98 opacity as an opt-out from ZPlot.
    // Test it before multiplying by animated opacity or texture alpha.
    // PMX has its own shadow bits, independent of the opacity value.
    pub(crate) fn casts_mmd_shadow(&self, accessory: bool) -> bool {
        if accessory { self.diffuse.w != 0.98 } else { self.cast_shadow }
    }

    // PMD and MMD's X accessories can combine two image names in one field.
    // Resolve each independently so a missing reflection never hides the paint.
    fn load_mmd_maps(&mut self, root: &Path, names: &str) {
        for path in names.split('*').map(str::trim).filter(|s| !s.is_empty()) {
            let lower = path.to_ascii_lowercase();
            if lower.ends_with(".sph") || lower.ends_with(".spa") {
                self.sphere_add = lower.ends_with(".spa");
                self.sphere = texture(root, path);
                let mode = if self.sphere_add { 2 } else { 1 };
                self.sphere_mode = if self.sphere.is_some() { mode } else { 0 };
                if self.sphere.is_none() {
                    self.missing(1, path, mode);
                }
            } else {
                self.texture = texture(root, path);
                if self.texture.is_none() {
                    self.missing(0, path, 0);
                }
            }
        }
    }
}

/// Model-defined end of the on-screen bone. This is independent of the
/// transform parent (e.g. two arm bones can share one parent).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum BoneTail {
    #[default]
    None,
    Joint(usize),
    Offset(Vec3),
}

#[derive(Clone, Debug, Default)]
pub struct Bone {
    pub name: String,
    pub english_name: String,
    pub pos: Vec3,
    pub parent: Option<usize>,
    pub grant: Option<usize>,
    pub inherit_rotation: bool,
    pub inherit_position: bool,
    pub local_grant: bool,
    pub ratio: f32,
    pub axis: Option<Vec3>,
    pub local_axes: Option<(Vec3, Vec3)>,
    pub layer: i32,
    pub after_physics: bool,
    pub movable: bool,
    pub display_tail: BoneTail,
    pub auxiliary: bool,
    pub ik_link: bool,
    pub ik: Option<usize>,
    pub pmm_parent: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Morph {
    pub name: String,
    pub english_name: String,
    pub panel: u8,
    pub offsets: Vec<(usize, Vec3)>,
    pub kind: u8,
    pub members: Vec<(usize, f32)>,
    pub bone_offsets: Vec<(usize, Vec3, Quat)>,
    pub uvs: Vec<(usize, Vec4)>,
    pub materials: Vec<MaterialDelta>,
}
// English names never replace the channel identifiers used by PMM, VMD,
// presets, selection sets, or motion keys. Match both spellings in either UI.
fn alias_contains(name: &str, query: &str) -> bool {
    query.is_empty()
        || name
            .as_bytes()
            .windows(query.len())
            .any(|part| part.eq_ignore_ascii_case(query.as_bytes()))
}
macro_rules! display_names{
    ($($kind:ty),+) => {$(
        impl $kind{
            pub fn label(&self,english:bool)->&str{
                let alias=self.english_name.trim();
                if english&&!alias.is_empty(){alias}else{&self.name}
            }
            pub fn matches(&self,query:&str)->bool{
                let needle=query.trim();
                alias_contains(&self.name,needle)||alias_contains(&self.english_name,needle)
            }
        }
    )+}
}
display_names!(Model, Bone, Morph, DisplayGroup);

// Normalize the filter once per search. Keep source names and motion IDs intact.
pub(crate) fn scene_query(s: &str) -> String {
    icu_normalizer::ComposingNormalizer::new_nfkc()
        .normalize(s.trim())
        .trim()
        .to_lowercase()
}

fn scene_contains(name: &str, normalized: &str) -> bool {
    if normalized.is_empty() || name.is_ascii() {
        return alias_contains(name, normalized);
    }
    let name = icu_normalizer::ComposingNormalizer::new_nfkc().normalize(name);
    alias_contains(&name, normalized)
        || (name.chars().any(|c| !c.is_ascii() && c.is_uppercase())
            && name.to_lowercase().contains(normalized))
}

macro_rules! scene_names {
    ($($kind:ty),+) => {$(
        impl $kind {
            pub(crate) fn scene_matches(&self, normalized: &str) -> bool {
                scene_contains(&self.name, normalized)
                    || scene_contains(&self.english_name, normalized)
            }
        }
    )+}
}
scene_names!(Model, Bone, Morph);

impl Model {
    /// Only bone offsets and rigid-body impulses can feed the simulation.
    /// Follow group and flip references in both cases, including nested
    /// groups. Walk iteratively because a project can contain cycles.
    pub(crate) fn visual_morph(&self, name: &str) -> bool {
        if !self.has_bone_morphs && self.impulses.is_empty() {
            return true;
        }
        let mut roots = self.morphs.iter().enumerate()
            .filter_map(|(i, m)| (m.name == name).then_some(i));
        let mut pending = Vec::new();
        let mut seen = Vec::new();
        let mut found = false;
        while let Some(i) = pending.pop().or_else(|| roots.next()) {
            let Some(m) = self.morphs.get(i) else { return false };
            found = true;
            if matches!(m.kind, 2 | 10) || !m.bone_offsets.is_empty()
                || self.impulses.iter().any(|(id, _)| *id == i)
            {
                return false;
            }
            if !m.members.is_empty() {
                if seen.is_empty() {
                    seen.resize(self.morphs.len(), false);
                }
                if !std::mem::replace(&mut seen[i], true) {
                    pending.extend(m.members.iter().map(|&(member, _)| member));
                }
            }
        }
        found
    }

    pub(crate) fn scene_file_matches(&self, normalized: &str) -> bool {
        self.path
            .file_name()
            .is_some_and(|name| scene_contains(&name.to_string_lossy(), normalized))
    }
    /// Start on the root of the largest connected skeleton. PMX can list
    /// children before parents and can include independent helper trees.
    pub(crate) fn root_bone(&self) -> Option<&Bone> {
        let mut roots = self.bones.iter().enumerate().filter(|(_, b)| b.parent.is_none());
        let (mut first, main) = roots.next()?;
        let Some(second) = roots.next() else { return Some(main) };
        // The validated hierarchy is parent-first. Accumulate each subtree
        // exactly once in reverse, without recursion or relying on labels.
        let mut sizes = vec![1usize; self.bones.len()];
        for &i in self.hierarchy.iter().rev() {
            if let Some(parent) = self.bones[i].parent {
                sizes[parent] += sizes[i];
            }
        }
        for (i, _) in std::iter::once(second).chain(roots) {
            if sizes[i] > sizes[first] { first = i; }
        }
        Some(&self.bones[first])
    }

    pub(crate) fn bone_source(&self, index: usize) -> &str {
        self.pmm_bone_names
            .get(&index)
            .map_or(&self.bones[index].name, String::as_str)
    }
    pub(crate) fn face_source(&self, index: usize) -> &str {
        self.pmm_face_names
            .get(&index)
            .map_or(&self.morphs[index].name, String::as_str)
    }
    pub(crate) fn distinguish_channels(&mut self) {
        fn distinguish(mut labels: Vec<&mut String>) -> std::collections::BTreeMap<usize, String> {
            use std::collections::{BTreeMap, HashSet};
            let mut reserved = labels.iter().map(|s| s.to_string()).collect::<HashSet<_>>();
            let mut seen = HashSet::new();
            let mut original = BTreeMap::new();
            for (i, label) in labels.drain(..).enumerate() {
                if seen.insert(label.clone()) {
                    continue;
                }
                let mut numbered = format!("{label} [{i}]");
                while !reserved.insert(numbered.clone()) {
                    numbered.push('′');
                }
                original.insert(i, std::mem::replace(label, numbered));
            }
            original
        }
        self.pmm_bone_names = distinguish(self.bones.iter_mut().map(|b| &mut b.name).collect());
        self.pmm_face_names = distinguish(self.morphs.iter_mut().map(|m| &mut m.name).collect());
    }
    pub fn bone_label<'a>(&'a self, name: &'a str, english: bool) -> &'a str {
        if !english {
            return name;
        }
        self.bones
            .iter()
            .find(|item| item.name == name)
            .map_or(name, |item| item.label(true))
    }
    pub fn face_label<'a>(&'a self, name: &'a str, english: bool) -> &'a str {
        if !english {
            return name;
        }
        self.morphs
            .iter()
            .find(|item| item.name == name)
            .map_or(name, |item| item.label(true))
    }
}
#[derive(Clone, Debug)]
pub struct MaterialDelta {
    pub target: Option<usize>,
    pub add: bool,
    pub diffuse: Vec4,
    pub specular: Vec3,
    pub power: f32,
    pub ambient: Vec3,
    pub edge_color: Vec4,
    pub edge_size: f32,
    pub tint: Vec4,
    pub sphere_tint: Vec4,
    pub toon_tint: Vec4,
}

#[derive(Clone, Debug, Default)]
pub struct Ik {
    /// Controller bone, in model order.
    pub target: usize,
    pub effector: usize,
    pub links: Vec<usize>,
    pub limits: Vec<Option<(Vec3, Vec3)>>,
    pub iterations: u32,
    /// Maximum step in radians.
    pub angle: f32,
}

pub(crate) fn pmd_digest(bytes: &[u8]) -> Option<[u8; 32]> {
    // A single Windows BCryptHash call has a 32-bit byte count. Use the
    // same slice-based implementation for every source and platform.
    use sha2::Digest;
    Some(sha2::Sha256::digest(bytes).into())
}

pub fn load(path: &Path) -> Result<Model> {
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= MAX_BYTES, "モデルファイルが大きすぎます");
    let file = path.canonicalize()?;
    let root = file.parent().context("モデルフォルダーがありません")?;
    let mut model = Model {
        name: file
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        path: path.to_path_buf(),
        ..Model::default()
    };
    let mut reader = Binary {
        rest: &bytes,
        utf8: false,
    };
    if bytes.starts_with(b"Pmd") {
        reader.pmd(root, &mut model).context("PMD の読み込み")?;
        model.pmd_layout.as_mut().unwrap().digest = pmd_digest(&bytes);
    } else if bytes.starts_with(b"PMX ") {
        reader.pmx(root, &mut model).context("PMX の読み込み")?;
    } else if bytes.starts_with(b"xof ") {
        read_x(&bytes, root, &mut model).context("X ファイルの読み込み")?;
    } else {
        bail!("PMD、PMX、または X ファイルを選択してください");
    }
    validate(&mut model)?;
    model.root_sections = model.compute_root_sections();
    model.limb_surfaces = model.compute_limb_surfaces();
    model.distinguish_channels();
    Ok(model)
}

fn validate(model: &mut Model) -> Result<()> {
    let mut remaining = model.indices.len();
    for material in &model.materials {
        let count = material.count as usize;
        ensure!(count % 3 == 0 && count <= remaining, "材質の面数が不正です");
        remaining -= count;
    }
    ensure!(remaining == 0, "材質の割り当てがない面があります");
    let count = model.bones.len();
    // Parents need not precede their children in a PMX. Reject cycles without
    // recursive calls, even when the parent chain is extremely long.
    let mut state = vec![0; count];
    let mut path = Vec::new();
    for i in 0..count {
        let mut at = Some(i);
        while let Some(j) = at {
            ensure!(j < count && state[j] != 1, "ボーンの親子関係が不正です");
            if state[j] == 2 {
                break;
            }
            state[j] = 1;
            path.push(j);
            at = model.bones[j].parent;
        }
        model.hierarchy.extend(path.drain(..).rev());
        at = Some(i);
        while let Some(j) = at {
            if state[j] == 2 {
                break;
            }
            state[j] = 2;
            at = model.bones[j].parent;
        }
    }
    for (i, chain) in model.iks.iter().enumerate() {
        ensure!(
            chain.target < count
                && chain.effector < count
                && chain.links.iter().all(|&i| i < count),
            "IK のボーン番号が範囲外です"
        );
        ensure!(
            chain.angle.is_finite() && chain.iterations <= 1_000_000,
            "IK 設定が不正です"
        );
        model.bones[chain.target].ik = Some(i);
        for &link in &chain.links {
            model.bones[link].ik_link = true;
        }
        if !model.pmx {
            model.bones[chain.target].pmm_parent = true;
        }
    }
    if model.pmx {
        model.deform_order = (0..count).collect();
        model.deform_order.sort_by_key(|&i| {
            let b = &model.bones[i];
            (b.after_physics, b.layer, i)
        });
        // Additive group edges have a dependency order; flip slots overwrite
        // one recipient and are intentionally evaluated in source order.
        let mut incoming = vec![0; model.morphs.len()];
        for morph in model.morphs.iter().filter(|m| m.kind == 0) {
            for &(i, _) in &morph.members {
                if model.morphs[i].kind == 0 {
                    incoming[i] += 1;
                }
            }
        }
        let mut ready: std::collections::VecDeque<usize> = model
            .morphs
            .iter()
            .enumerate()
            .filter_map(|(i, m)| (m.kind == 0 && incoming[i] == 0).then_some(i))
            .collect();
        while let Some(i) = ready.pop_front() {
            model.morph_order.push(i);
            for &(target, _) in &model.morphs[i].members {
                if model.morphs[target].kind != 0 {
                    continue;
                }
                incoming[target] -= 1;
                if incoming[target] == 0 {
                    ready.push_back(target)
                }
            }
        }
    } else {
        model.deform_order = model
            .hierarchy
            .iter()
            .copied()
            .filter(|&i| model.bones[i].ik.is_some())
            .collect();
    }
    for v in &mut model.vertices {
        let mut sum = 0.;
        for i in 0..4 {
            if v.weights[i] <= 0. || v.bones[i] >= count {
                v.bones[i] = 0;
                v.weights[i] = 0.;
            }
            sum += v.weights[i];
        }
        if sum == 0. {
            v.weights[0] = 1.;
        } else if sum != 1. {
            for weight in &mut v.weights {
                *weight /= sum;
            }
        }
    }
    Ok(())
}

impl Binary<'_> {
    fn v2(&mut self) -> Result<Vec2> {
        Ok(Vec2::new(self.f32()?, self.f32()?))
    }
    fn v3(&mut self) -> Result<Vec3> {
        Ok(Vec3::new(self.f32()?, self.f32()?, self.f32()?))
    }
    fn v4(&mut self) -> Result<Vec4> {
        Ok(Vec4::new(
            self.f32()?,
            self.f32()?,
            self.f32()?,
            self.f32()?,
        ))
    }
    fn triangles(&mut self, width: u8, model: &mut Model) -> Result<()> {
        let count = self.count(MAX_INDICES, width as usize)?;
        ensure!(count % 3 == 0, "ポリゴンが三角形ではありません");
        model.indices.reserve(count);
        for _ in 0..count {
            model
                .indices
                .push(self.vertex(width, model.vertices.len())?);
        }
        Ok(())
    }

    fn pmd(&mut self, root: &Path, model: &mut Model) -> Result<()> {
        let len = self.rest.len();
        model.pmd_layout = Some(PmdLayout {
            english: len,
            toons: len,
            bodies: len,
            end: len,
            ..Default::default()
        });
        self.take(3)?;
        ensure!(self.f32()? == 1.0, "未対応の PMD バージョン");
        let name = self.fixed(20)?;
        if !name.is_empty() {
            model.name = name;
        }
        model.comment = self.fixed(256)?;
        let n = self.count(MAX_VERTICES, 38)?;
        model.vertices.reserve(n);
        for _ in 0..n {
            let pos = self.v3()?;
            let normal = self.v3()?;
            let uv = self.v2()?;
            let bones = [self.u16()? as usize, self.u16()? as usize, 0, 0];
            let w = self.u8()?.min(100) as f32 * 0.01;
            let edge_scale = if self.u8()? == 0 { 1. } else { 0. };
            model.vertices.push(Vertex {
                pos,
                normal,
                uv,
                bones,
                weights: [w, 1. - w, 0., 0.],
                edge_scale,
                skin: Skin::Linear,
            });
        }
        self.triangles(2, model)?;
        for _ in 0..self.count(MAX_TABLE, 70)? {
            let diffuse = self.v4()?;
            let power = self.f32()?;
            let specular = self.v3()?;
            let ambient = self.v3()?;
            let shared_toon = self.u8()?;
            model.pmd_layout.as_mut().unwrap().slots.push(shared_toon);
            let edge = self.u8()? != 0;
            let count = self.u32()?;
            let paths = self.fixed(20)?;
            let mut material = Material {
                name: format!("材質 {}", model.materials.len() + 1),
                shared_toon,
                neutral_toon: shared_toon == u8::MAX,
                diffuse,
                power,
                specular,
                ambient,
                edge,
                count,
                double_sided: diffuse.w < 1.,
                cast_shadow: diffuse.w != 0.98,
                ..Default::default()
            };
            material.load_mmd_maps(root, &paths);
            model.materials.push(material);
        }
        let mut twists = vec![];
        for _ in 0..self.u16()? {
            let name = self.fixed(20)?;
            let parent = self.u16()?;
            let tail = self.u16()? as usize;
            let kind = self.u8()?;
            let ref_id = self.u16()? as usize;
            if kind == 8 {
                twists.push((model.bones.len(), tail));
            }
            model.bones.push(Bone {
                name,
                pos: self.v3()?,
                parent: (parent != u16::MAX).then_some(parent as usize),
                grant: match kind {
                    5 => Some(ref_id),
                    9 => Some(tail),
                    _ => None,
                },
                inherit_rotation: matches!(kind, 5 | 9),
                ratio: if kind == 5 { 1. } else { ref_id as f32 / 100. },
                movable: matches!(kind, 1 | 2),
                // PMD uses 0 for no tail. The twist follower (9) stores
                // its rotation source here, not a drawing destination.
                display_tail: if kind != 9 && tail != 0 && tail != u16::MAX as usize {
                    BoneTail::Joint(tail)
                } else {
                    BoneTail::None
                },
                auxiliary: matches!(kind, 3 | 6 | 7 | 9),
                pmm_parent: matches!(kind, 1 | 2),
                ..Default::default()
            });
        }
        for (i, tail) in twists {
            if let Some(t) = model.bones.get(tail) {
                model.bones[i].axis = (t.pos - model.bones[i].pos).try_normalize();
            }
        }
        for _ in 0..self.u16()? {
            let target = self.u16()? as usize;
            let effector = self.u16()? as usize;
            let length = self.u8()?;
            let iterations = self.u16()? as u32;
            let angle = self.f32()?;
            let mut links = Vec::new();
            for _ in 0..length {
                links.push(self.u16()? as usize);
            }
            model.iks.push(Ik {
                target,
                effector,
                limits: links
                    .iter()
                    .map(|&id| {
                        model.bones.get(id).and_then(|b| {
                            (b.name.contains("ひざ") || b.name.contains('膝'))
                                .then_some((Vec3::X * -std::f32::consts::PI, Vec3::ZERO))
                        })
                    })
                    .collect(),
                links,
                iterations,
                angle,
            });
        }
        // PMD indexes facial offsets through its base rather than the mesh.
        let mut base = Vec::new();
        for _ in 0..self.u16()? {
            let name = self.fixed(20)?;
            let size = self.count(MAX_VERTICES, 16)?;
            let kind = self.u8()?;
            if kind == 0 {
                model.has_base = true;
                model.pmm_base = Some(name);
                base.reserve(size);
                for _ in 0..size {
                    base.push(self.vertex(4, n)? as usize);
                    self.take(12)?;
                }
            } else {
                let mut offsets = Vec::with_capacity(size);
                for _ in 0..size {
                    let id = self.vertex(4, base.len())? as usize;
                    offsets.push((base[id], self.v3()?));
                }
                model.morphs.push(Morph {
                    name,
                    panel: kind,
                    offsets,
                    kind: 1,
                    ..Default::default()
                });
            }
        }
        // The original short PMD format can end before any of the
        // display tables, English labels, toon textures or physics blocks.
        if self.rest.is_empty() {
            return Ok(());
        }
        let mut face = DisplayGroup {
            name: "表情".into(),
            english_name: "Expressions".into(),
            ..Default::default()
        };
        for _ in 0..self.u8()? {
            let id = (self.u16()? as usize).wrapping_sub(usize::from(model.has_base));
            if id < model.morphs.len() && !face.faces.contains(&id) {
                face.members.push(DisplayMember::Face(id));
                face.faces.push(id)
            }
        }
        let groups = self.u8()? as usize;
        model.pmm_displays = groups + 2 + usize::from(model.has_base || !model.morphs.is_empty());
        for _ in 0..groups {
            model.groups.push(DisplayGroup {
                name: self.fixed(50)?.trim().into(),
                ..Default::default()
            });
        }
        let mut shown = std::collections::HashSet::new();
        for _ in 0..self.count(MAX_TABLE, 3)? {
            let bone = self.u16()? as usize;
            let group = (self.u8()? as usize).wrapping_sub(1);
            if let Some(g) = model.groups.get_mut(group)
                && bone < model.bones.len()
                && shown.insert((group, bone))
            {
                g.members.push(DisplayMember::Bone(bone));
                g.bones.push(bone)
            }
        }
        let mut slots = Vec::with_capacity(groups + 1);
        if !face.faces.is_empty() {
            slots.push(model.groups.len());
            model.groups.push(face);
        }
        slots.extend((0..groups).filter(|&i| !model.groups[i].bones.is_empty()));
        model.display_slots = Some(slots);
        let layout = model.pmd_layout.as_mut().unwrap();
        layout.has_display = true;
        layout.groups = groups;
        layout.english = len - self.rest.len();
        if self.rest.is_empty() {
            return Ok(());
        }
        if self.u8()? != 0 {
            model.english_name = self.fixed(20)?;
            model.english_comment = self.fixed(256)?;
            for b in &mut model.bones {
                b.english_name = self.fixed(20)?;
            }
            // The English table omits both the base morph and the synthetic
            // expression category appended after the display group records.
            for f in &mut model.morphs {
                f.english_name = self.fixed(20)?;
            }
            for g in &mut model.groups[..groups] {
                g.english_name = self.fixed(50)?.trim().into();
            }
        }
        layout.toons = len - self.rest.len();
        if self.rest.is_empty() {
            return Ok(());
        }
        for slot in 0..10 {
            let file = self.fixed(100)?;
            let local = texture(root, &file);
            // The material slot is an index into the PMD path table. A
            // table entry can name any common toon or explicitly be blank.
            let shared = shared_toon_index(&file).unwrap_or(255);
            for (mat, &source) in model.materials.iter_mut().zip(&layout.slots) {
                if source == slot {
                    mat.toon = local.clone();
                    mat.shared_toon = shared;
                    if mat.toon.is_none()&&!file.is_empty(){mat.missing(2,&file,0)}
                }
            }
        }
        layout.bodies = len - self.rest.len();
        if !self.rest.is_empty() {
            self.dynamics(model, true, 2, 4)?
        }
        model.pmd_layout.as_mut().unwrap().end = len - self.rest.len();
        Ok(())
    }
}

impl Binary<'_> {
    fn dynamics(&mut self, m: &mut Model, legacy: bool, bi: u8, ri: u8) -> Result<()> {
        let center = m
            .bones
            .iter()
            .find(|b| b.name == "センター")
            .map_or(Vec3::ZERO, |b| b.pos);
        let nb = self.count(65_536, if legacy { 83 } else { 69 + bi as usize })?;
        for _ in 0..nb {
            let name = if legacy {
                self.fixed(20)?
            } else {
                self.name()?
            };
            let id = if legacy {
                match self.u16()? {
                    65535 => -1,
                    b => b as i32,
                }
            } else {
                self.index(bi)?
            };
            ensure!(
                (-1..m.bones.len() as i32).contains(&id),
                "剛体 {name} のボーン番号が不正です"
            );
            let bone = (id >= 0).then_some(id as usize);
            let group = self.u8()?;
            let mask = self.u16()?;
            let shape = self.u8()?;
            let size = self.v3()?.abs();
            let mut position = self.v3()?;
            if legacy {
                position += bone.map_or(center, |k| m.bones[k].pos)
            }
            m.bodies.push(Body {
                name,
                bone,
                group,
                mask,
                shape,
                size,
                position,
                rotation: self.v3()?,
                mass: self.f32()?,
                linear_drag: self.f32()?,
                angular_drag: self.f32()?,
                restitution: self.f32()?,
                friction: self.f32()?,
                mode: self.u8()?,
            });
        }
        for _ in 0..self.count(65_536, if legacy { 124 } else { 105 + ri as usize * 2 })? {
            let name = if legacy {
                self.fixed(20)?
            } else {
                self.name()?
            };
            let kind = if legacy { 0 } else { self.u8()? };
            let a = self.index(ri)?;
            let b = self.index(ri)?;
            ensure!(
                (-1..nb as i32).contains(&a) && (-1..nb as i32).contains(&b),
                "ジョイント {name} の剛体番号が不正です"
            );
            let joint = JointLimit {
                name,
                kind,
                a: a as usize,
                b: b as usize,
                position: self.v3()?,
                rotation: self.v3()?,
                lower: self.v3()?,
                upper: self.v3()?,
                angle_min: self.v3()?,
                angle_max: self.v3()?,
                linear_spring: self.v3()?,
                angular_spring: self.v3()?,
            };
            if !joint.supported() {
                m.display_joint_counts[usize::from(joint.kind - 3).min(3)] += 1;
            }
            m.joints.push(joint);
        }
        Ok(())
    }
    fn name(&mut self) -> Result<String> {
        let local = self.text()?;
        let other = self.text()?;
        Ok(if local.is_empty() { other } else { local })
    }
    fn channel_name(&mut self) -> Result<(String, String)> {
        let local = self.text()?;
        let english = self.metadata()?;
        let name = if local.is_empty() {
            english.clone()
        } else {
            local
        };
        Ok((name, english))
    }

    fn pmx(&mut self, root: &Path, model: &mut Model) -> Result<()> {
        model.pmx = true;
        self.take(4)?;
        let version = self.f32()?;
        ensure!(
            (version - 2.).abs() < 0.001 || (version - 2.1).abs() < 0.001,
            "未対応の PMX {version}"
        );
        let size = self.u8()? as usize;
        ensure!(size >= 8, "PMX ヘッダーが短すぎます");
        let g = self.take(size)?;
        ensure!(
            g[0] <= 1 && g[1] <= 4 && g[2..8].iter().all(|&w| matches!(w, 1 | 2 | 4)),
            "不正な PMX ヘッダーです"
        );
        self.utf8 = g[0] == 1;
        model.utf8_pmx = self.utf8;
        let (vi, ti, mi, bi, fi, ri) = (g[2], g[3], g[4], g[5], g[6], g[7]);
        let name = self.metadata()?;
        model.english_name = self.metadata()?;
        if !name.is_empty() {
            model.name = name;
        } else if !model.english_name.is_empty() {
            model.name.clone_from(&model.english_name);
        }
        model.comment = self.metadata()?;
        model.english_comment = self.metadata()?;
        let n = self.count(MAX_VERTICES, 37 + bi as usize + g[1] as usize * 16)?;
        model.vertices.reserve(n);
        for _ in 0..n {
            let mut v = Vertex {
                pos: self.v3()?,
                normal: self.v3()?,
                uv: self.v2()?,
                ..Vertex::default()
            };
            if g[1] > 0 {
                let mut channels = [Vec4::ZERO; 4];
                for uv in &mut channels[..g[1] as usize] {
                    *uv = self.v4()?;
                }
                model.extra_uvs.push(channels);
            }
            let kind = self.u8()?;
            let count = match kind {
                0 => 1,
                1 | 3 => 2,
                2 | 4 => 4,
                _ => bail!("未対応の PMX ウェイト種別です ({kind})"),
            };
            for index in &mut v.bones[..count] {
                *index = self.index(bi)? as usize;
            }
            match count {
                1 => v.weights[0] = 1.,
                2 => {
                    let w = self.f32()?.clamp(0., 1.);
                    v.weights = [w, 1. - w, 0., 0.];
                    if kind == 3 {
                        v.skin = Skin::Sdef {
                            center: self.v3()?,
                            half: (self.v3()? - self.v3()?) * 0.5,
                        };
                    }
                }
                _ => {
                    for w in &mut v.weights {
                        *w = self.f32()?.clamp(0., 1.);
                    }
                }
            }
            if kind == 4 {
                v.skin = Skin::Qdef;
            }
            v.edge_scale = self.f32()?;
            model.vertices.push(v);
        }
        self.triangles(vi, model)?;
        let mut textures = Vec::new();
        let mut names = Vec::new();
        for _ in 0..self.count(MAX_TABLE, 4)? {
            let file=self.text()?;
            textures.push(texture(root, &file));
            names.push(file);
        }
        for _ in 0..self.count(MAX_TABLE, 80)? {
            let name = self.name()?;
            let diffuse = self.v4()?;
            let specular = self.v3()?;
            let power = self.f32()?;
            let ambient = self.v3()?;
            let flags = self.u8()?;
            let edge_color = self.v4()?;
            let edge_size = self.f32()?;
            let id = self.index(ti)?;
            let texture = textures.get(id as usize).cloned().flatten();
            let sphere_id = self.index(ti)?;
            let mode = self.u8()?;
            let sphere = match mode {
                1 | 2 | 3 => textures.get(sphere_id as usize).cloned().flatten(),
                _ => None,
            };
            let mut toon_id = -1;
            let (toon, shared_toon, neutral_toon) = match self.u8()? {
                0 => {
                    toon_id = self.index(ti)?;
                    let image = textures.get(toon_id as usize).cloned().flatten();
                    (image, u8::MAX, toon_id == -1)
                }
                1 => {
                    let id = self.u8()?;
                    ensure!(id < 10, "不正な共有トゥーン番号です");
                    (None, id, false)
                }
                _ => bail!("不正なトゥーン指定です"),
            };
            self.text()?;
            let mut material=Material::default();
            for (slot,entry) in [id,if (1..=3).contains(&mode){sphere_id}else{-1},toon_id].into_iter().enumerate(){
                if let Some(None)=textures.get(entry as usize){material.missing(slot,&names[entry as usize],mode);}
            }
            model.materials.push(Material {
                unresolved:material.unresolved,
                diffuse,
                specular,
                power,
                ambient,
                texture,
                sphere,
                sphere_add: mode == 2,
                name,
                edge_color,
                edge_size,
                shared_toon,
                toon,
                neutral_toon,
                sphere_mode: mode,
                cast_ground: flags & 2 != 0,
                cast_shadow: flags & 4 != 0,
                receive_shadow: flags & 8 != 0,
                count: self.u32()?,
                edge: flags & 0x10 != 0,
                double_sided: flags & 1 != 0,
                ..Default::default()
            });
        }
        for target in 0..self.count(MAX_TABLE, 28)? {
            let (name, english_name) = self.channel_name()?;
            let pos = self.v3()?;
            let parent = self.index(bi)?;
            let layer = self.u32()? as i32;
            let flags = self.u16()?;
            let display_tail = if flags & 1 != 0 {
                match self.index(bi)? {
                    i if i >= 0 => BoneTail::Joint(i as usize),
                    _ => BoneTail::None,
                }
            } else {
                // Some PMX files use NaN for an undefined display tip. Only
                // this guide can be omitted. Pose data must remain finite.
                let mut component = || self.u32().map(f32::from_bits);
                let offset = Vec3::new(component()?, component()?, component()?);
                if offset.is_finite() {
                    BoneTail::Offset(offset)
                } else {
                    BoneTail::None
                }
            };
            let (grant, ratio) = if flags & 0x300 != 0 {
                let i = self.index(bi)?;
                ((i >= 0).then_some(i as usize), self.f32()?)
            } else {
                (None, 0.)
            };
            let axis = if flags & 0x400 != 0 {
                self.v3()?.try_normalize()
            } else {
                None
            };
            let local_axes = if flags & 0x800 != 0 {
                Some((self.v3()?, self.v3()?))
            } else {
                None
            };
            if flags & 0x2000 != 0 {
                self.take(4)?;
            }
            if flags & 0x20 != 0 {
                let effector = self.index(bi)? as usize;
                let iterations = self.u32()?;
                let angle = self.f32()?;
                let mut links = Vec::new();
                let mut limits = Vec::new();
                for _ in 0..self.count(MAX_TABLE, bi as usize + 1)? {
                    links.push(self.index(bi)? as usize);
                    limits.push(if self.u8()? != 0 {
                        Some((self.v3()?, self.v3()?))
                    } else {
                        None
                    });
                }
                model.iks.push(Ik {
                    target,
                    effector,
                    links,
                    limits,
                    iterations,
                    angle,
                });
            }
            model.bones.push(Bone {
                name,
                english_name,
                pos,
                parent: (parent >= 0).then_some(parent as usize),
                grant,
                ratio,
                axis,
                local_axes,
                layer,
                ik: None,
                movable: flags & 4 != 0,
                display_tail,
                // PMX distinguishes visibility and user manipulation.
                auxiliary: flags & 0x18 != 0x18,
                ik_link: false,
                pmm_parent: flags & 0x1c == 0x1c || flags & 0x20 != 0,
                after_physics: flags & 0x1000 != 0,
                local_grant: flags & 0x80 != 0,
                inherit_rotation: flags & 0x100 != 0,
                inherit_position: flags & 0x200 != 0,
            });
        }
        // Preserve the original order even for non-vertex morphs so PMM
        // indices still select the intended entry.
        let num_morphs = self.count(MAX_TABLE, 14)?;
        for _ in 0..num_morphs {
            let (name, english_name) = self.channel_name()?;
            let panel = self.u8()?;
            let kind = self.u8()?;
            let stride = match kind {
                0 | 9 => fi as usize + 4,
                1 => vi as usize + 12,
                2 => bi as usize + 28,
                3..=7 => vi as usize + 16,
                8 => mi as usize + 113,
                10 => ri as usize + 25,
                _ => bail!("未対応のモーフ種別です ({kind})"),
            };
            let size = self.count(MAX_VERTICES, stride)?;
            let mut morph = Morph {
                name,
                english_name,
                panel,
                kind,
                ..Default::default()
            };
            if kind == 1 {
                morph.offsets.reserve(size);
                for _ in 0..size {
                    morph
                        .offsets
                        .push((self.vertex(vi, n)? as usize, self.v3()?));
                }
            } else if kind == 2 {
                model.has_bone_morphs = true;
                for _ in 0..size {
                    let i = self.index(bi)? as usize;
                    ensure!(i < model.bones.len(), "ボーンモーフの参照先が範囲外です");
                    let p = self.v3()?;
                    let q = Quat::from_array(self.v4()?.to_array());
                    let q = if q.length_squared() > 1e-12 && q.length_squared().is_finite() {
                        q.normalize()
                    } else {
                        Quat::IDENTITY
                    };
                    morph.bone_offsets.push((i, p, q));
                }
            } else if (3..=7).contains(&kind) {
                for _ in 0..size {
                    morph.uvs.push((self.vertex(vi, n)? as usize, self.v4()?))
                }
            } else if kind == 8 {
                for _ in 0..size {
                    let target = self.index(mi)?;
                    let delta = MaterialDelta {
                        target: (target >= 0).then_some(target as usize),
                        add: self.u8()? != 0,
                        diffuse: self.v4()?,
                        specular: self.v3()?,
                        power: self.f32()?,
                        ambient: self.v3()?,
                        edge_color: self.v4()?,
                        edge_size: self.f32()?,
                        tint: self.v4()?,
                        sphere_tint: self.v4()?,
                        toon_tint: self.v4()?,
                    };
                    // Parts split from a model can retain references to removed materials.
                    // Read the complete record, but only -1 may affect all materials.
                    if target == -1 || (target >= 0 && (target as usize) < model.materials.len()) {
                        morph.materials.push(delta);
                    } else if target >= 0 {
                        model.stale_material_index = true;
                    }
                }
            } else if kind == 10 {
                for _ in 0..size {
                    model.impulses.push((
                        model.morphs.len(),
                        Impulse {
                            rigid: self.index(ri)? as usize,
                            local: self.u8()? != 0,
                            linear: self.v3()?,
                            angular: self.v3()?,
                        },
                    ));
                }
            } else if kind == 0 || kind == 9 {
                for _ in 0..size {
                    let member = self.index(fi)? as usize;
                    ensure!(member < num_morphs, "モーフの参照先が範囲外です");
                    morph.members.push((member, self.f32()?));
                }
            } else {
                self.take(size * stride)?;
            }
            model.morphs.push(morph);
        }
        if self.rest.is_empty() {
            return Ok(());
        }
        let display_count = self.count(MAX_TABLE, 13)?;
        model.pmm_displays = display_count + usize::from(!model.morphs.is_empty());
        for _ in 0..display_count {
            let (name, english_name) = self.channel_name()?;
            let mut g = DisplayGroup {
                name,
                english_name,
                ..Default::default()
            };
            self.u8()?;
            let mut seen = std::collections::HashSet::new();
            for _ in 0..self.count(MAX_INDICES, 2)? {
                match self.u8()? {
                    0 => {
                        let idx = self.index(bi)? as usize;
                        let member = DisplayMember::Bone(idx);
                        if idx < model.bones.len() && seen.insert(member) {
                            g.members.push(member);
                            g.bones.push(idx)
                        }
                    }
                    1 => {
                        let idx = self.index(fi)? as usize;
                        let member = DisplayMember::Face(idx);
                        if idx < model.morphs.len() && seen.insert(member) {
                            g.members.push(member);
                            g.faces.push(idx)
                        }
                    }
                    kind => bail!("PMX の表示枠の種別が不正です ({kind})"),
                }
            }
            model.groups.push(g);
        }
        if model.groups.iter().any(|g| g.members.is_empty()) {
            model.display_slots = Some(
                model.groups.iter().enumerate()
                    .filter_map(|(i, g)| (!g.members.is_empty()).then_some(i))
                    .collect(),
            );
        }
        if !self.rest.is_empty() {
            self.dynamics(model, false, bi, ri)?
        }
        Ok(())
    }
}

#[cfg(test)]
mod metadata_tests {
    use super::*;
    #[test]
    fn pmd_no_toon_is_distinct_from_a_missing_texture() -> Result<()> {
        let mut bytes = b"Pmd".to_vec();
        bytes.extend(1f32.to_le_bytes());
        bytes.extend([0; 20 + 256 + 8]); // Name, comment, no vertices or indices.
        bytes.extend(3u32.to_le_bytes());
        for slot in [0xff, 0, 1] {
            bytes.extend([0; 44]); // Material colors and specular power.
            bytes.push(slot);
            bytes.extend([0; 25]); // Edge, index count, texture name.
        }
        bytes.extend([0; 6 + 6 + 1]); // No bones, IK, morphs, display or English entries.
        let end = bytes.len() + 10 * 100;
        bytes.extend(b"missing.bmp");
        bytes.resize(end - 9 * 100, 0);
        bytes.extend(b"toon02.bmp");
        bytes.resize(end, 0);
        let mut model = Model::default();
        Binary { rest: &bytes, utf8: false }.pmd(Path::new("."), &mut model)?;
        let preview = model.preview_copy();
        for m in [&model, &preview] {
            assert_eq!(m.materials[0].shared_toon, u8::MAX);
            assert_eq!(m.materials[1].shared_toon, u8::MAX);
            assert_eq!(m.materials[2].shared_toon, 1);
            assert_eq!(m.missing_images(), ["missing.bmp"]);
            assert!(m.materials[0].white_toon_fallback());
            assert!(m.materials[1].white_toon_fallback());
            assert!(!m.materials[2].white_toon_fallback());
            assert!(m.materials[0].neutral_toon);
            assert!(!m.materials[1].neutral_toon);
            assert!(!m.materials[2].neutral_toon);
        }
        assert!(!Material::default().neutral_toon);
        let mut other = Material::default();
        other.missing(0, "paint.png", 0);
        other.missing(1, "map.sph", 1);
        assert!(!other.white_toon_fallback());
        Ok(())
    }

    #[test]
    fn pmx_no_toon_is_distinct_from_shared_and_missing_textures() -> Result<()> {
        for width in [1u8, 2, 4] {
            let mut bytes = b"PMX ".to_vec();
            bytes.extend(2f32.to_le_bytes());
            bytes.extend([8, 1, 0, 1, width, 1, 1, 1, 1]);
            bytes.extend([0; 24]); // Four empty strings, no vertices or indices.
            let missing = b"missing-individual-toon.bmp";
            bytes.extend(1u32.to_le_bytes());
            bytes.extend((missing.len() as u32).to_le_bytes());
            bytes.extend(missing);
            bytes.extend(3u32.to_le_bytes());
            for (shared, index) in [(0, -1i32), (0, 0), (1, 7)] {
                bytes.extend([0; 8 + 44 + 1 + 20]); // Names, colors, flags and edge.
                bytes.extend(vec![0xff; 2 * width as usize]); // No diffuse or sphere texture.
                bytes.extend([0, shared]);
                let size = if shared == 1 { 1 } else { width as usize };
                bytes.extend(&index.to_le_bytes()[..size]);
                bytes.extend([0; 8]); // Empty memo and no triangles.
            }
            bytes.extend([0; 20]); // Bones, morphs, display frames, rigid bodies and joints.
            let mut model = Model::default();
            Binary { rest: &bytes, utf8: false }.pmx(Path::new("."), &mut model)?;
            assert_eq!(model.missing_images(), ["missing-individual-toon.bmp"]);
            for m in [&model, &model.preview_copy()] {
                assert!(m.materials[0].white_toon_fallback());
                assert!(m.materials[1].white_toon_fallback());
                assert!(!m.materials[2].white_toon_fallback());
                assert!(m.materials[0].neutral_toon);
                assert!(!m.materials[1].neutral_toon);
                assert!(!m.materials[2].neutral_toon);
                assert_eq!(m.materials[2].shared_toon, 7);
            }
        }
        Ok(())
    }

    #[test]
    fn pmx_material_morph_keeps_valid_offsets_and_morph_slots() -> Result<()> {
        for width in [1u8, 2, 4] {
            let mut bytes = b"PMX ".to_vec();
            bytes.extend(2f32.to_le_bytes());
            bytes.extend([8, 1, 0, 1, 1, width, 1, 1, 1]);
            bytes.extend([0; 28]); // No metadata, geometry or textures.
            bytes.extend(1u32.to_le_bytes());
            bytes.extend([0; 8 + 44 + 1 + 20]); // One material.
            bytes.extend([255, 255, 0, 0, 255]);
            bytes.extend([0; 8 + 4]); // Empty memo, no triangles or bones.
            bytes.extend(3u32.to_le_bytes());
            let mut first = 0;
            for targets in [&[21i32][..], &[-2, 0, 1, -2], &[-1]] {
                bytes.extend([0; 8]);
                bytes.extend([4, 8]);
                bytes.extend((targets.len() as u32).to_le_bytes());
                for &target in targets {
                    bytes.extend(&target.to_le_bytes()[..width as usize]);
                    bytes.push(0);
                    if first == 0 { first = bytes.len(); }
                    bytes.extend([0; 112]);
                }
            }
            let end = bytes.len();
            bytes.extend([0; 12]); // Display frames, rigid bodies and joints.
            let parse = |rest: &[u8]| -> Result<Model> {
                let mut model = Model::default();
                Binary { rest, utf8: false }.pmx(Path::new("."), &mut model)?;
                Ok(model)
            };
            let model = parse(&bytes)?;
            assert_eq!(model.morphs.len(), 3);
            assert!(model.stale_material_index);
            assert!(model.morphs[0].materials.is_empty());
            assert_eq!(model.morphs[1].materials.len(), 1);
            assert_eq!(model.morphs[1].materials[0].target, Some(0));
            assert_eq!(model.morphs[2].materials.len(), 1);
            assert_eq!(model.morphs[2].materials[0].target, None);
            assert!(parse(&bytes[..end - 1]).is_err());
            bytes[first..first + 4].copy_from_slice(&f32::NAN.to_le_bytes());
            assert!(parse(&bytes).is_err());
        }
        Ok(())
    }

    #[test]
    fn pmx_ignores_only_invalid_display_tips() -> Result<()> {
        let mut bytes = b"PMX ".to_vec();
        bytes.extend(2f32.to_le_bytes());
        bytes.extend([8, 1, 0, 1, 1, 1, 1, 1, 1]);
        bytes.extend([0; 32]); // No metadata, geometry, images or materials.
        bytes.extend(3u32.to_le_bytes());
        let first_position = bytes.len() + 8;
        for tip in [[f32::NAN; 3], [1., f32::INFINITY, 2.], [0., 1., 0.]] {
            bytes.extend([0; 8 + 12]); // Names and bind position.
            bytes.push(0xff); // No parent.
            bytes.extend(0u32.to_le_bytes());
            bytes.extend(0x1eu16.to_le_bytes()); // Visible, movable and selectable.
            for v in tip {
                bytes.extend(v.to_le_bytes());
            }
        }
        bytes.extend([0; 16]); // Morphs, display frames, rigid bodies and joints.
        let parse = |rest: &[u8]| -> Result<Model> {
            let mut model = Model::default();
            Binary { rest, utf8: false }.pmx(Path::new("."), &mut model)?;
            Ok(model)
        };
        let model = parse(&bytes)?;
        assert_eq!(model.bones.len(), 3);
        assert!(model.bones[0].movable && !model.bones[0].auxiliary);
        assert_eq!(model.bones[0].display_tail, BoneTail::None);
        assert_eq!(model.bones[1].display_tail, BoneTail::None);
        assert_eq!(model.bones[2].display_tail, BoneTail::Offset(Vec3::Y));
        assert!(parse(&bytes[..bytes.len() - 17]).is_err());
        bytes[first_position..first_position + 4].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(parse(&bytes).is_err());
        Ok(())
    }

    #[test]
    fn scene_search_normalizes_names_and_only_the_file_name() {
        let model = Model {
            name: "ﾃｽﾄＡ".into(),
            english_name: "Däncer".into(),
            path: "parent/試作Ｂ.PMX".into(),
            ..Default::default()
        };
        let bone = Bone {
            name: "左足ＩＫ".into(),
            ..Default::default()
        };
        let face = Morph {
            english_name: "Blink".into(),
            ..Default::default()
        };
        assert!(model.scene_matches(&scene_query("  テストa　")));
        assert!(model.scene_matches(&scene_query("DÄN")));
        assert!(bone.scene_matches(&scene_query(" 足ik ")));
        assert!(face.scene_matches(&scene_query("ＢＬＩＮＫ")));
        assert!(model.scene_file_matches(&scene_query("試作b.pmx")));
        assert!(!model.scene_file_matches(&scene_query("parent")));
        assert!(!model.matches("テストa"));
    }

    #[test]
    fn pmd_and_pmx_headers_preserve_credits_with_damaged_text() -> Result<()> {
        let mut pmd = b"Pmd".to_vec();
        pmd.extend(1f32.to_le_bytes());
        let fixed = |dst: &mut Vec<u8>, data: &[u8], len: usize| {
            let end = dst.len() + len;
            dst.extend_from_slice(data);
            dst.resize(end, 0);
        };
        fixed(&mut pmd, b"Model", 20);
        fixed(&mut pmd, &SHIFT_JIS.encode("権利表記").0, 256);
        pmd.extend([0; 12]); // No geometry. Include one bone and base + visible morph.
        pmd.extend(1u16.to_le_bytes());
        fixed(&mut pmd, &SHIFT_JIS.encode("頭").0, 20);
        pmd.extend(u16::MAX.to_le_bytes());
        pmd.extend([0; 17]); // Tail, type, grant and bind position.
        pmd.extend(0u16.to_le_bytes());
        pmd.extend(2u16.to_le_bytes());
        for (name, kind) in [("base", 0), ("笑い", 1)] {
            fixed(&mut pmd, &SHIFT_JIS.encode(name).0, 20);
            pmd.extend(0u32.to_le_bytes());
            pmd.push(kind);
        }
        pmd.extend([1, 1, 0, 1]);
        fixed(&mut pmd, &SHIFT_JIS.encode("身体").0, 50);
        pmd.extend(1u32.to_le_bytes());
        pmd.extend([0, 0, 1]);
        pmd.push(1);
        fixed(&mut pmd, b"English Name", 20);
        fixed(&mut pmd, b"credit\x81", 256);
        fixed(&mut pmd, b"Head", 20);
        fixed(&mut pmd, b"Smile", 20);
        fixed(&mut pmd, b"Body", 50);
        let verify = |m: &Model| {
            assert_eq!(m.bone_label("頭", true), "Head");
            assert_eq!(m.bone_label("不明", true), "不明");
            assert_eq!(m.face_label("笑い", false), "笑い");
            assert_eq!(m.face_label("笑い", true), "Smile");
            assert!(m.groups[0].matches("oDY") && m.groups[0].matches("身体"));
            assert!(m.bones[0].matches("head") && m.morphs[0].matches("笑"));
        };
        let mut m = Model::default();
        Binary {
            rest: &pmd,
            utf8: false,
        }
        .pmd(Path::new("."), &mut m)?;
        assert_eq!(m.comment, "権利表記");
        assert_eq!(m.english_name, "English Name");
        assert_eq!(m.english_comment, "credit\u{fffd}");
        verify(&m);
        assert_eq!(m.display_group_count(), 2);
        assert_eq!(m.display_group(0).unwrap().faces, [0]);
        assert_eq!(m.display_group(1).unwrap().english_name, "Body");
        for utf8 in [true, false] {
            let mut pmx = b"PMX ".to_vec();
            pmx.extend(2f32.to_le_bytes());
            pmx.extend([8, utf8 as u8, 0, 1, 1, 1, 1, 1, 1]);
            let field = |pmx: &mut Vec<u8>, text: &str| {
                let mut bytes = if utf8 {
                    text.as_bytes().to_vec()
                } else {
                    text.encode_utf16().flat_map(u16::to_le_bytes).collect()
                };
                if text == "クレジット" {
                    bytes.push(0xff)
                }
                pmx.extend((bytes.len() as u32).to_le_bytes());
                pmx.extend(bytes);
            };
            for text in ["モデル", "Name", "クレジット", "Credits"] {
                field(&mut pmx, text)
            }
            pmx.extend([0; 16]); // Empty geometry, textures and materials.
            pmx.extend(1u32.to_le_bytes());
            field(&mut pmx, "頭");
            field(&mut pmx, "Head");
            pmx.extend([0; 12]);
            pmx.push(255);
            pmx.extend([0; 18]); // Layer, flags, tail.
            pmx.extend(1u32.to_le_bytes());
            field(&mut pmx, "笑い");
            field(&mut pmx, "Smile");
            pmx.extend([1, 1, 0, 0, 0, 0]);
            pmx.extend(2u32.to_le_bytes());
            field(&mut pmx, "身体");
            field(&mut pmx, "Body");
            pmx.extend([0; 5]); // Empty frame retained for metadata.
            field(&mut pmx, "混合");
            field(&mut pmx, "Mixed");
            pmx.push(0);
            pmx.extend(4u32.to_le_bytes());
            pmx.extend([1, 0, 0, 0, 1, 0, 0, 255]); // Face, bone, duplicate, invalid.
            pmx.extend([0; 8]); // Bodies, joints.
            let mut m = Model::default();
            Binary {
                rest: &pmx,
                utf8: false,
            }
            .pmx(Path::new("."), &mut m)?;
            assert_eq!(m.utf8_pmx, utf8);
            assert_eq!(m.name, "モデル");
            assert_eq!(m.english_name, "Name");
            assert_eq!(m.comment, "クレジット\u{fffd}");
            assert_eq!(m.english_comment, "Credits");
            assert_eq!(m.display_group_count(), 1);
            let group = m.display_group(0).unwrap();
            assert_eq!(group.bones, [0]);
            assert_eq!(group.faces, [0]);
            assert_eq!(group.members, [DisplayMember::Face(0), DisplayMember::Bone(0)]);
            verify(&m);
        }
        Ok(())
    }
}
// In a compressed X file the overall size includes the 16-byte X header.
// MSZIP starts a fresh DEFLATE stream at each CK marker, but back-references
// may still reach into the preceding 32 KiB. Keep that history in the output.
fn expand_x(data: &[u8]) -> Result<Vec<u8>> {
    use miniz_oxide::inflate::{
        TINFLStatus,
        core::{DecompressorOxide, decompress, inflate_flags::TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF},
    };
    let mut input = Binary { rest: data, utf8: false };
    let total = input.u32()?.checked_sub(16).context("圧縮 X の全体サイズが不正です")? as usize;
    let mut out = Vec::new();
    let mut decoder = DecompressorOxide::new();
    while !input.rest.is_empty() {
        let size = input.u16()? as usize;
        let packed = input.u16()? as usize;
        let block = input.take(packed)?;
        let deflate = block.strip_prefix(b"CK").context("圧縮 X の MSZIP ヘッダーが不正です")?;
        let start = out.len();
        ensure!(
            size <= 32 * 1024 && size <= total - start,
            "圧縮 X のブロックサイズが不正です（位置 {start}）"
        );
        // Don't reserve the file's untrusted declared length up front.
        out.try_reserve(size).context("圧縮 X の展開用メモリを確保できません")?;
        out.resize(start + size, 0);
        decoder.init();
        let (state, used, written) = decompress(
            &mut decoder, deflate, &mut out, start, TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF,
        );
        ensure!(
            state == TINFLStatus::Done && used == deflate.len() && written == size,
            "圧縮 X の MSZIP データを展開できません（位置 {start}）"
        );
    }
    ensure!(out.len() == total, "圧縮 X の展開サイズが一致しません");
    Ok(out)
}

#[cfg(feature = "mme-runtime")]
pub(crate) fn x_surface(bytes: &[u8], root: &Path) -> Result<Material> {
    let mut model = Model::default();
    read_x(bytes, root, &mut model)?;
    model.materials.into_iter().next().context("X ファイルに材質がありません")
}

fn read_x(bytes: &[u8], root: &Path, model: &mut Model) -> Result<()> {
    ensure!(
        bytes.len() >= 16 && bytes.starts_with(b"xof ") && matches!(&bytes[12..16], b"0032" | b"0064"),
        "X ファイルのヘッダーが不正です"
    );
    let format = &bytes[8..12];
    let expanded;
    let data = if matches!(format, b"tzip" | b"bzip") {
        expanded = expand_x(&bytes[16..])?;
        expanded.as_slice()
    } else {
        &bytes[16..]
    };
    let decoded;
    let input = match format {
        b"txt " | b"tzip" => {
            decoded = x_string(data);
            XInput::Text(&decoded)
        }
        b"bin " | b"bzip" => XInput::Binary {
            reader: Binary { rest: data, utf8: false },
            wide: &bytes[12..16] == b"0064",
            remaining: 0,
            floats: false,
        },
        _ => bail!("X ファイルの形式を確認してください（txt、bin、tzip、bzip に対応）"),
    };
    let mut parser = XParser {
        input,
        root,
        named: Default::default(),
        references: Vec::new(),
    };
    parser.frames(model, 0)?;
    ensure!(!model.indices.is_empty(), "X ファイルに面がありません");
    // A .x mesh may refer to a material declared later in the file.
    for (slot, name) in parser.references {
        let material = &mut model.materials[slot];
        if let Some(resolved) = parser.named.get(&name) {
            let count = material.count;
            material.clone_from(resolved);
            material.count = count;
        } else if model.missing_x_materials.len() < 10 {
            model.missing_x_materials.push(name.into_owned());
        }
    }
    Ok(())
}

fn x_string(bytes: &[u8]) -> Cow<'_, str> {
    match std::str::from_utf8(bytes) {
        Ok(s) => Cow::Borrowed(s.trim_matches(['\0', '\u{feff}'])),
        Err(_) => SHIFT_JIS.decode(bytes.strip_suffix(&[0]).unwrap_or(bytes)).0,
    }
}

enum XToken<'a> {
    Text(Cow<'a, str>),
    Index(u32),
    Value(f32),
}

enum XInput<'a> {
    Text(&'a str),
    Binary { reader: Binary<'a>, wide: bool, remaining: usize, floats: bool },
}

impl<'a> XInput<'a> {
    fn bytes_left(&self) -> usize {
        match self {
            Self::Text(rest) => rest.len(),
            Self::Binary { reader, .. } => reader.rest.len(),
        }
    }

    // Read packed arrays directly. Large binary stages never become a second
    // text file in memory and floating-point values don't round-trip via strings.
    fn token(&mut self) -> Result<XToken<'a>> {
        let rest = match self {
            Self::Text(rest) => rest,
            Self::Binary { reader, wide, remaining, floats } => loop {
                if *remaining != 0 {
                    *remaining -= 1;
                    return Ok(if !*floats {
                        XToken::Index(reader.u32()?)
                    } else if *wide {
                        XToken::Value(f64::from_le_bytes(reader.take(8)?.try_into()?) as f32)
                    } else {
                        XToken::Value(reader.f32()?)
                    });
                }
                if reader.rest.is_empty() {
                    return Ok(XToken::Text(Cow::Borrowed("")));
                }
                let id = reader.u16()?;
                let word = match id {
                    1 | 2 => {
                        let n = reader.count(65_536, 1)?;
                        return Ok(XToken::Text(x_string(reader.take(n)?)));
                    }
                    3 => return Ok(XToken::Index(reader.u32()?)),
                    5 => {
                        reader.take(16)?;
                        continue;
                    }
                    6 | 7 => {
                        *floats = id == 7;
                        *remaining = reader.count(16_000_000, if *floats && *wide { 8 } else { 4 })?;
                        continue;
                    }
                    10 => "{",
                    11 => "}",
                    31 => "template",
                    0 | 12..=20 | 40..=52 => continue,
                    _ => bail!("X ファイルのバイナリトークンが不正です ({id})"),
                };
                return Ok(XToken::Text(Cow::Borrowed(word)));
            },
        };
        loop {
            *rest = rest
                .trim_start_matches(|c: char| c.is_ascii_whitespace() || c == ',' || c == ';');
            let s = *rest;
            if s.starts_with("//") || s.starts_with('#') {
                *rest = s.split_once('\n').map_or("", |(_, tail)| tail);
            } else if let Some(comment) = s.strip_prefix("/*") {
                *rest = comment
                    .split_once("*/")
                    .context("コメントの終端がありません")?
                    .1;
            } else if let Some(quoted) = s.strip_prefix('"') {
                let (name, tail) = quoted.split_once('"').context("文字列の終端がありません")?;
                *rest = tail;
                return Ok(XToken::Text(Cow::Borrowed(name)));
            } else {
                let len = if s.starts_with(['{', '}']) {
                    1
                } else {
                    s.find(|c: char| c.is_ascii_whitespace() || matches!(c, ',' | ';' | '{' | '}'))
                        .unwrap_or(s.len())
                };
                *rest = &s[len..];
                return Ok(XToken::Text(Cow::Borrowed(&s[..len])));
            }
        }
    }
}

struct XParser<'a> {
    input: XInput<'a>,
    root: &'a Path,
    named: std::collections::HashMap<Cow<'a, str>, Material>,
    references: Vec<(usize, Cow<'a, str>)>,
}

impl<'a> XParser<'a> {
    fn next(&mut self) -> Result<Cow<'a, str>> {
        match self.input.token()? {
            XToken::Text(word) => Ok(word),
            _ => bail!("X ファイルのブロック名が不正です"),
        }
    }
    fn value(&mut self) -> Result<f32> {
        let number = match self.input.token()? {
            XToken::Text(s) => s.parse::<f32>()?,
            XToken::Value(v) => v,
            XToken::Index(n) => n as f32,
        };
        ensure!(number.is_finite(), "X ファイルに無効な数値があります");
        Ok(number)
    }
    fn v3(&mut self) -> Result<Vec3> {
        Ok(Vec3::new(self.value()?, self.value()?, self.value()?))
    }
    fn number(&mut self, max: usize) -> Result<usize> {
        let n = match self.input.token()? {
            XToken::Text(s) => s.parse::<usize>()?,
            XToken::Index(n) => n as usize,
            XToken::Value(_) => bail!("X ファイルのインデックスは整数で指定してください"),
        };
        ensure!(
            n <= max,
            "X ファイルの要素数またはインデックスが範囲外です ({n})"
        );
        Ok(n)
    }
    fn block(&mut self) -> Result<Cow<'a, str>> {
        let name = self.next()?;
        if name == "{" {
            return Ok(Cow::Borrowed(""));
        }
        ensure!(self.next()? == "{", "ブロックの開始が不正です ({name})");
        Ok(name)
    }
    fn skip(&mut self) -> Result<()> {
        let mut depth = 1;
        while depth > 0 {
            let XToken::Text(word) = self.input.token()? else { continue };
            match word.as_ref() {
                "" => bail!("X ファイルが途中で切れています"),
                "{" => depth += 1,
                "}" => depth -= 1,
                _ => {}
            }
        }
        Ok(())
    }

    fn frames(&mut self, model: &mut Model, depth: usize) -> Result<()> {
        ensure!(depth <= 64, "X ファイルの階層が深すぎます");
        let first = model.vertices.len();
        let mut transform = None;
        loop {
            match self.next()?.as_ref() {
                "{" => self.skip()?,
                "" if depth == 0 => break,
                "}" if depth != 0 => break,
                "" | "}" => bail!("X ファイルのブロックが不正です"),
                "template" => {
                    self.block()?;
                    self.skip()?;
                }
                "Material" => {
                    self.material()?;
                }
                "Frame" => {
                    self.block()?;
                    self.frames(model, depth + 1)?;
                }
                "FrameTransformMatrix" => {
                    self.block()?;
                    let mut cells = [0.; 16];
                    for cell in &mut cells {
                        *cell = self.value()?;
                    }
                    self.skip()?;
                    // X row-vector matrices map directly to glam's column storage.
                    transform = Some(glam::Mat4::from_cols_array(&cells));
                }
                "Mesh" => {
                    self.block()?;
                    self.mesh(model)?;
                }
                _ => {
                    self.block()?;
                    self.skip()?;
                }
            }
        }
        if let Some(matrix) = transform {
            let det = matrix.determinant();
            ensure!(
                det.is_finite() && det != 0.,
                "X ファイルの変換行列が不正です"
            );
            let normal = matrix.inverse().transpose();
            for v in &mut model.vertices[first..] {
                v.pos = matrix.transform_point3(v.pos);
                let direction = normal.transform_vector3(v.normal);
                ensure!(v.pos.is_finite() && direction.is_finite(), "X ファイルの変換結果が不正です");
                v.normal = direction.normalize_or(Vec3::NEG_Z);
            }
        }
        Ok(())
    }

    fn material(&mut self) -> Result<Material> {
        let name = self.block()?;
        let mut m = Material {
            name: if name.is_empty() { "材質".into() } else { name.to_string() },
            diffuse: Vec4::new(self.value()?, self.value()?, self.value()?, self.value()?),
            power: self.value()?,
            specular: self.v3()?,
            ambient: self.v3()?,
            double_sided: true,
            ..Material::default()
        };
        // Opaque-caster policy for soft shadows. MMD's ZPlot instead uses
        // the keyed accessory switch and tests opacity at each pixel.
        m.cast_shadow = m.diffuse.w >= 0.999;
        loop {
            let key = self.next()?;
            if key == "}" {
                break;
            }
            self.block()?;
            if key.eq_ignore_ascii_case("TextureFilename") {
                let filename = self.next()?;
                m.load_mmd_maps(self.root, &filename);
            }
            self.skip()?;
        }
        if !name.is_empty() {
            self.named.insert(name, m.clone());
        }
        Ok(m)
    }

    fn materials(
        &mut self,
        faces: usize,
        list: &mut Vec<(Material, Option<Cow<'a, str>>)>,
    ) -> Result<Vec<usize>> {
        let n = self.number(MAX_TABLE)?;
        let assigned = self.number(faces)?;
        let mut ids = Vec::with_capacity(faces);
        for _ in 0..assigned {
            ids.push(self.number(n.saturating_sub(1))?);
        }
        ids.resize(faces, ids.first().copied().unwrap_or(0));
        loop {
            let word = self.next()?;
            if word == "}" {
                break;
            }
            ensure!(list.len() < MAX_TABLE, "材質数が多すぎます");
            match word.as_ref() {
                "Material" => list.push((self.material()?, None)),
                "{" => {
                    let name = self.next()?;
                    self.skip()?;
                    list.push((Self::fallback(), Some(name)));
                }
                _ => {
                    self.block()?;
                    self.skip()?;
                }
            }
        }
        Ok(ids)
    }

    fn fallback() -> Material {
        Material {
            name: "標準".into(),
            implicit_x: true,
            diffuse: Vec4::ONE,
            double_sided: true,
            ..Material::default()
        }
    }

    fn mesh(&mut self, model: &mut Model) -> Result<()> {
        let base = model.vertices.len();
        let n = self.number(MAX_VERTICES - base)?;
        ensure!(
            n > 0 && n <= self.input.bytes_left() / 6,
            "X ファイルの頂点数が不正です"
        );
        let mut vertices = Vec::with_capacity(n);
        for _ in 0..n {
            vertices.push(Vertex {
                pos: self.v3()?,
                ..Vertex::default()
            });
        }
        let count = self.number(MAX_INDICES / 3)?;
        ensure!(count <= self.input.bytes_left() / 8, "X ファイルの面数が不正です");
        let mut faces = Vec::with_capacity(count);
        let mut total = model.indices.len();
        for _ in 0..count {
            let corners = self.number(65_536)?;
            ensure!(corners >= 3, "面の頂点が不足しています");
            total += (corners - 2) * 3;
            ensure!(total <= MAX_INDICES, "X ファイルの面数が多すぎます");
            let mut face = Vec::with_capacity(corners);
            for _ in 0..corners {
                face.push(self.number(n - 1)?);
            }
            faces.push(face);
        }

        let mut list = Vec::new();
        let mut slots = None;
        let mut normals_supplied = false;
        let mut uv_splits = std::collections::HashMap::new();
        loop {
            let kind = self.next()?;
            if kind == "}" {
                break;
            }
            if kind == "Material" {
                ensure!(list.len() < MAX_TABLE, "材質数が多すぎます");
                list.push((self.material()?, None));
                continue;
            }
            self.block()?;
            match kind.as_ref() {
                "MeshTextureCoords" => {
                    let size = self.number(n)?;
                    for v in &mut vertices[..size] {
                        v.uv = Vec2::new(self.value()?, self.value()?);
                    }
                    self.skip()?;
                }
                "MeshMaterialList" => {
                    slots = Some(self.materials(count, &mut list)?);
                }
                "MeshNormals" => {
                    ensure!(!normals_supplied, "法線が重複しています");
                    let normal_count = self.number(MAX_VERTICES)?;
                    let mut normals = Vec::new();
                    for _ in 0..normal_count {
                        normals.push(self.v3()?.normalize_or_zero());
                    }
                    let assigned = self.number(count)?;
                    if assigned == 0 {
                        if normal_count == n {
                            for (v, normal) in vertices.iter_mut().zip(normals) {
                                v.normal = normal;
                            }
                            normals_supplied = true;
                        }
                    } else {
                        ensure!(
                            assigned == count && normal_count > 0,
                            "面と法線の数が一致しません"
                        );
                        // X has separate indices for normals. Split only on actual
                        // seams, and preserve the source vertex until UVs are read.
                        let mut first = vec![None; n];
                        let mut splits = std::collections::HashMap::new();
                        for face in &mut faces {
                            ensure!(self.number(65_536)? == face.len(), "面の法線数が不正です");
                            for id in face {
                                let k = self.number(normal_count - 1)?;
                                if *first[*id].get_or_insert(k) == k {
                                    vertices[*id].normal = normals[k];
                                } else {
                                    let index = *splits.entry((*id, k)).or_insert_with(|| {
                                        let mut v = vertices[*id];
                                        v.normal = normals[k];
                                        vertices.push(v);
                                        vertices.len() - 1
                                    });
                                    ensure!(
                                        base + vertices.len() <= MAX_VERTICES,
                                        "頂点数が多すぎます"
                                    );
                                    *id = index;
                                }
                            }
                        }
                        uv_splits = splits;
                        normals_supplied = true;
                    }
                    self.skip()?;
                }
                _ => self.skip()?,
            }
        }
        for ((source, _), target) in uv_splits {
            vertices[target].uv = vertices[source].uv;
        }
        let ids = slots.unwrap_or_else(|| vec![0; count]);
        // WPF emits only used slots, in the order they first appear. This
        // matters for translucent parts and for material numbers in the UI.
        let mut buckets = Vec::<Vec<u32>>::new();
        let mut order = Vec::new();
        let mut by_slot = vec![usize::MAX; ids.iter().copied().max().unwrap_or(0) + 1];
        for (face, slot) in faces.iter().zip(ids) {
            if by_slot[slot] == usize::MAX {
                by_slot[slot] = buckets.len();
                buckets.push(Vec::new());
                order.push(slot);
            }
            let id = by_slot[slot];
            // MMD accessories commonly use quads, with materials interleaved.
            let a = face[0];
            for pair in face[1..].windows(2) {
                let (b, c) = (pair[0], pair[1]);
                if !normals_supplied {
                    let ab = vertices[b].pos - vertices[a].pos;
                    let ac = vertices[c].pos - vertices[a].pos;
                    // Match the accessory loader's shared-vertex normals.
                    // A large triangle must not outweigh a narrow adjacent face.
                    let normal = ab.cross(ac).normalize_or_zero();
                    for i in [a, b, c] {
                        vertices[i].normal += normal;
                    }
                }
                buckets[id].extend([a, b, c].map(|i| (base + i) as u32));
            }
        }
        if !normals_supplied {
            for v in &mut vertices {
                v.normal = if v.normal.length_squared() > 1e-12 {
                    v.normal.normalize_or(Vec3::NEG_Z)
                } else {
                    Vec3::NEG_Z
                };
            }
        }
        model.vertices.extend(vertices);
        model.indices.reserve(total - model.indices.len());
        ensure!(order.len() + model.materials.len() <= MAX_TABLE, "材質数が多すぎます");
        for (slot, bucket) in order.into_iter().zip(buckets) {
            let (mut material, reference) = list.get_mut(slot)
                .map(std::mem::take)
                .unwrap_or_else(|| (Self::fallback(), None));
            if let Some(name) = reference {
                self.references.push((model.materials.len(), name));
            }
            material.count = bucket.len() as u32;
            model.materials.push(material);
            model.indices.extend(bucket);
        }
        Ok(())
    }
}

#[cfg(test)]
mod x_tests {
    use super::*;

    fn parse(data: &[u8]) -> Result<Model> {
        let mut m = Model::default();
        read_x(data, Path::new("."), &mut m)?;
        validate(&mut m)?;
        Ok(m)
    }

    fn compressed(bytes: &[u8]) -> Result<Vec<u8>> {
        use std::io::Write;
        let mut x = bytes[..16].to_vec();
        x[9..12].copy_from_slice(b"zip");
        x.extend((bytes.len() as u32).to_le_bytes());
        let mut stream = flate2::write::DeflateEncoder::new(Vec::new(), Default::default());
        stream.write_all(&bytes[16..])?;
        let deflate = stream.finish()?;
        x.extend(((bytes.len() - 16) as u16).to_le_bytes());
        x.extend(((deflate.len() + 2) as u16).to_le_bytes());
        x.extend(b"CK");
        x.extend(deflate);
        Ok(x)
    }

    #[test]
    fn x_compressed_text_preserves_history_and_checks_boundaries() -> Result<()> {
        let text = b"xof 0303txt 0032\nMesh {3;0;0;0;,1;0;0;,0;1;0;;1;3;0,1,2;;}";
        let mut x = compressed(text)?;
        assert_eq!(parse(&x)?.indices, parse(text)?.indices);
        assert!(parse(&x[..x.len() - 1]).is_err());
        x[24] = b'X';
        assert!(parse(&x).is_err());
        x[24] = b'C';
        x[16] += 1;
        assert!(parse(&x).is_err());
        x[20] += 1;
        assert!(parse(&x).is_err());

        // The second CK block copies six bytes from the first. Its stream
        // cannot be decoded independently or with a fresh zeroed dictionary.
        let mut blocks = compressed(b"xof 0303txt 00321;2;3;,")?;
        blocks[16..20].copy_from_slice(&30u32.to_le_bytes());
        blocks.extend(b"\x07\0\x06\0CK\x33\x84\x50\0");
        assert_eq!(expand_x(&blocks[16..])?, b"1;2;3;,1;2;3;,");
        Ok(())
    }

    #[test]
    fn x_binary_float_and_double_match_text_mesh() -> Result<()> {
        fn name(out: &mut Vec<u8>, value: &str) {
            out.extend(1u16.to_le_bytes());
            out.extend((value.len() as u32).to_le_bytes());
            out.extend(value.as_bytes());
        }
        let text = parse(b"xof 0303txt 0032\nMesh {3;0;0;0;,1;0;0;,0;1;0;;1;3;0,1,2;;}")?;
        for wide in [false, true] {
            let mut data = if wide { b"xof 0303bin 0064" } else { b"xof 0303bin 0032" }.to_vec();
            name(&mut data, "Mesh");
            name(&mut data, "小物");
            data.extend([10, 0, 3, 0, 3, 0, 0, 0, 7, 0, 9, 0, 0, 0]);
            for v in [0f32, 0., 0., 1., 0., 0., 0., 1., 0.] {
                if wide {
                    data.extend((v as f64).to_le_bytes());
                } else {
                    data.extend(v.to_le_bytes());
                }
            }
            data.extend(6u16.to_le_bytes());
            for n in [5u32, 1, 3, 0, 1, 2] {
                data.extend(n.to_le_bytes());
            }
            data.extend(11u16.to_le_bytes());
            let mesh = parse(&data)?;
            let packed = parse(&compressed(&data)?)?;
            assert_eq!(packed.indices, mesh.indices);
            assert_eq!(packed.vertices.len(), mesh.vertices.len());
            for (a, b) in packed.vertices.iter().zip(&mesh.vertices) {
                assert_eq!((a.pos, a.normal), (b.pos, b.normal));
            }
            assert_eq!(mesh.indices, text.indices);
            assert_eq!(mesh.vertices.len(), 3);
            for (v, expected) in mesh.vertices.iter().zip(&text.vertices) {
                assert_eq!((v.pos, v.normal), (expected.pos, expected.normal));
            }
            assert!(parse(&data[..data.len() - 4]).is_err());
        }
        assert!(parse(b"xof 0303bin 0064\x07\0\xff\xff\xff\xff").is_err());
        Ok(())
    }

    #[test]
    fn x_materials_split_paint_and_sphere_maps() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("M3WE-x-maps-{}", crate::project::guid()?));
        fs::create_dir(&dir)?;
        let root = dir.canonicalize()?;
        let paint = root.join("paint.tga");
        let reflection = root.join("light.SPH");
        fs::write(&paint, [1])?;
        fs::write(&reflection, [2])?;
        let mut model = Model::default();
        read_x(br#"xof 0303txt 0032
            Mesh { 4;0;0;0;,1;0;0;,1;1;0;,0;1;0;;
                3;3;0,1,2;,3;0,2,3;,3;0,3,1;;
                MeshMaterialList {3;3;0,1,2;;
                    Material a {1;1;1;1;;4;0;0;0;;0;0;0;;TextureFilename {"paint.tga*light.SPH";}}
                    Material b {1;1;1;1;;4;0;0;0;;0;0;0;;TextureFilename {"light.SPH";}}
                    Material c {1;1;1;1;;4;0;0;0;;0;0;0;;TextureFilename {"paint.tga*lost.spa";}}
                }
            }"#, &root, &mut model)?;
        let mats = &model.materials;
        assert_eq!(mats[0].texture.as_ref(), Some(&paint));
        assert!(mats[1].texture.is_none());
        for mat in &mats[..2] {
            assert_eq!(mat.sphere.as_ref(), Some(&reflection));
            assert_eq!(mat.sphere_mode, 1);
            assert!(!mat.sphere_add);
        }
        assert_eq!(mats[2].texture.as_ref(), Some(&paint));
        assert!(mats[2].sphere.is_none() && mats[2].sphere_add);
        assert_eq!(model.missing_images(), ["lost.spa"]);
        let light = root.join("lost.spa");
        fs::write(&light, [3])?;
        model.link_images(&images::Links::from([("lost.spa".into(), light.clone())]));
        assert_eq!(model.materials[2].sphere_mode, 2);
        assert_eq!(model.materials[2].sphere.as_ref(), Some(&light));
        assert!(model.missing_images().is_empty());
        for path in [light, paint, reflection] { fs::remove_file(path)?; }
        fs::remove_dir(dir)?;
        Ok(())
    }

    #[test]
    fn x_materials_resolve_late_in_face_order_with_fallback() -> Result<()> {
        let mesh = parse("xof 0303txt 0032\u{feff}
            Frame {
                Mesh { 4;0;0;0;,1;0;0;,1;1;0;,0;1;0;;
                    2;3;0,1,2;,3;0,2,3;;
                    MeshMaterialList {2;2;1,0;; {未定義} {ガラス}}
                }
                FrameTransformMatrix {1,0,0,0, 0,1,0,0, 0,0,1,0, 4,0,0,1;;}
            }
            Material ガラス {1;1;1;0.5;;0;0;0;0;;0;0;0;;}".as_bytes())?;
        assert_eq!(mesh.indices, [0, 1, 2, 0, 2, 3]);
        assert_eq!(mesh.vertices[0].pos.x, 4.);
        assert_eq!(mesh.materials.len(), 2);
        assert_eq!(mesh.materials[0].name, "ガラス");
        assert_eq!(mesh.materials[0].count, 3);
        assert!(!mesh.materials[0].cast_shadow);
        assert_eq!(mesh.materials[1].diffuse, Vec4::ONE);
        assert!(mesh.import_notice(false).unwrap().contains("未定義"));
        Ok(())
    }
}
