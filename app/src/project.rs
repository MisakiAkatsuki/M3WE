//! Editable M3WE documents contain animation and references, not model data.
use crate::model;
use crate::motion::{self, AccessoryKey, Actor, CameraKey, LightKey, Motion, Scene, ShadowKey};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

#[path = "project_thumbnail.rs"]
pub(crate) mod thumbnail;

const MAX_PROJECT: u64 = 256 << 20;
pub(crate) const MAX_ACTORS: usize = 510;
const VERSION: u32 = 2;
#[path = "project_repair.rs"]
pub(crate) mod repair;
#[path = "project_collect.rs"]
pub(crate) mod collect;
const SIGNATURE: &[u8; 8] = b"M3WE\r\n\x1a\n";
const HEADER: usize = 16;

#[cfg(target_os = "macos")]
pub(crate) fn guid() -> Result<String> {
    Ok(uuid::Uuid::new_v4().to_string())
}

#[cfg(windows)]
pub(crate) fn guid() -> Result<String> {
    // SAFETY: CoCreateGuid returns a new value and has no caller-owned inputs.
    let id = unsafe { windows::Win32::System::Com::CoCreateGuid() }?.to_u128();
    let h = format!("{id:032x}");
    Ok(format!(
        "{}-{}-{}-{}-{}",
        &h[..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..]
    ))
}

/// Stable actor identifiers for native documents and PMM reference matching.
pub(crate) fn actor_guid(raw: &str) -> Option<String> {
    if raw.len() != 36 || raw == "00000000-0000-0000-0000-000000000000" {
        return None;
    }
    raw.bytes().enumerate().all(|(i, c)| match i {
        8 | 13 | 18 | 23 => c == b'-',
        _ => c.is_ascii_hexdigit(),
    }).then(|| raw.to_ascii_lowercase())
}

pub(crate) fn scene_guids(scene: &Scene) -> Result<Vec<String>> {
    let mut used = HashSet::new();
    scene.actors.iter().map(|actor| {
        let existing = actor.model.actor_guid.as_deref().and_then(actor_guid);
        let id = match existing {
            Some(id) if !used.contains(&id) => id,
            _ => guid()?,
        };
        ensure!(used.insert(id.clone()), "モデルIDが重複しています");
        Ok(id)
    }).collect()
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    // The shell reads only the beginning of the zlib stream, even for assemblies.
    #[serde(default)]
    settings: Settings,
    #[serde(default,skip_serializing_if="Option::is_none")]
    assembly: Option<Box<Assembly>>,
    format: String,
    version: u32,
    width: u32,
    height: u32,
    end: u32,
    actors: Vec<Reference>,
    #[serde(default, skip_serializing_if = "crate::rig::Rig::can_omit")]
    rig: crate::rig::Rig,
    camera: Vec<CameraKey>,
    lights: Vec<LightKey>,
    #[serde(default)]
    shadows: Vec<ShadowKey>,
}

#[derive(Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct Assembly {
    timeline: crate::assembly::Manifest,
    scenes: std::collections::BTreeMap<u32, Box<Document>>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Reference {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    builtin: Option<String>,
    path: PathBuf,
    #[serde(default,skip_serializing_if="std::collections::BTreeMap::is_empty")]
    texture_links: crate::model::images::Links,
    motion: Motion,
    accessory: Vec<SavedAccessoryKey>,
}

// Older releases ignore extra fields on AccessoryKey, but reject them on
// Reference and Document. Keep the model slot and bone index in key.parent.
#[derive(Serialize, Deserialize)]
struct SavedAccessoryKey {
    #[serde(flatten)]
    key: AccessoryKey,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    parent_bone: Option<Box<SavedParentBone>>,
}

#[derive(Serialize, Deserialize)]
struct SavedParentBone {
    actor_id: String,
    name: String,
    unique: bool,
}

impl SavedAccessoryKey {
    fn capture_track(
        track: &[AccessoryKey], actors: &[Actor], ids: &[String],
    ) -> Result<Vec<Self>> {
        // A long attachment often has thousands of keys on a single bone.
        // Store its name and GUID only on the first use in this track.
        let mut recorded = HashSet::new();
        track.iter().map(|key| {
            if key.parent.is_some_and(|parent| recorded.insert(parent)) {
                Self::capture(key, actors, ids)
            } else {
                Ok(Self { key: key.clone(), parent_bone: None })
            }
        }).collect()
    }

    fn capture(key: &AccessoryKey, actors: &[Actor], ids: &[String]) -> Result<Self> {
        let parent_bone = if let Some((owner, bone)) = key.parent {
            let parent = actors.get(owner).filter(|a| bone < a.model.bones.len())
                .context("アクセサリの接続先が見つかりません")?;
            let name = parent.model.bone_source(bone);
            // Display labels have index suffixes for duplicate names. Those
            // suffixes are not stable when the source model is reordered.
            Some(Box::new(SavedParentBone {
                actor_id: ids[owner].clone(),
                name: name.to_owned(),
                unique: !name.trim().is_empty()
                    && !parent.model.pmm_bone_names.values().any(|s| s == name),
            }))
        } else {
            None
        };
        Ok(Self { key: key.clone(), parent_bone })
    }
}

fn restore_accessory_parents(
    tracks: &mut [Vec<SavedAccessoryKey>],
    actors: &[Actor],
    warnings: &mut Vec<String>,
) -> Result<()> {
    // Index each referenced model once, even for a long animated attachment.
    let mut indices = HashMap::new();
    let mut reported = HashSet::new();
    let mut restored = HashMap::new();
    for (track, saved) in tracks.iter_mut().enumerate()
        .flat_map(|(i, keys)| keys.iter_mut().map(move |key| (i, key)))
    {
        let Some((owner, bone)) = saved.key.parent else { continue };
        let model = &actors.get(owner).context("アクセサリの親モデルが見つかりません")?.model;
        let Some(binding) = &saved.parent_bone else {
            if let Some(&resolved) = restored.get(&(track, owner, bone)) {
                saved.key.parent = Some((owner, resolved));
                continue;
            }
            // Projects saved before parent names were recorded only have indices.
            ensure!(bone < model.bones.len(), "アクセサリの接続先が見つかりません");
            continue;
        };
        ensure!(
            model.actor_guid.as_deref() == Some(binding.actor_id.as_str()),
            "{} F のアクセサリの親モデルが保存時と異なります。追従先を再指定してください",
            saved.key.frame
        );
        let names = indices.entry(owner).or_insert_with(|| {
            let mut names = HashMap::new();
            for index in 0..model.bones.len() {
                names.entry(model.bone_source(index))
                    .and_modify(|entry| *entry = None)
                    .or_insert(Some(index));
            }
            names
        });
        let index = if binding.unique {
            names.get(binding.name.as_str()).copied().flatten()
        } else {
            // An already ambiguous name can never justify switching indices.
            (bone < model.bones.len() && model.bone_source(bone) == binding.name).then_some(bone)
        };
        let index = index.with_context(|| format!(
            "{} F のアクセサリの親ボーン「{} / {}」を特定できません。追従先を再指定してください",
            saved.key.frame, model.name, binding.name
        ))?;
        restored.insert((track, owner, bone), index);
        if index != bone {
            saved.key.parent = Some((owner, index));
            if reported.insert((owner, bone, index)) {
                warnings.push(format!(
                    "「{}」のボーン順が変わったため、アクセサリの追従先「{}」を名前で復元しました",
                    model.name, binding.name
                ));
            }
        }
    }
    Ok(())
}

pub(crate) fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

#[cfg(windows)]
fn local_drive(path: &Path) -> Result<()> {
    use std::path::{Component, Prefix};
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetDriveTypeW(root: *const u16) -> u32;
    }
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        bail!("ローカルドライブを指定してください");
    };
    let letter = match prefix.kind() {
        Prefix::Disk(c) | Prefix::VerbatimDisk(c) if c.is_ascii_alphabetic() => c,
        _ => bail!("ネットワークパスやデバイス名は指定できません"),
    };
    let root = [letter as u16, 58, 92, 0];
    // SAFETY: root is a NUL-terminated drive root, valid for the duration of this call.
    let kind = unsafe { GetDriveTypeW(root.as_ptr()) };
    ensure!(
        matches!(kind, 2 | 3 | 6),
        "ローカルドライブを指定してください"
    );
    Ok(())
}

#[cfg(target_os = "macos")]
fn local_mount(path: &Path) -> Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let name = std::ffi::CString::new(path.as_os_str().as_bytes())?;
    let mut fs = std::mem::MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: name is NUL-terminated and statfs initializes fs on success.
    if unsafe { libc::statfs(name.as_ptr(), fs.as_mut_ptr()) } != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    ensure!(unsafe { fs.assume_init() }.f_flags & libc::MNT_LOCAL as u32 != 0,
        "ローカルドライブを指定してください");
    Ok(())
}

// Check every component before resolving it. This rejects junctions leading to
// a share as well as UNC paths, mapped drives, device paths and NTFS streams.
pub(crate) fn local(path: &Path, new_file: bool) -> Result<PathBuf> {
    local_path(path,new_file,false)
}

fn local_path(path: &Path, new_file: bool, folder: bool) -> Result<PathBuf> {
    use std::path::Component;
    let full = std::path::absolute(path)?;
    #[cfg(windows)]
    local_drive(&full)?;
    #[cfg(target_os = "macos")]
    let full = {
        // /tmp and /var are system aliases. Don't follow any other symlink,
        // including links below these directories.
        ensure!(!full.starts_with("/net") && !full.starts_with("/Network"), "ネットワークパスは指定できません");
        if full.starts_with("/tmp") || full.starts_with("/var") {
            Path::new("/private").join(full.strip_prefix("/")?)
        } else { full }
    };
    #[cfg(target_os = "macos")]
    let mut mount = None;
    let mut current = PathBuf::new();
    for item in full.components() {
        current.push(item.as_os_str());
        let name = match item {
            Component::Normal(name) => name.to_str().context("ファイル名を読み取れません")?,
            Component::ParentDir => bail!("親フォルダー参照は使用できません"),
            _ => continue,
        };
        ensure!(
            !name.contains(':') && crate::asset_path::valid_ending(name, folder || current != full),
            "無効なファイル名です"
        );
        let info = match fs::symlink_metadata(&current) {
            Ok(data) => data,
            Err(e) if new_file && current == full && e.kind() == std::io::ErrorKind::NotFound => {
                break;
            }
            Err(e) => return Err(e).with_context(|| current.display().to_string()),
        };
        ensure!(!info.is_symlink(), "リンク先のファイルは使用できません");
        #[cfg(target_os = "macos")]
        {
            use std::os::unix::fs::MetadataExt;
            if mount != Some(info.dev()) {
                local_mount(&current)?;
                mount = Some(info.dev());
            }
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            ensure!(
                info.file_attributes() & 0x400 == 0,
                "再解析ポイントは使用できません"
            );
        }
        if current == full {
            if folder { ensure!(info.is_dir(), "フォルダーを指定してください"); }
            else { ensure!(info.is_file(), "ファイルを指定してください"); }
        }
    }
    Ok(full)
}

pub(crate) fn local_directory(path:&Path)->Result<PathBuf>{
    local_path(path,false,true)
}

pub fn toon_dir(path: &Path) -> Result<PathBuf> {
    let mut dir = None;
    for i in 1..=10 {
        let p = path.join(format!("toon{i:02}.bmp"));
        let f = local(&p, true)?;
        if f.is_file() {
            dir = Some(path.to_path_buf());
        }
    }
    dir.context("toon01.bmp ～ toon10.bmp のあるフォルダーを指定してください")
}

// Limit discovery to the open scene and its resolved models. In particular,
// never follow the original PMM path kept for a future round trip.
pub(crate) fn find_toon(source: Option<&Path>, actors: &[Actor]) -> Option<PathBuf> {
    let mut seen = HashSet::new();
    let mut slots = [false; 10];
    let models: Vec<_> = actors.iter().filter_map(|a| {
        let mut uses_common = false;
        for m in &a.model.materials {
            if let Some(slot) = slots.get_mut(m.shared_toon as usize) {
                *slot = true;
                uses_common = true;
            }
        }
        uses_common.then_some(a.model.path.as_path())
    }).collect();
    if models.is_empty() { return None; }
    for path in source.into_iter().chain(models) {
        let Some(parent) = path.parent().filter(|p| p.is_absolute()) else { continue };
        let mmd = parent.ancestors().find(|p| {
            p.file_name().is_some_and(|name| name.eq_ignore_ascii_case("UserFile"))
        }).and_then(Path::parent);
        for base in std::iter::once(parent).chain(mmd) {
            if base.parent().is_none() || !seen.insert(base) { continue; }
            let dir = base.join("Data");
            if let Ok(dir) = toon_dir(&dir)
                && slots.iter().enumerate().any(|(i, used)| {
                    let file = dir.join(format!("toon{:02}.bmp", i + 1));
                    *used && image::image_dimensions(file)
                        .is_ok_and(|(w, h)| (1..=8192).contains(&w) && (1..=8192).contains(&h))
                })
            {
                return Some(dir);
            }
        }
    }
    None
}

impl crate::export::Job {
    pub(crate) fn auto_toon(&self) -> bool {
        self.shared_toon.is_none() && !self.disable_auto_toon
    }

    pub(crate) fn toon_folder(&self) -> &Option<PathBuf> {
        if self.auto_toon() { &self.detected_toon } else { &self.shared_toon }
    }

    pub(crate) fn resolve_toon(&mut self, source: Option<&Path>, actors: &[Actor]) {
        self.detected_toon = if self.auto_toon() { find_toon(source, actors) } else { None };
    }
}

fn media_input(p: &Path) -> Result<()> {
    ensure!(
        p.is_absolute(),
        "メディアの参照先は絶対パスで指定してください"
    );
    local(p, true)?;
    Ok(())
}
fn mesh(path: &Path) -> Result<PathBuf> {
    ensure!(
        matches!(extension(path).as_str(), "pmd" | "pmx" | "x"),
        "未対応のモデル形式です"
    );
    local(path, false)
}

pub(crate) fn open_model(path: &Path) -> Result<Actor> {
    let model = model::load(&mesh(path)?)?;
    let motion = Motion {
        name: model.name.clone(),
        ..Default::default()
    };
    let accessory = if extension(path) == "x" {
        vec![AccessoryKey {
            scale: 1.0,
            opacity: 1.0,
            ..Default::default()
        }]
    } else {
        vec![]
    };
    Ok(Actor {
        model,
        motion,
        accessory,
    })
}

fn validate(doc: &Document) -> Result<()> {
    if let Some(book)=&doc.assembly{
        let mut slots=std::collections::BTreeSet::from([book.timeline.active]);
        for (&id,d) in &book.scenes{
            ensure!(d.assembly.is_none() && slots.insert(id),"シーンの階層またはIDが不正です");
            validate(d)?;
        }
        book.timeline.validate(&slots)?;
        let slot=|id:u32| if id==book.timeline.active{Some(doc)}else{book.scenes.get(&id).map(Box::as_ref)};
        ensure!(slot(0).is_some_and(|d|d.actors.is_empty()),"シーケンスに直接モデルを追加できません");
        crate::assembly::arrange(&book.timeline.edit.cuts,|id|slot(id).map(|s|s.end))?;
    }
    doc.settings.job.compositing.validate(doc.actors.len())?;
    ensure!(
        doc.format == "M3WE" && doc.version == VERSION,
        "未対応の M3WE バージョンです"
    );
    ensure!(
        doc.actors.len() <= MAX_ACTORS && doc.end <= 1_000_000,
        "シーンのモデル数または終了フレームが範囲外です"
    );
    for range in &doc.settings.work_ranges {
        range.validate()?;
    }
    for (&slot, name) in &doc.settings.vac_sources {
        ensure!(
            doc.actors.get(slot).is_some_and(|actor| !actor.accessory.is_empty())
                && name.encode_utf16().count() <= 255
                && !name.chars().any(|ch| ch.is_control() || matches!(ch, '/' | '\\' | ':'))
                && extension(Path::new(name)) == "vac",
            "アクセサリの配置ファイル名が不正です"
        );
    }
    ensure!(
        (1..=8192).contains(&doc.width) && (1..=8192).contains(&doc.height),
        "シーンの画像サイズが範囲外です"
    );
    fn ordered<T>(keys: &[T], frame: impl Fn(&T) -> u32) -> bool {
        keys.last().is_none_or(|k| frame(k) <= 1_000_000)
            && keys
                .windows(2)
                .all(|pair| frame(&pair[0]) <= frame(&pair[1]))
    }
    doc.rig.validate()?;
    ensure!(
        ordered(&doc.camera, |k| k.frame)
            && ordered(&doc.lights, |k| k.frame)
            && ordered(&doc.shadows, |k| k.frame),
        "カメラ・ライト・影のキー順が不正です"
    );
    // serde_json serializes a non-finite float as null. Reject it before
    // replacing the user's last readable project.
    fn valid_globals(camera: &[CameraKey], lights: &[LightKey], shadows: &[ShadowKey]) -> bool {
        camera.iter().all(|k| {
            k.target.is_finite()
                && k.rotation.is_finite()
                && k.distance.is_finite()
                && k.fov.is_finite()
        }) && lights
            .iter()
            .all(|k| k.color.is_finite() && k.direction.is_finite())
            && shadows.iter().all(|k| k.distance.is_finite())
    }
    ensure!(
        valid_globals(&doc.camera, &doc.lights, &doc.shadows)
            && doc.rig.cameras.iter().all(|v| ordered(v, |k| k.frame) && valid_globals(v, &[], &[]))
            && doc.rig.lights.iter().all(|l| ordered(&l.keys, |k| k.frame) && valid_globals(&[], &l.keys, &[])),
        "カメラ・ライト・影の値が不正です"
    );
    for item in &doc.actors {
        let m = &item.motion;
        ensure!(m.corrections.iter().all(crate::corrections::Layer::valid),
            "修正レイヤーの期間、強度または値が不正です");
        ensure!(
            ordered(&item.accessory, |k| k.key.frame)
                && ordered(&m.switches, |k| k.frame)
                && m.bones.values().all(|t| ordered(t, |k| k.frame))
                && m.faces.values().all(|t| ordered(t, |k| k.frame)),
            "キーのフレーム番号または順序が不正です"
        );
        ensure!(
            valid_globals(&m.camera, &m.lights, &m.shadows)
                && m.bones
                    .values()
                    .flatten()
                    .all(|k| k.pos.is_finite() && (0.99..=1.01).contains(&k.rot.length_squared()))
                && m.faces.values().flatten().all(|k| k.value.is_finite())
                && item.accessory.iter().all(|k| k.key.pos.is_finite()
                    && k.key.rotation.is_finite()
                    && k.key.incoming.is_none_or(|(p, r)| p.is_finite() && r.is_finite())
                    && k.key.scale.is_finite()
                    && k.key.opacity.is_finite()),
            "モデルのキーに無効な値があります"
        );
    }
    Ok(())
}

fn read_document(path: &Path) -> Result<Document> {
    decode_document(&document_bytes(path)?)
}

fn document_bytes(path: &Path) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_PROJECT + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= MAX_PROJECT,
        "M3WE ファイルが大きすぎます"
    );
    Ok(bytes)
}

// The header identifies editable projects before any assets are opened.
// JSON is streamed through zlib so saving doesn't need a second copy of the scene.
fn encode_document(doc:&Document) -> Result<Vec<u8>> {
    let mut buffer=Vec::with_capacity(4096);
    buffer.extend_from_slice(SIGNATURE);
    buffer.extend_from_slice(&VERSION.to_le_bytes());
    buffer.extend_from_slice(&[0;4]);
    let mut stream=flate2::write::ZlibEncoder::new(buffer,flate2::Compression::fast());
    {
        let mut writer=std::io::BufWriter::new(&mut stream);
        serde_json::to_writer(&mut writer,doc)?;
        writer.flush()?;
    }
    stream.try_finish()?;
    let size=stream.total_in();
    ensure!(size<=MAX_PROJECT,"展開後の作品が大きすぎます");
    let mut bytes=stream.finish()?;
    bytes[12..16].copy_from_slice(&(size as u32).to_le_bytes());
    Ok(bytes)
}

fn decode_document(bytes: &[u8]) -> Result<Document> {
    ensure!(bytes.len()>=HEADER && bytes.starts_with(SIGNATURE),
        "このファイルは新しい M3WE 形式ではありません。旧形式の作品は作成したアプリで開いてください");
    let number=|at:usize|u32::from_le_bytes(bytes[at..at+4].try_into().unwrap());
    ensure!(number(8)==VERSION,"この作品の形式には対応していません");
    let size=number(12) as usize;
    ensure!((1..=MAX_PROJECT as usize).contains(&size),"作品の展開サイズが不正です");
    let compressed=&bytes[HEADER..];
    let mut stream=flate2::Decompress::new(true);
    let mut data=Vec::new();
    data.try_reserve_exact(size+1).context("読み込み用のメモリが足りません")?;
    let state=stream.decompress_vec(compressed,&mut data,flate2::FlushDecompress::Finish)
        .context("作品のデータを展開できません")?;
    ensure!(state==flate2::Status::StreamEnd && stream.total_in()==compressed.len() as u64
        && data.len()==size,"作品のデータが破損しているか、途中で切れています");
    let doc: Document = serde_json::from_slice(&data).context("M3WE ファイルが壊れています")?;
    validate(&doc)?;
    Ok(doc)
}

/// Both endpoints are inclusive, just like the playback range.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkRange {
    pub name: String,
    pub start: u32,
    pub end: u32,
}

impl WorkRange {
    pub(crate) fn validate(&self) -> Result<()> {
        ensure!(!self.name.trim().is_empty() && !self.name.chars().any(char::is_control),
            "作業区間の名前を1行で入力してください");
        ensure!(self.start <= self.end && self.end <= 1_000_000,
            "作業区間の開始・終了フレームを確認してください");
        Ok(())
    }
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Settings {
    #[serde(skip)]
    pub(crate) book: Option<Box<crate::assembly::Loaded>>,
    #[serde(skip_deserializing,skip_serializing_if = "Option::is_none")]
    pub(crate) thumbnail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) cover: Option<thumbnail::Cover>,
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub(crate) cut_thumbnails: std::collections::BTreeMap<u32, u32>,
    // Resolve the original reference first; use the relative path after a move.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_folder: Option<PathBuf>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub actor_guids: Vec<String>,
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub vac_sources: std::collections::BTreeMap<usize, String>,
    #[serde(default)]
    pub pmm_view: crate::pmm_out::View,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) editor_view: Option<crate::camera_follow::EditorView>,
    pub follow: crate::camera_follow::State,
    pub credit_sheet: [String; 3],
    pub clips: Vec<crate::clips::StudioClip>,
    pub credits: std::collections::BTreeMap<usize, String>,
    pub job: crate::export::Job,
    pub cache: crate::physics::Cache,
    pub markers: std::collections::BTreeMap<u32, String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub work_ranges: Vec<WorkRange>,
    pub lyrics: Vec<crate::lip::Region>,
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub(crate) mouths: std::collections::BTreeMap<usize, crate::lip::mouth::Profile>,
    pub draw_order: Vec<usize>,
    pub calculation_order: Vec<usize>,
    #[serde(skip)]
    pub warnings: Vec<String>,
    pub range: Option<(u32, u32)>,
    pub frame: u32,
    pub preview_hz: Option<u32>,
    pub looped: Option<bool>,
    pub playback_speed: Option<f64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) bone_sets: Vec<crate::ui::bone_sets::SavedSet>,
    pub selected_frames: crate::edit::Selection,
}

use crate::asset_path::moved as moved_path;

fn relocate_sources(doc: &mut Document, previous: &Path, current: &Path) -> Result<()> {
    let relocate = |source: &mut PathBuf| {
        if let Some(candidate) = moved_path(previous, current, source)
            && let Ok(checked) = local(&candidate, false)
        {
            *source = checked;
        }
    };
    for actor in &mut doc.actors {
        if actor.builtin.is_none() {
            relocate(&mut actor.path);
            for path in actor.texture_links.values_mut(){relocate(path)}
        }
    }
    // A missing tracing reference must never prevent loading or rendering a scene.
    if let Some(layer) = doc.settings.editor_view.as_mut().and_then(|view| view.background.layer.as_mut()) {
        relocate(&mut layer.path);
    }
    let job = &mut doc.settings.job;
    for source in [&mut job.audio, &mut job.plate].into_iter().flatten() {
        relocate(source);
    }
    if let Some(still) = &mut job.still_plate {
        relocate(&mut still.path);
    }
    if let Some(toon) = &mut job.shared_toon
        && let Some(candidate) = moved_path(previous, current, toon)
        && toon_dir(&candidate).is_ok()
    {
        *toon = candidate;
    }
    // Rebase the path text only. Do not read any FX, include or directory on open.
    if let Some(saved) = &mut job.scene_fx {
        let stack = std::sync::Arc::make_mut(saved);
        for fx in std::iter::once(&mut stack.first).chain(&mut stack.after) {
            for file in [&mut fx.file, &mut fx.material, &mut fx.root].into_iter()
                .chain(fx.assignments.iter_mut().map(|a| &mut a.effect)) {
                if Path::new(file).starts_with(previous)
                    && let Some(path) = moved_path(previous, current, Path::new(file)) {
                    *file = path.to_string_lossy().into_owned();
                }
            }
        }
    }
    // The PMM reference is only a location hint. Never probe its path or
    // hash its contents until the user explicitly selects a PMM for copying.
    if let Some(origin) = &mut doc.settings.pmm_view.origin {
        origin.validate()?;
        if let Some(candidate) = moved_path(previous, current, &origin.file_name) {
            origin.file_name = candidate;
            origin.validate()?;
        }
    }
    Ok(())
}

// Read independent references in small batches. The ordered collector is
// important: two missing files must prompt in the same order on every retry.
// Large binary sources can each need a full 512 MiB input buffer. Only one
// such import may hold its scratch space at a time within this open request.
fn read_references(
    path: &Path,
    choices: &crate::relink::Choices,
    refs: &[Reference],
    offset: usize,
) -> Vec<Result<model::Model>> {
    use rayon::prelude::*;
    let large = std::sync::Mutex::new(());
    let load = |(index, reference): (usize, &Reference)| -> Result<model::Model> {
        // Only the old project marker is recognized. No model is generated and
        // no file is guessed. A replacement must be selected for this slot.
        let source = match reference.builtin.as_deref() {
            Some("m3we.mito.1") if reference.path.as_os_str().is_empty() => {
                choices.legacy_model(path, offset + index)?
            }
            Some(_) => bail!("内蔵モデルの参照が不正です"),
            None => choices.project_model(path, offset + index, &reference.path)?,
        };
        let _guard = (refs.len() > 1 && !fs::metadata(&source).is_ok_and(|m| m.len() <= 8 << 20))
            .then(|| large.lock().unwrap_or_else(|e| e.into_inner()));
        let mut model=model::load(&source).with_context(|| source.display().to_string())?;
        model.link_images(&reference.texture_links);
        Ok(model)
    };
    if refs.len() <= 1 {
        refs.iter().enumerate().map(load).collect()
    } else {
        refs.par_iter().enumerate().map(load).collect()
    }
}

pub(crate) fn load_project(path: &Path, choices: &crate::relink::Choices) -> Result<(Scene, Settings)> {
    let mut doc = read_document(path)?;
    let archive=doc.assembly.take();
    let mut offset=doc.actors.len();
    let (scene,mut settings)=load_scene(path,choices,doc,0)?;
    if let Some(mut archive)=archive{
        let frames=std::mem::take(&mut settings.cut_thumbnails);
        for cut in &mut archive.timeline.edit.cuts{
            cut.thumbnail=frames.get(&cut.id).copied().filter(|f|*f<=crate::assembly::LIMIT);
        }
        let mut parked=Vec::with_capacity(archive.scenes.len());
        for (id,d) in archive.scenes{
            let n=d.actors.len();
            let (scene,settings)=load_scene(path,choices,*d,offset)?;
            parked.push((id,scene,settings));
            offset+=n;
        }
        settings.book=Some(Box::new(crate::assembly::Loaded{meta:archive.timeline,parked}));
    }
    Ok((scene,settings))
}

fn load_scene(path:&Path,choices:&crate::relink::Choices,mut doc:Document,base:usize)->Result<(Scene,Settings)> {
    if let (Some(previous), Some(current)) = (doc.settings.source_folder.take(), path.parent())
        && previous != current
    {
        relocate_sources(&mut doc, &previous, current)?;
    }
    choices.replacements().apply(path,&mut doc)?;
    let j = &doc.settings.job;
    if let Some(p) = &j.shared_toon {
        toon_dir(p)?;
    }
    if let Some(p) = &j.audio {
        media_input(p)?;
    }
    if let Some(p) = &j.plate {
        media_input(p)?;
    }
    if let Some(v) = &j.still_plate {
        media_input(&v.path)?;
    }
    let mut actors = Vec::with_capacity(doc.actors.len());
    let mut tracks = Vec::with_capacity(doc.actors.len());
    let ids = &doc.settings.actor_guids;
    ensure!(ids.is_empty() || ids.len() == doc.actors.len(), "モデルIDの件数が一致しません");
    let mut seen_ids = HashSet::new();
    let mut references = doc.actors.into_iter();
    while !references.as_slice().is_empty() {
        let count = references.len().min(8);
        let batch = read_references(path, choices, &references.as_slice()[..count], base+actors.len());
        for (result, reference) in batch.into_iter().zip(&mut references) {
            let mut model = result?;
            if let Some(raw) = ids.get(actors.len()) {
                let id = actor_guid(raw).context("モデルIDが不正です")?;
                ensure!(seen_ids.insert(id.clone()), "モデルIDが重複しています");
                model.actor_guid = Some(id);
            }
            model.vac_source = doc.settings.vac_sources.remove(&actors.len());
            tracks.push(reference.accessory);
            actors.push(Actor {
                model,
                motion: reference.motion,
                accessory: Vec::new(),
            });
        }
    }
    restore_accessory_parents(&mut tracks, &actors, &mut doc.settings.warnings)?;
    for (actor, track) in actors.iter_mut().zip(tracks) {
        actor.accessory = track.into_iter().map(|saved| saved.key).collect();
    }
    for order in [&doc.settings.draw_order, &doc.settings.calculation_order] {
        let mut seen = std::collections::HashSet::new();
        ensure!(
            order.iter().all(|&id| id < actors.len() && seen.insert(id)),
            "描画順または計算順が不正です"
        );
    }
    let wind = doc.settings.job.physics.forces.take_track();
    let mut scene = Scene {
        wind,
        draw_order: doc.settings.draw_order.clone(),
        calculation_order: doc.settings.calculation_order.clone(),
        actors,
        rig: doc.rig,
        camera: doc.camera,
        lights: doc.lights,
        shadows: doc.shadows,
        width: doc.width,
        height: doc.height,
        end: doc.end,
    };
    crate::parenting::validate(&scene)?;
    crate::clips::validate(&scene, &doc.settings.clips)?;
    crate::lip::refresh_layers(&mut scene, &doc.settings.lyrics);
    crate::clips::layers::refresh(&mut scene, &doc.settings.clips);
    doc.settings.job.resolve_toon(Some(path), &scene.actors);
    Ok((scene, doc.settings))
}

pub fn read(path: &Path) -> Result<Scene> {
    Ok(open(path)?.0)
}
pub fn open(path: &Path) -> Result<(Scene, Settings)> {
    let path = local(path, false)?;
    match extension(&path).as_str() {
        "m3we" => return load_project(&path, &Default::default()),
        "pmm" => return motion::open_pmm(&path),
        "pmd" | "pmx" | "x" | "vac" => {
            let mut scene = crate::scene::new_project();
            scene.actors.push(if extension(&path) == "vac" {
                crate::vac::load(&path)?
            } else {
                open_model(&path)?
            });
            scene.frame_first_model();
            Ok(scene)
        }
        _ => bail!("M3WE プロジェクト（.m3we）、PMM、PMD、PMX、X、VAC のいずれかを選択してください"),
    }
    .map(|s| {
        let mut settings = Settings::default();
        settings.job.resolve_toon(Some(&path), &s.actors);
        (s, settings)
    })
}

// A file that appeared during a new save must not become an overwrite.
#[cfg(windows)]
pub(crate) fn publish_new(staged: &Path, target: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileW(existing: *const u16, new_name: *const u16) -> i32;
    }
    let wide = |path: &Path| {
        path.as_os_str()
            .encode_wide()
            .chain([0])
            .collect::<Vec<_>>()
    };
    let from = wide(staged);
    let to = wide(target);
    // SAFETY: Both NUL-terminated UTF-16 buffers are kept alive for the call.
    if unsafe { MoveFileW(from.as_ptr(), to.as_ptr()) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(target_os = "macos")]
pub(crate) fn publish_new(staged: &Path, target: &Path) -> std::io::Result<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    let from = CString::new(staged.as_os_str().as_bytes())?;
    let to = CString::new(target.as_os_str().as_bytes())?;
    // SAFETY: both paths remain alive for this synchronous, exclusive rename.
    if unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) fn publish_new(staged: &Path, target: &Path) -> std::io::Result<()> {
    fs::hard_link(staged, target)?;
    fs::remove_file(staged)
}

pub fn write(path: &Path, scene: &Scene) -> Result<()> {
    save(path, scene, Settings::default())
}
pub fn save(path: &Path, scene: &Scene, settings: Settings) -> Result<()> {
    snapshot(scene, settings)?.write(path, true)
}

// Only animation, settings and asset references cross the worker boundary.
// In particular, this does not clone the model's vertices, morph offsets or physics rig.
pub(crate) struct SaveSnapshot(Document);

/// A Save As selection is not permission to replace whatever later occupies
/// the name. Bind the confirmation to the file observed before asking.
#[derive(Debug)]
pub(crate) enum SaveTarget {
    New,
    Current,
    Selected(String),
}

pub(crate) fn save_as_target(mut path: PathBuf) -> Result<(PathBuf, SaveTarget)> {
    if path.extension().is_none() {
        path.set_extension("m3we");
    }
    ensure!(extension(&path) == "m3we", "プロジェクトは .m3we 形式で保存してください");
    let path = local(&path, true)?;
    if !path.try_exists()? {
        return Ok((path, SaveTarget::New));
    }
    let bytes = document_bytes(&path)?;
    decode_document(&bytes).context(
        "既存ファイルを M3WE プロジェクトとして確認できません。別名で保存してください",
    )?;
    let digest = crate::pmm_out::origin::digest(&bytes)?;
    Ok((path, SaveTarget::Selected(digest)))
}

pub(crate) fn snapshot(scene: &Scene, mut settings: Settings) -> Result<SaveSnapshot> {
    // Command-line conversions operate on loaded settings without an editor.
    // Preserve the other scenes on those paths as well.
    let book=settings.book.take();
    settings.job.reel=None;
    settings.job.physics.forces.store_track(&scene.wind);
    settings.actor_guids = scene_guids(scene)?;
    settings.vac_sources = scene.actors.iter().enumerate().filter_map(|(slot, actor)| {
        actor.model.vac_source.as_ref().map(|name| (slot, name.clone()))
    }).collect();
    settings.draw_order = scene.draw_order.clone();
    settings.calculation_order = scene.calculation_order.clone();
    crate::parenting::validate(scene)?;
    crate::clips::validate(scene, &settings.clips)?;
    let mut actors = Vec::with_capacity(scene.actors.len());
    for a in &scene.actors {
        actors.push(Reference {
            builtin: None,
            path: a.model.path.clone(),
            texture_links: a.model.texture_links.clone(),
            motion: a.motion.clone(),
            accessory: SavedAccessoryKey::capture_track(
                &a.accessory, &scene.actors, &settings.actor_guids,
            )?,
        });
    }
    let doc = Document {
        assembly: None,
        settings,
        format: "M3WE".into(),
        version: VERSION,
        actors,
        width: scene.width,
        height: scene.height,
        end: scene.end,
        rig: scene.rig.clone(),
        camera: scene.camera.clone(),
        lights: scene.lights.clone(),
        shadows: scene.shadows.clone(),
    };
    let mut out=SaveSnapshot(doc);
    if let Some(book)=book{
        let mut others=std::collections::BTreeMap::new();
        for (id,scene,settings) in book.parked{others.insert(id,snapshot(&scene,settings)?);}
        out.attach(book.meta,others);
    }
    Ok(out)
}

impl SaveSnapshot {
    pub(crate) fn attach(&mut self,timeline:crate::assembly::Manifest,scenes:std::collections::BTreeMap<u32,Self>){
        self.0.settings.cut_thumbnails=timeline.edit.cuts.iter()
            .filter_map(|c|c.thumbnail.map(|frame|(c.id,frame))).collect();
        let scenes=scenes.into_iter().map(|(id,data)|(id,Box::new(data.0))).collect();
        self.0.assembly=Some(Box::new(Assembly{timeline,scenes}));
    }
    pub(crate) fn write(self, path: &Path, allow_replace: bool) -> Result<()> {
        self.write_to(path, if allow_replace { SaveTarget::Current } else { SaveTarget::New })
    }

    pub(crate) fn write_to(self, path: &Path, policy: SaveTarget) -> Result<()> {
        ensure!(
            extension(path) == "m3we",
            "プロジェクトは .m3we 形式で保存してください"
        );
        let target = local(path, true)?;
        ensure!(extension(&target) == "m3we", "保存先の拡張子が不正です");
        let policy = match (policy, target.try_exists()?) {
            (SaveTarget::New, true) => bail!("同名ファイルが存在します。別の名前を指定してください"),
            (SaveTarget::Selected(_), false) => bail!("保存先が移動または削除されました。選び直してください"),
            (_, false) => SaveTarget::New,
            (target, true) => target,
        };
        let mut doc = self.0;
        Self::prepare_scene(&mut doc,&target)?;
        if let Some(archive)=&mut doc.assembly{
            for scene in archive.scenes.values_mut(){Self::prepare_scene(scene,&target)?;}
        }
        validate(&doc)?;
        // A thumbnail must never keep a project close to the size limit from saving.
        let bytes = match encode_document(&doc) {
            Ok(bytes) if bytes.len() as u64 <= MAX_PROJECT => bytes,
            _ if doc.settings.thumbnail.take().is_some() => encode_document(&doc)?,
            other => other?,
        };
        drop(doc);
        write_project_bytes(&target, policy, &bytes)
    }
    fn prepare_scene(doc:&mut Document,target:&Path)->Result<()>{
        for actor in &mut doc.actors {
            actor.path = mesh(&actor.path)?;
        }
        let job = &doc.settings.job;
        let has_sources = !doc.actors.is_empty()
            || doc.settings.editor_view.as_ref().is_some_and(|v|v.background.layer.is_some())
            || job.scene_fx.is_some()
            || job.shared_toon.is_some()
            || job.audio.is_some()
            || job.plate.is_some()
            || job.still_plate.is_some()
            || doc.settings.pmm_view.origin.is_some();
        doc.settings.source_folder = target.parent().filter(|_| has_sources).map(Path::to_owned);
        Ok(())
    }
}

fn write_project_bytes(target: &Path, policy: SaveTarget, bytes: &[u8]) -> Result<()> {
    ensure!(
        bytes.len() as u64 <= MAX_PROJECT,
        "M3WE ファイルが大きすぎます"
    );
    publish_bytes(target, policy, bytes)
}

/// Publish complete files only. A newly occupied name stays untouched.
pub(crate) fn write_new_bytes(target: &Path, bytes: &[u8]) -> Result<()> {
    publish_bytes(target, SaveTarget::New, bytes)
}

fn publish_bytes(target: &Path, policy: SaveTarget, bytes: &[u8]) -> Result<()> {
    let mut nonce = 0u32;
    let (staging, mut handle) = loop {
        let temp = target.with_file_name(format!(".m3we-{}-{nonce}.tmp", std::process::id()));
        match File::create_new(&temp) {
            Ok(f) => break (temp, f),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && nonce < 128 => nonce += 1,
            Err(e) => return Err(e.into()),
        }
    };
    let result = handle.write_all(bytes).and_then(|_| handle.sync_all());
    drop(handle);
    let publish = (|| -> Result<()> {
        result?;
        match policy {
            SaveTarget::New => publish_new(&staging, target)?,
            SaveTarget::Current => {
                // Never overwrite renamed assets, broken projects or newer formats.
                read_document(&local(target, false)?).context(
                    "既存ファイルを M3WE プロジェクトとして確認できません。別名で保存してください",
                )?;
                fs::rename(&staging, target)?;
            }
            SaveTarget::Selected(expected) => {
                // The exact content was validated before the user confirmed.
                let before = document_bytes(&local(target, false)?)?;
                ensure!(
                    crate::pmm_out::origin::digest(&before)? == expected,
                    "確認後に保存先が変更されました。保存先を選び直してください"
                );
                fs::rename(&staging, target)?;
            }
        }
        Ok(())
    })();
    if publish.is_err() {
        let _ = fs::remove_file(&staging);
    }
    publish
}

// Keep all destination keys outside the incoming frames. All input tracks are
// sorted so a large VMD can be merged without repeated single-key insertions.
fn overlay<T>(dst: &mut Vec<T>, mut src: Vec<T>, frame: impl Fn(&T) -> u32) {
    if src.is_empty() {
        return;
    }
    if dst.is_empty() {
        *dst = src;
        return;
    }
    dst.retain(|k| src.binary_search_by_key(&frame(k), &frame).is_err());
    dst.append(&mut src);
    dst.sort_by_key(frame);
}

fn apply_model(actor: &mut Actor, source: &mut Motion, pose: bool) -> Result<bool> {
    let dest = &mut actor.motion;
    let mut applied = false;
    // VPD contains no switch events. Use the interactive merge rules for
    // VMD, including explicit parent releases and held visibility.
    if !source.switches.is_empty() {
        dest.switches = crate::transfer::merge_switches(
            &dest.switches,
            std::mem::take(&mut source.switches),
            crate::transfer::Strategy::Merge,
            &mut Default::default(),
        )?;
        applied = true;
    }
    for (name, mut keys) in std::mem::take(&mut source.bones) {
        // Keep unmatched VPD channels just like the interactive import. A
        // different model or a manual assignment may resolve them later.
        if keys.is_empty() {
            continue;
        }
        let track = dest.bones.entry(name.clone()).or_default();
        if pose {
            // A VPD supplies transforms only. Keep the destination timing
            // and existing per-frame physics flags.
            for key in &mut keys {
                match track.binary_search_by_key(&key.frame, |k| k.frame) {
                    Ok(i) => key.curves = track[i].curves,
                    Err(i) if i > 0 => {
                        // A newly inserted pose must not end a held physics-off interval.
                        if let Some(flags) = dest.physics_off.get_mut(&name) {
                            if flags.binary_search(&track[i - 1].frame).is_ok()
                                && let Err(at) = flags.binary_search(&key.frame)
                            {
                                flags.insert(at, key.frame);
                            }
                        }
                    }
                    Err(_) => {}
                }
            }
        } else {
            if let Some(flags) = dest.physics_off.get_mut(&name) {
                flags.retain(|f| keys.binary_search_by_key(f, |k| k.frame).is_err());
                if flags.is_empty() {
                    dest.physics_off.remove(&name);
                }
            }
            if let Some(flags) = source.physics_off.remove(&name) {
                let saved = dest.physics_off.entry(name).or_default();
                saved.extend(flags);
                saved.sort_unstable();
                saved.dedup();
            }
        }
        overlay(track, keys, |k| k.frame);
        applied = true;
    }
    for (name, keys) in std::mem::take(&mut source.faces) {
        if keys.is_empty() {
            continue;
        }
        overlay(dest.faces.entry(name).or_default(), keys, |k| k.frame);
        applied = true;
    }
    Ok(applied)
}

pub fn import(scene: &mut Scene, index: usize, path: &Path) -> Result<()> {
    import_at(scene, index, path, 0)
}

pub fn import_at(scene: &mut Scene, index: usize, path: &Path, frame: u32) -> Result<()> {
    let path = local(path, false)?;
    let pose = extension(&path) == "vpd";
    let mut incoming = match extension(&path).as_str() {
        "pmd" | "pmx" | "x" | "vac" => {
            ensure!(scene.actors.len() < MAX_ACTORS, "モデルが多すぎます");
            scene.actors.push(if extension(&path) == "vac" {
                crate::vac::load(&path)?
            } else {
                open_model(&path)?
            });
            return Ok(());
        }
        "vmd" => {
            let loaded = motion::load_vmd_details(&path)?;
            if loaded.trailing_bytes != 0 {
                eprintln!("VMD 末尾の追加データ {} バイトは引き継ぎません", loaded.trailing_bytes);
            }
            let mut data = loaded.motion;
            crate::transfer::shifted(&mut data, frame)?;
            for key in &mut data.camera {
                let index = scene.camera.partition_point(|old| old.frame <= key.frame);
                if index > 0 {
                    key.parent = scene.camera[index - 1].parent;
                    key.mount = scene.camera[index - 1].mount;
                }
            }
            data
        }
        "vpd" => {
            ensure!(frame <= 1_000_000, "ポーズの登録位置が範囲外です");
            let mut data = motion::load_vpd(&path)?;
            for key in data.bones.values_mut().flatten() {
                key.frame = frame;
            }
            for key in data.faces.values_mut().flatten() {
                key.frame = frame;
            }
            data
        }
        _ => bail!("PMD、PMX、X、VMD、VPD のいずれかを選択してください"),
    };
    let mut changed =
        !incoming.camera.is_empty() || !incoming.lights.is_empty() || !incoming.shadows.is_empty();
    if !(incoming.bones.is_empty() && incoming.faces.is_empty() && incoming.switches.is_empty()) {
        let actor = scene
            .actors
            .get_mut(index)
            .context("対象モデルを選択してください")?;
        if !actor.accessory.is_empty() {
            scene.end = scene.end.max(crate::transfer::import_accessory(actor, &mut incoming, pose)?);
            changed = true;
        } else {
            if !pose {
                motion::resolve_vmd_names(&mut incoming, &actor.model)?;
            }
            if apply_model(actor, &mut incoming, pose)? {
                scene.end = scene.end.max(actor.motion.last_frame());
                changed = true;
            }
        }
    }
    ensure!(
        changed,
        "取り込めるキーがありません。対象モデルとモーションを確認してください"
    );
    overlay(&mut scene.camera, incoming.camera, |k| k.frame);
    overlay(&mut scene.lights, incoming.lights, |k| k.frame);
    overlay(&mut scene.shadows, incoming.shadows, |k| k.frame);
    if let Some(k) = scene.camera.last() {
        scene.end = scene.end.max(k.frame);
    }
    if let Some(k) = scene.lights.last() {
        scene.end = scene.end.max(k.frame);
    }
    if let Some(k) = scene.shadows.last() {
        scene.end = scene.end.max(k.frame);
    }
    Ok(())
}

pub fn export_pose(scene: &Scene, index: usize, path: &Path, frame: u32) -> Result<()> {
    ensure!(
        extension(path) == "vpd",
        "ポーズは .vpd 形式で保存してください"
    );
    pose_snapshot(scene, index, frame, None)?.write(&local(path, true)?)
}
pub(crate) fn pose_snapshot(
    scene: &Scene,
    index: usize,
    frame: u32,
    preview: Option<&crate::pose_edit::Draft>,
) -> Result<motion::PoseSnapshot> {
    ensure!(frame <= 1_000_000, "ポーズのフレーム番号が範囲外です");
    let actor = scene
        .actors
        .get(index)
        .context("対象モデルを選択してください")?;
    motion::PoseSnapshot::capture(actor, frame, preview.map(|draft| (index, draft)))
}

pub fn export(scene: &Scene, index: Option<usize>, path: &Path) -> Result<()> {
    ensure!(
        extension(path) == "vmd",
        "モーションは .vmd 形式で保存してください"
    );
    let path = local(path, true)?;
    motion::save_vmd(&path, &motion_snapshot(scene, index)?)
}

pub(crate) fn model_motion_snapshot(actor: &Actor, end: u32) -> Result<Motion> {
    let mut motion = actor.motion.clone();
    crate::corrections::bake(actor, &mut motion, end)?;
    crate::motion::validate_vmd_channels(&actor.model, &motion)?;
    motion.camera.clear();
    motion.lights.clear();
    motion.shadows.clear();
    ensure!(
        motion.switches.iter().any(|k| !k.parent_only)
            || motion.bones.values().any(|v| !v.is_empty())
            || motion.faces.values().any(|v| !v.is_empty()),
        "モデルに登録されたキーがありません"
    );
    Ok(motion)
}

pub(crate) fn motion_snapshot(scene: &Scene, index: Option<usize>) -> Result<Motion> {
    if let Some(i) = index {
        let actor = scene
            .actors
            .get(i)
            .context("対象モデルを選択してください")?;
        if !actor.accessory.is_empty() {
            let mut output = Motion {
                name: actor.model.name.clone(),
                switches: actor.motion.switches.iter().filter(|s| !s.parent_only).cloned().collect(),
                ..Default::default()
            };
            output.bones.insert(
                crate::transfer::X_CENTER.into(),
                crate::track::accessory_export_keys(&actor.accessory).iter().map(crate::transfer::accessory_motion_key).collect(),
            );
            return Ok(output);
        }
        if crate::gaze::vmd::active(scene, i) {
            return crate::gaze::vmd::Snapshot::from_scene(scene, i, false)?
                .bake(&std::sync::atomic::AtomicBool::new(false), |_, _| {});
        }
        model_motion_snapshot(actor, scene.end)
    } else {
        ensure!(
            !scene.camera.is_empty() || !scene.lights.is_empty() || !scene.shadows.is_empty(),
            "カメラ、ライトまたはセルフ影のキーを登録してください"
        );
        if !scene.lights.is_empty() { scene.require_vmd_light()?; }
        let motion = Motion {
            name: "カメラ・照明".into(),
            camera: scene.camera.clone(),
            lights: scene.lights.clone(),
            shadows: scene.shadows.clone(),
            ..Default::default()
        };
        Ok(motion)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn compressed_project_and_history() -> anyhow::Result<()> {
        use crate::edit::Document as Tab;
        let mut doc=Tab::new_blank();
        doc.choose(crate::track::Target::Camera);
        doc.axis=6;
        doc.seek(12);
        doc.key(-31.0);
        let before=doc.changed;
        doc.history(false);
        assert!(!doc.keys().frames().contains(&12));
        doc.history(true);
        assert!(doc.keys().frames().contains(&12));
        doc.sel=std::collections::BTreeSet::from([12]);
        doc.set_preview_hz(24);
        doc.speed=0.5;
        let save=doc.save_snapshot()?;
        let snapshot_id=doc.changed;
        doc.key_at(25,-26.);
        let dir=std::env::temp_dir().join(format!("M3WE-session-{}",super::guid()?));
        std::fs::create_dir(&dir)?;
        let path=dir.join("clip.m3we");
        save.write(&path,false)?;
        doc.did_save(path.clone(),snapshot_id);
        assert_ne!(before,doc.changed);
        assert!(doc.dirty());
        let mut bytes=std::fs::read(&path)?;
        assert!(bytes.starts_with(super::SIGNATURE));
        let restored=Tab::open(&path)?;
        assert_eq!((restored.frame,restored.preview_hz,restored.axis,restored.speed),(12,24,6,0.5));
        assert_eq!(restored.sel,std::collections::BTreeSet::from([12]));
        assert_eq!(restored.property_values()[6],-31.0);
        assert!(!restored.keys().frames().contains(&25));
        assert!(super::decode_document(&bytes[..bytes.len()-1]).is_err());
        bytes[12..16].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(super::decode_document(&bytes).is_err());
        assert!(super::decode_document(br#"{"format":"M3WE","version":1}"#).is_err());
        std::fs::remove_file(path)?;
        std::fs::remove_dir(dir)?;
        Ok(())
    }
    use super::*;
    use crate::motion::BoneKey;

    #[test]
    #[ignore = "requires a supplied project with model and accessory"]
    fn native_relink_remembers_each_missing_slot_until_explicit_save() -> Result<()> {
        use crate::relink::{Choices, Missing, reopen};
        let source = PathBuf::from(std::env::var_os("M3WE_TEST_SCENE").context("M3WE_TEST_SCENE")?);
        let mut doc = read_document(&source)?;
        let model = doc.actors[0].path.clone();
        let prop = doc.actors[1].path.clone();
        ensure!(extension(&model) == "pmd" && extension(&prop) == "x");
        let dir = std::env::temp_dir().join(format!("M3WE-native-relink-{}", guid()?));
        fs::create_dir(&dir)?;
        let path = dir.join("linked.m3we");
        let result = (|| -> Result<()> {
            doc.settings.source_folder = None;
            doc.actors[0].path = dir.join("missing.pmx");
            doc.actors[1].path = dir.join("missing.x");
            let original = encode_document(&doc)?;
            File::create_new(&path)?.write_all(&original)?;
            let mut choices = Choices::default();
            let first = open(&path).err().context("expected missing model")?.downcast::<Missing>()?;
            assert_eq!(first.name, "missing.pmx");
            assert!(first.to_string().contains("PMX または PMD"));
            assert!(choices.select(&first, &prop).is_err());
            choices.select(&first, &model)?;
            let second = reopen(&path, &choices).err().context("expected missing accessory")?.downcast::<Missing>()?;
            assert_eq!(second.name, "missing.x");
            assert!(choices.select(&second, &model).is_err());
            choices.select(&second, &prop)?;
            let opened = reopen(&path, &choices)?;
            assert_eq!(opened.path.as_ref(), Some(&path));
            assert!(opened.dirty());
            assert_eq!(fs::read(&path)?, original);
            assert_eq!(opened.scene.actors[0].model.path, model);
            assert_eq!(opened.scene.actors[1].model.path, prop);
            opened.save_snapshot()?.write(&path, true)?;
            let restored = read(&path)?;
            assert_eq!(restored.actors[0].model.path, model);
            assert_eq!(restored.actors[1].model.path, prop);
            assert_eq!(restored.actors[0].motion.bones, doc.actors[0].motion.bones);
            Ok(())
        })();
        let _ = fs::remove_file(path);
        let _ = fs::remove_dir(dir);
        result
    }

    #[test]
    fn moved_project_preserves_asset_layout_on_a_new_drive() {
        let from = Path::new(r"C:\制作\shots");
        let to = Path::new(r"D:\別の制作\shots");
        let resolve = |path: &str| moved_path(from, to, Path::new(path));
        assert_eq!(resolve(r"C:\制作\shots\voice.wav"), Some(PathBuf::from(r"D:\別の制作\shots\voice.wav")));
        assert_eq!(
            resolve(r"C:\制作\素材\model.pmx"),
            Some(PathBuf::from(r"D:\別の制作\素材\model.pmx")),
        );
        assert_eq!(resolve(r"E:\common\toon"), None);
        assert_eq!(resolve(r"\\server\share\model.pmx"), None);
        assert_eq!(resolve(r"..\model.pmx"), None);
        assert_eq!(resolve(r"C:\制作\..\model.pmx"), None);
        assert_eq!(moved_path(from, Path::new(r"D:\"), Path::new(r"C:\制作\asset.x")), None);
    }

    #[test]
    fn retired_model_requires_an_explicit_replacement_and_preserves_the_original() -> Result<()> {
        use crate::relink::{Choices, Missing, reopen};
        let mut scene = crate::test_scene::scene();
        let mut saved = snapshot(&scene, Settings::default())?.0;
        saved.actors[0].builtin = Some("m3we.mito.1".into());
        let old = encode_document(&saved)?;
        let _file = crate::test_scene::ModelFile::attach(&mut scene)?;
        let model = &scene.actors[0].model.path;
        let source = model.with_extension("m3we");
        let copy = source.with_file_name("new.m3we");
        let result = (|| -> Result<()> {
            File::create_new(&source)?.write_all(&old)?;
            let error = load_project(&source, &Choices::default()).err().context("missing prompt")?;
            let missing = error.downcast_ref::<Missing>().context("expected model picker")?;
            assert!(missing.legacy_model);
            let mut choices = Choices::default();
            assert!(choices.select(missing, &source).is_err());
            choices.select(missing, model)?;
            let d = reopen(&source, &choices)?;
            assert!(d.dirty() && d.path.is_none());
            d.save_snapshot()?.write(&copy, false)?;
            let doc = read_document(&copy)?;
            assert!(doc.actors[0].builtin.is_none());
            let reloaded = read(&copy)?;
            assert_eq!(reloaded.actors[0].model.path, *model);
            let motion = &reloaded.actors[0].motion;
            assert_eq!(motion.bones["左腕"], scene.actors[0].motion.bones["左腕"]);
            assert_eq!(motion.faces["あ"], scene.actors[0].motion.faces["あ"]);
            assert_eq!(fs::read(&source)?, old);
            Ok(())
        })();
        let _ = fs::remove_file(copy);
        let _ = fs::remove_file(source);
        result
    }

    #[test]
    fn moved_project_falls_back_to_original_when_only_project_is_copied() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("M3WE-source-{}", guid()?));
        let copy = dir.join("copy");
        let first = dir.join("scene.m3we");
        let second = copy.join("scene.m3we");
        let audio = dir.join("voice.wav");
        let copy_audio = copy.join("voice.wav");
        fs::create_dir(&dir)?;
        let result = (|| -> Result<()> {
            fs::create_dir(&copy)?;
            File::create_new(&audio)?;
            let mut settings = Settings::default();
            settings.job.audio = Some(audio.clone());
            let mut scene = crate::test_scene::scene();
            let _model = crate::test_scene::ModelFile::attach(&mut scene)?;
            save(&first, &scene, settings)?;
            fs::copy(&first, &second)?;
            assert_eq!(open(&second)?.1.job.audio.as_ref(), Some(&audio));
            File::create_new(&copy_audio)?;
            assert_eq!(open(&second)?.1.job.audio.as_ref(), Some(&copy_audio));
            assert_eq!(open(&first)?.1.job.audio.as_ref(), Some(&audio));
            Ok(())
        })();
        for file in [copy_audio, audio, second, first] {
            let _ = fs::remove_file(file);
        }
        let _ = fs::remove_dir(copy);
        let _ = fs::remove_dir(dir);
        result
    }

    #[test]
    fn save_as_requires_the_selected_project_to_remain_unchanged() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("M3WE-save-as-{}", guid()?));
        fs::create_dir(&dir)?;
        let path = dir.join("selected.m3we");
        let result = (|| -> Result<()> {
            let mut scene = crate::test_scene::scene();
            let _model = crate::test_scene::ModelFile::attach(&mut scene)?;
            let plan = || save_as_target(dir.join("selected"));
            let (full, new) = plan()?;
            assert_eq!(full, path);
            assert!(matches!(new, SaveTarget::New));
            write(&path, &scene)?;
            let original = fs::read(&path)?;
            assert!(snapshot(&scene, Settings::default())?.write_to(&path, new).is_err());
            assert_eq!(fs::read(&path)?, original);

            let (_, selected) = plan()?;
            let (_, stale) = plan()?;
            assert!(matches!(selected, SaveTarget::Selected(_)));
            scene.end += 1;
            snapshot(&scene, Settings::default())?.write_to(&path, selected)?;
            assert_eq!(read(&path)?.end, scene.end);
            let edited = fs::read(&path)?;
            assert_ne!(edited, original);
            scene.end += 1;
            assert!(snapshot(&scene, Settings::default())?.write_to(&path, stale).is_err());
            assert_eq!(fs::read(&path)?, edited);

            let (_, removed) = plan()?;
            fs::remove_file(&path)?;
            assert!(snapshot(&scene, Settings::default())?.write_to(&path, removed).is_err());
            assert!(!path.exists());
            File::create_new(&path)?.write_all(b"invalid")?;
            assert!(plan().is_err());
            assert_eq!(fs::read(&path)?, b"invalid");
            Ok(())
        })();
        let _ = fs::remove_file(&path);
        let _ = fs::remove_dir(dir);
        result
    }

    #[test]
    fn accessory_parents_follow_reordered_bones_in_the_same_model() -> Result<()> {
        let mut scene = crate::test_scene::scene();
        scene.actors.push(Actor {
            model: model::Model::default(),
            motion: Motion::default(),
            accessory: [0, 8, 12].map(|frame| AccessoryKey {
                frame,
                parent: (frame != 12).then_some((0, 1)),
                scale: 1.5,
                ..Default::default()
            }).to_vec(),
        });
        let doc = snapshot(&scene, Settings::default())?.0;
        let bytes = serde_json::to_vec(&doc.actors[1].accessory)?;
        assert_eq!(String::from_utf8_lossy(&bytes).matches("parent_bone").count(), 1);
        let legacy: Vec<AccessoryKey> = serde_json::from_slice(&bytes)?;
        assert_eq!(legacy, scene.actors[1].accessory);
        let mut tracks: Vec<Vec<SavedAccessoryKey>> = vec![serde_json::from_slice(&bytes)?];
        let mut warnings = Vec::new();
        let owner = &mut scene.actors[0].model;
        owner.actor_guid = Some(doc.settings.actor_guids[0].clone());
        owner.bones.swap(1, 2);
        restore_accessory_parents(&mut tracks, &scene.actors, &mut warnings)?;
        assert_eq!(tracks[0][0].key.parent, Some((0, 2)));
        assert_eq!(tracks[0][1].key.parent, Some((0, 2)));
        assert_eq!(tracks[0][2].key.parent, None);
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("センター"));

        let mut old_tracks = vec![serde_json::from_slice(&serde_json::to_vec(&legacy)?)?];
        restore_accessory_parents(&mut old_tracks, &scene.actors, &mut warnings)?;
        assert_eq!(old_tracks[0][0].key.parent, Some((0, 1)));
        Ok(())
    }

    #[test]
    fn accessory_parents_reject_ambiguous_missing_or_different_targets() -> Result<()> {
        let mut scene = crate::test_scene::scene();
        let ids = scene_guids(&scene)?;
        let key = AccessoryKey { frame: 24, parent: Some((0, 1)), ..Default::default() };
        let saved = SavedAccessoryKey::capture(&key, &scene.actors, &ids)?;
        let mut tracks = vec![vec![saved]];
        let mut warnings = Vec::new();
        scene.actors[0].model.actor_guid = Some(crate::project::guid()?);
        assert!(restore_accessory_parents(&mut tracks, &scene.actors, &mut warnings).is_err());
        scene.actors[0].model.actor_guid = Some(ids[0].clone());
        scene.actors[0].model.bones[1].name = "別のボーン".into();
        assert!(restore_accessory_parents(&mut tracks, &scene.actors, &mut warnings).is_err());
        let model = &mut scene.actors[0].model;
        model.bones[2].name = "センター".into();
        model.bones[3].name = "センター".into();
        model.distinguish_channels();
        let error = restore_accessory_parents(&mut tracks, &scene.actors, &mut warnings).unwrap_err();
        assert!(error.to_string().contains("再指定"));
        assert_eq!(tracks[0][0].key.parent, key.parent);
        assert!(warnings.is_empty());
        Ok(())
    }

    #[test]
    fn dxr_layers_follow_undo_and_project_restore() -> Result<()> {
        use crate::edit::Document;
        use crate::export::{MapOutput, RenderMap, ShadowOutput};
        use crate::render::{DxrStyle, Shadows};

        let mut d = Document::new(crate::test_scene::scene(), None);
        let original = d.output.style.shadows;
        let dxr = DxrStyle {
            reflections: true,
            strength: 0.35,
            spread: 0.04,
            samples: 8,
            ..Default::default()
        };
        let shadows = ShadowOutput {
            ground: true,
            split_ground: true,
            caster: Some(0),
            clean: true,
            ..Default::default()
        };
        let maps = MapOutput {
            passes: vec![RenderMap::Normal, RenderMap::DepthExr],
            near: 8.,
            far: 80.,
        };
        assert_eq!(d.preview_style().look, crate::render::Look::Mmd);
        d.set_shadow_mode(Shadows::Dxr);
        d.set_look(crate::render::Look::Soft);
        d.set_look(crate::render::Look::Realistic);
        d.set_dxr(dxr);
        d.assign_render_layers(vec![], shadows.clone(), maps.clone());
        d.history(false);
        assert_eq!(d.output.shadow_mattes, ShadowOutput::default());
        assert_eq!(d.output.maps, MapOutput::default());
        assert_eq!(d.output.style.dxr, dxr);
        d.history(false);
        assert_eq!(d.output.style.dxr, DxrStyle::default());
        assert_eq!(d.output.style.shadows, Shadows::Dxr);
        assert_eq!(d.preview_style().look, crate::render::Look::Realistic);
        d.history(false);
        assert_eq!(d.preview_style().look, crate::render::Look::Soft);
        d.history(false);
        assert_eq!(d.preview_style().look, crate::render::Look::Mmd);
        assert_eq!(d.output.style.shadows, Shadows::Dxr);
        d.history(false);
        assert_eq!(d.output.style.shadows, original);
        for _ in 0..5 {
            d.history(true);
        }
        let saved = d.save_snapshot()?.0;
        let settings = decode_document(&encode_document(&saved)?)?.settings;
        let doc = Document::from_open(Path::new("layers.m3we"), crate::test_scene::scene(), settings)?;
        assert_eq!(doc.preview_style().look, crate::render::Look::Realistic);
        assert_eq!(doc.preview_style().shadows, Shadows::Dxr);
        assert_eq!(doc.output.style.dxr, dxr);
        assert_eq!(doc.output.shadow_mattes, shadows);
        assert_eq!(doc.output.maps, maps);
        Ok(())
    }

    #[test]
    fn new_light_matches_mmd_and_preserves_saved_lighting() -> Result<()> {
        use crate::edit::Document;
        use glam::Vec3;
        let mut doc = Document::new_blank();
        assert_eq!(doc.scene.lights.len(), 1);
        let light = &doc.scene.lights[0];
        assert_eq!(light.frame, 0);
        assert_eq!(light.direction, Vec3::new(-0.5, -1., 0.5));
        assert_eq!(doc.scene.light_at(0, 70.).color, Vec3::splat(0.602));
        for value in [Some(0.602), Some(0.7), None] {
            if let Some(value) = value {
                doc.scene.lights[0].color = Vec3::splat(value);
            } else {
                doc.scene.lights.clear();
            }
            let saved = doc.save_snapshot()?.0;
            let file = decode_document(&encode_document(&saved)?)?;
            let mut scene = crate::scene::blank();
            scene.lights = file.lights;
            let loaded = Document::from_open(Path::new("light.m3we"), scene, file.settings)?;
            assert_eq!(loaded.scene.lights.len(), usize::from(value.is_some()));
            assert_eq!(loaded.scene.light_at(0, 0.).color, Vec3::splat(value.unwrap_or(0.95)));
        }
        Ok(())
    }

    #[test]
    fn preview_clock_roundtrip() -> Result<()> {
        let mut d=crate::edit::Document::new_blank();
        assert_eq!(d.preview_hz,crate::edit::MONITOR_SYNC);
        for hz in [60,crate::edit::MONITOR_SYNC] {
            d.set_preview_hz(hz);
            let saved=d.save_snapshot()?.0;
            let settings=decode_document(&encode_document(&saved)?)?.settings;
            let tab=crate::edit::Document::from_open(Path::new("view.m3we"),crate::scene::blank(),settings)?;
            assert_eq!((tab.preview_hz,tab.speed),(hz,1.));
        }
        Ok(())
    }

    #[test]
    fn work_range_project_roundtrip_and_legacy_default() -> Result<()> {
        let mut d = crate::edit::Document::new(crate::test_scene::scene(), None);
        (d.start, d.last) = (10, 42);
        d.save_work_range("歌詞")?;
        (d.start, d.last) = (10, 18);
        d.save_work_range("目線")?;
        let mut saved = d.save_snapshot()?.0;
        let loaded = decode_document(&encode_document(&saved)?)?;
        let restored = crate::edit::Document::from_open(
            Path::new("work.m3we"), crate::test_scene::scene(), loaded.settings,
        )?;
        assert_eq!(restored.work_ranges, d.work_ranges);
        assert_eq!((restored.start, restored.last), (10, 18));
        // Saving during a lip sync audition retains the project's playback range.
        let project = d.save_snapshot_for_range((0, 120))?.0;
        let decoded = decode_document(&encode_document(&project)?)?;
        assert_eq!(decoded.settings.range, Some((0, 120)));
        assert_eq!((d.start, d.last), (10, 18));
        saved.settings.work_ranges[1].end = 9;
        assert!(decode_document(&encode_document(&saved)?).is_err());
        saved.settings.work_ranges.clear();
        let legacy = serde_json::to_string(&saved)?;
        assert!(!legacy.contains("\"work_ranges\""));
        assert!(decode_document(legacy.as_bytes()).is_err());
        assert!(decode_document(&encode_document(&saved)?)?.settings.work_ranges.is_empty());
        Ok(())
    }

    #[test]
    fn snapshot_shares_tracks_until_edit_and_saves_original_keys() -> Result<()> {
        let mut scene = crate::test_scene::scene();
        let _model = crate::test_scene::ModelFile::attach(&mut scene)?;
        let motion = &mut scene.actors[0].motion;
        let key = BoneKey { pos: glam::Vec3::X, ..Default::default() };
        for name in ["左腕", "右腕"] {
            motion.bones.insert(name.into(), vec![key.clone()]);
        }
        let face = motion::FaceKey { frame: 0, value: 0.75 };
        motion.faces.insert("まばたき".into(), vec![face.clone()]);

        let save = snapshot(&scene, Settings::default())?;
        let saved = &save.0.actors[0].motion;
        let live = &mut scene.actors[0].motion;
        for name in ["左腕", "右腕"] {
            assert_eq!(live.bones[name].as_ptr(), saved.bones[name].as_ptr());
        }
        assert_eq!(live.faces["まばたき"].as_ptr(), saved.faces["まばたき"].as_ptr());
        live.bones.get_mut("左腕").unwrap()[0].pos = glam::Vec3::Y;
        assert_ne!(live.bones["左腕"].as_ptr(), saved.bones["左腕"].as_ptr());
        assert_eq!(live.bones["右腕"].as_ptr(), saved.bones["右腕"].as_ptr());
        assert_eq!(live.faces["まばたき"].as_ptr(), saved.faces["まばたき"].as_ptr());
        assert_eq!(saved.bones["左腕"][0], key);

        let dir = std::env::temp_dir().join(format!(
            "M3WE-snapshot-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos()
        ));
        fs::create_dir(&dir)?;
        let path = dir.join("snapshot.m3we");
        let output = path.clone();
        let result = std::thread::spawn(move || save.write(&output, false))
            .join()
            .map_err(|_| anyhow::anyhow!("保存スレッドが異常終了しました"))
            .and_then(|write| write)
            .and_then(|_| read(&path));
        let _ = fs::remove_file(path);
        let _ = fs::remove_dir(dir);
        let restored = result?;
        let loaded = &restored.actors[0].motion;
        assert_eq!(loaded.bones["左腕"], [key]);
        assert_eq!(loaded.bones["右腕"], live.bones["右腕"]);
        assert_eq!(loaded.faces["まばたき"], [face]);
        assert_eq!(live.bones["左腕"][0].pos, glam::Vec3::Y);
        Ok(())
    }

    #[test]
    fn safe_project_save_and_face_camera_roundtrip() -> Result<()> {
        let dir = std::env::temp_dir().join(format!(
            "M3WE-save-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos()
        ));
        fs::create_dir(&dir)?;
        let source = dir.join("fixture.pmd");
        let renamed = dir.join("renamed.m3we");
        let project = dir.join("edit.m3we");
        let check = (|| -> Result<()> {
            // No mesh is needed to exercise the PMD base and a named expression.
            let mut data = b"Pmd".to_vec();
            data.extend(1f32.to_le_bytes());
            data.extend([0; 20 + 256 + 12 + 4]);
            data.extend(2u16.to_le_bytes());
            for (label, kind) in [("base", 0u8), ("smile", 3)] {
                data.extend(label.as_bytes());
                data.resize(data.len() + 20 - label.len() + 4, 0);
                data.push(kind);
            }
            File::create_new(&source)?.write_all(&data)?;
            File::create_new(&renamed)?.write_all(&data)?;
            let mut scene = read(&source)?;
            ensure!(scene.actors[0].model.morphs[0].name == "smile");
            let id = crate::project::guid()?;
            scene.actors[0].model.actor_guid = Some(id.clone());
            write(&project, &scene)?;
            scene.actors[0].motion.faces.insert(
                "smile".into(),
                vec![
                    motion::FaceKey {
                        frame: 0,
                        value: 0.0,
                    },
                    motion::FaceKey {
                        frame: 8,
                        value: 0.75,
                    },
                ],
            );
            scene.camera.push(CameraKey {
                frame: 16,
                distance: -28.,
                fov: 37.,
                target: glam::Vec3::Y * 10.,
                rotation: glam::Vec3::X * 0.25,
                perspective: false,
                curves: [[10, 12, 98, 116]; 6],
                ..Default::default()
            });
            for ext in ["pmd", "pmx", "pmm", "vmd", "vpd", "x"] {
                ensure!(write(&source.with_extension(ext), &scene).is_err());
            }
            ensure!(write(&renamed, &scene).is_err());
            ensure!(fs::read(&source)? == data && fs::read(&renamed)? == data);
            write(&project, &scene)?;
            let restored = read(&project)?;
            ensure!(restored.actors[0].model.actor_guid.as_ref() == Some(&id));
            let face = &restored.actors[0].motion.faces["smile"];
            ensure!(
                face.len() == 2
                    && face[0].frame == 0
                    && face[1].frame == 8
                    && face[1].value == 0.75
            );
            ensure!(serde_json::to_vec(&restored.camera)? == serde_json::to_vec(&scene.camera)?);
            ensure!(fs::read(&source)? == data);
            Ok(())
        })();
        for file in [project, renamed, source] {
            let _ = fs::remove_file(file);
        }
        let _ = fs::remove_dir(dir);
        check
    }

    #[test]
    fn current_pose_new_file_and_timed_import() -> Result<()> {
        let mut model = model::Model::default();
        model.bones.push(model::Bone {
            name: "腕".into(),
            ..Default::default()
        });
        model.morphs.push(model::Morph {
            name: "あ".into(),
            ..Default::default()
        });
        let mut scene = crate::scene::blank();
        let mut motion = Motion::default();
        let first = BoneKey {
            frame: 0,
            rot: glam::Quat::IDENTITY,
            curves: [[20, 20, 107, 107]; 4],
            ..Default::default()
        };
        let mut destination = BoneKey {
            frame: 16,
            ..first.clone()
        };
        destination.curves[2] = [10, 3, 64, 119];
        motion.bones.insert(
            "腕".into(),
            vec![
                first.clone(),
                BoneKey {
                    frame: 10,
                    pos: glam::Vec3::X * 2.,
                    ..first
                },
                destination.clone(),
            ],
        );
        motion.physics_off.insert("腕".into(), vec![16]);
        motion.faces.insert(
            "あ".into(),
            vec![
                motion::FaceKey {
                    frame: 0,
                    value: 0.0,
                },
                motion::FaceKey {
                    frame: 10,
                    value: 0.8,
                },
            ],
        );
        scene.actors.push(Actor {
            model,
            motion,
            accessory: vec![],
        });
        let dir = std::env::temp_dir().join(format!(
            "M3WE-pose-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos()
        ));
        fs::create_dir(&dir)?;
        let path = dir.join("sample.vpd");
        let check = (|| -> Result<()> {
            export_pose(&scene, 0, &path, 5)?;
            let original = fs::read(&path)?;
            ensure!(
                export_pose(&scene, 0, &path, 10).is_err(),
                "VPD が上書きされました"
            );
            import_at(&mut scene, 0, &path, 16)?;
            import_at(&mut scene, 0, &path, 20)?;
            let result = &scene.actors[0].motion;
            ensure!(result.bones["腕"].len() == 4 && result.bones["腕"][0].pos == glam::Vec3::ZERO);
            ensure!(result.bones["腕"][2].curves == destination.curves);
            ensure!(
                result.bones["腕"][2].pos == glam::Vec3::X && result.physics_off["腕"] == [16, 20]
            );
            ensure!(result.faces["あ"][2].frame == 16 && result.faces["あ"][2].value == 0.4);
            ensure!(fs::read(&path)? == original);
            Ok(())
        })();
        let _ = fs::remove_file(path);
        let _ = fs::remove_dir(dir);
        check
    }

    #[test]
    fn pose_knots_keep_curves_flags_and_neighboring_keys() -> Result<()> {
        let mut actor = Actor {
            model: model::Model::default(),
            motion: Motion::default(),
            accessory: vec![],
        };
        actor.model.bones.push(model::Bone {
            name: "腕".into(),
            ..Default::default()
        });
        let old = BoneKey {
            frame: 0,
            curves: [[12, 17, 41, 88]; 4],
            ..Default::default()
        };
        actor.motion.bones.insert(
            "腕".into(),
            vec![
                old.clone(),
                BoneKey {
                    frame: 8,
                    ..old.clone()
                },
            ],
        );
        actor.motion.physics_off.insert("腕".into(), vec![0, 8]);
        let mut source = Motion::default();
        let new = BoneKey {
            pos: glam::Vec3::X,
            ..Default::default()
        };
        source.bones.insert("腕".into(), vec![new.clone()]);
        source.bones.insert("別のモデル".into(), vec![new]);
        source.faces.insert("未割当の表情".into(), vec![motion::FaceKey { frame: 0, value: 0.6 }]);
        assert!(apply_model(&mut actor, &mut source.clone(), true)?);
        assert_eq!(actor.motion.bones.len(), 2);
        assert_eq!(actor.motion.bones["別のモデル"][0].pos, glam::Vec3::X);
        assert_eq!(actor.motion.faces["未割当の表情"][0].value, 0.6);
        assert_eq!(actor.motion.bones["腕"][0].pos, glam::Vec3::X);
        assert_eq!(actor.motion.bones["腕"][0].curves, old.curves);
        assert_eq!(actor.motion.physics_off["腕"], [0, 8]);
        assert!(apply_model(&mut actor, &mut source, false)?);
        assert!(actor.motion.bones.contains_key("別のモデル"));
        assert_eq!(actor.motion.physics_off["腕"], [8]);
        assert_eq!(actor.motion.bones["腕"][1].frame, 8);
        Ok(())
    }
}
