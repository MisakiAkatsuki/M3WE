//! A missing local PMM or M3WE reference can be resolved explicitly for one import.
//! Choices are scoped to the source file and slot. Never scan a directory,
//! follow a network reference, rename a model, or write back into a PMM.
use crate::{
    edit::Document,
    model::Model,
    motion::{self, Scene},
    project::{self, Settings},
    track::Target,
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::{HashMap, HashSet},
    fmt, io,
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Missing {
    source: PathBuf,
    slot: usize,
    pub name: String,
    pub reference: String,
    pub extension: String,
    pub(crate) legacy_model: bool,
}
impl Missing {
    fn native_model(&self) -> bool {
        ext(&self.source) == "m3we" && matches!(self.extension.as_str(), "pmd" | "pmx")
    }
}
impl fmt::Display for Missing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.legacy_model {
            return f.write_str("旧版の内蔵モデルを使用した作品です。M3WE の画面で開き、代わりの PMX または PMD を選んで別名で保存してください。");
        }
        if self.native_model() {
            return write!(
                f,
                "「{}」の参照先が見つかりません。PMX または PMD モデルを選択してください。",
                self.name
            );
        }
        write!(
            f,
            "「{}」の参照先が見つかりません。{} ファイルを選択してください。",
            self.name,
            self.extension.to_ascii_uppercase()
        )
    }
}
impl std::error::Error for Missing {}
#[derive(Default, Clone)]
pub struct Choices(HashMap<Missing, PathBuf>, HashMap<usize, PathBuf>, project::repair::Replacements);
fn ext(path: &Path) -> String {
    path.extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

impl Choices {
    pub(crate) fn replacements(&self)->&project::repair::Replacements {&self.2}
    pub(crate) fn accept_folder(&mut self,list:&mut project::repair::Inventory,plan:project::repair::Replacements) {
        list.accept(plan,&mut self.2);
    }

    pub(crate) fn legacy_model(&self, source: &Path, slot: usize) -> Result<PathBuf> {
        let missing = Missing {
            source: source.to_owned(),
            slot,
            name: "旧版の内蔵モデル".into(),
            reference: String::new(),
            extension: "pmx".into(),
            legacy_model: true,
        };
        self.resolve(missing)
    }

    pub(crate) fn project_model(
        &self,
        source: &Path,
        slot: usize,
        reference: &Path,
    ) -> Result<PathBuf> {
        let extension = ext(reference);
        ensure!(
            (reference.is_absolute() || crate::asset_path::file_name(reference).is_some())
                && matches!(extension.as_str(), "pmd" | "pmx" | "x"),
            "参照先にはローカルのモデルまたはアクセサリを指定してください"
        );
        if reference.is_absolute() && let Some(existing) = local_candidate(reference)? {
            return Ok(existing);
        }
        let missing = Missing {
            source: source.to_owned(),
            slot,
            name: crate::asset_path::file_name(reference).map(str::to_owned)
                .unwrap_or_else(|| reference.file_name().unwrap_or_default().to_string_lossy().into_owned()),
            reference: reference.to_string_lossy().into_owned(),
            extension,
            legacy_model: false,
        };
        self.resolve(missing)
    }

    fn resolve(&self, missing: Missing) -> Result<PathBuf> {
        match self.0.get(&missing) {
            Some(selected) => project::local(selected, false),
            None => Err(missing.into()),
        }
    }

    // Only used after verifying the original PMM and the replacement digest.
    pub(crate) fn reconnect(&mut self, slot: usize, verified: PathBuf) {
        self.1.insert(slot, verified);
    }
    pub fn select(&mut self, missing: &Missing, path: &Path) -> Result<()> {
        if missing.native_model() {
            ensure!(matches!(ext(path).as_str(), "pmx" | "pmd"), "PMX または PMD モデルを選択してください");
        } else {
            ensure!(
                ext(path) == missing.extension,
                "参照先には .{} を選択してください",
                missing.extension
            );
        }
        let path = project::local(path, false)?;
        self.0.insert(missing.clone(), path);
        Ok(())
    }
}
pub fn open_pmm(path: &Path, choices: &Choices) -> Result<(Scene, Settings)> {
    motion::open_pmm_with(path, choices)
}

pub(crate) fn reopen(path: &Path, choices: &Choices) -> Result<Document> {
    let source = project::local(path, false)?;
    let (scene, settings) = match ext(&source).as_str() {
        "m3we" => project::load_project(&source, choices)?,
        "pmm" => open_pmm(&source, choices)?,
        _ => bail!("M3WE または PMM プロジェクトを選択してください"),
    };
    let mut doc = Document::from_open(&source, scene, settings)?;
    if choices.0.keys().any(|m| m.source == source && m.legacy_model) {
        // A model replacement can change the pose. Save as a new project by
        // default, including when the replaced actor is in a parked scene.
        doc.path = None;
        doc.name = format!("{}-relinked", source.file_stem().unwrap_or_default().to_string_lossy());
        if let Some(book) = &mut doc.book {
            for scene in book.parked.values_mut() {
                scene.path = None;
                scene.name.clone_from(&doc.name);
            }
        }
    }
    doc.mark();
    Ok(doc)
}
pub(crate) struct Session<'a> {
    pub source: &'a Path,
    pub choices: &'a Choices,
    pub notices: Vec<String>,
    pub selected_slots: std::collections::BTreeSet<usize>,
}
fn local_candidate(path: &Path) -> Result<Option<PathBuf>> {
    match project::local(path, false) {
        Ok(local) => Ok(Some(local)),
        Err(e)
            if e.downcast_ref::<io::Error>()
                .is_some_and(|e| e.kind() == io::ErrorKind::NotFound) =>
        {
            Ok(None)
        }
        Err(e) => Err(e),
    }
}
fn reference_parts<'a>(
    reference: &'a str,
    allowed: &[&str],
) -> Result<(&'a Path, Vec<&'a str>, usize)> {
    let raw = Path::new(reference);
    let parts: Vec<_> = reference.split(['\\', '/']).collect();
    let disk = crate::asset_path::drive(reference);
    let user = parts
        .iter()
        .rposition(|p| p.eq_ignore_ascii_case("UserFile"))
        .map_or(0, |i| i + 1);
    // Legacy MMD samples can contain a single leading slash before an
    // obsolete UserFile prefix. Only the suffix below UserFile is used.
    // Two leading separators (UNC and device paths) always fail here.
    let anchored = reference.starts_with(['\\', '/']);
    ensure!(
        !reference.is_empty()
            && (!anchored || user > 0 || reference.starts_with('/'))
            && !reference.contains('\0')
            && allowed.contains(&ext(raw).as_str())
            && parts[usize::from(disk || anchored)..]
                .iter()
                .all(|p| *p == "."
                    || (!p.is_empty()
                        && *p != ".."
                        && !p.contains(':')
                        && !p.ends_with([' ', '.']))),
        "PMM に使用できない参照先があります。ローカルの正しいファイルを指定してください"
    );
    Ok((raw, parts, user))
}
impl Session<'_> {
    pub(crate) fn optional(&self, raw: &str, allowed: &[&str]) -> Result<Option<PathBuf>> {
        let root = self.source.parent().context("PMM の親フォルダーがありません")?;
        match pmm_asset(root, raw, allowed) {
            Ok(None) => self.choices.replacements().pmm(self.source, raw),
            Ok(found) => Ok(found),
            Err(_) => Ok(None),
        }
    }

    pub fn resolve(
        &mut self,
        root: &Path,
        slot: usize,
        name: &str,
        reference: &str,
        allowed: &[&str],
    ) -> Result<(PathBuf, bool)> {
        let spec = reference_parts(reference, allowed)?;
        let (raw, parts, _) = &spec;
        let extension = ext(raw);
        let missing = Missing {
            source: self.source.to_owned(),
            slot,
            legacy_model: false,
            name: if name.is_empty() {
                parts.last().unwrap().to_string()
            } else {
                name.to_owned()
            },
            reference: reference.to_owned(),
            // PMM carries the transform already; a missing VAC can be
            // repaired by explicitly selecting its underlying X mesh.
            extension: if extension == "vac" {
                "x".into()
            } else {
                extension
            },
        };
        if let Some(selected) = self.choices.0.get(&missing).or_else(|| self.choices.1.get(&slot)) {
            let path = project::local(selected, false)?;
            self.selected_slots.insert(slot);
            self.notices.push(format!(
                "参照先を再指定　{} → {}",
                missing.name,
                path.display()
            ));
            return Ok((path, true));
        }
        if let Some(found) = find_pmm_asset(root, spec)? {
            return Ok((found, false));
        }
        if let Some(path) = self.choices.replacements().pmm(self.source, reference)? {
            self.selected_slots.insert(slot);
            self.notices.push(format!("参照先を再指定　{} → {}", missing.name, path.display()));
            return Ok((path, true));
        }
        Err(missing.into())
    }
}

// Models, accessories, WAV and both backdrop records must resolve identically
// when they are saved beside the PMM. Never probe an unrelated absolute path.
pub(crate) fn pmm_asset(root: &Path, reference: &str, allowed: &[&str]) -> Result<Option<PathBuf>> {
    find_pmm_asset(root, reference_parts(reference, allowed)?)
}

fn find_pmm_asset(root: &Path, (raw, parts, user): (&Path, Vec<&str>, usize)) -> Result<Option<PathBuf>> {
    #[cfg(windows)]
    let project_dir = root.to_str().and_then(|s| s.strip_prefix(r"\\?\"))
        .map(Path::new).unwrap_or(root);
    #[cfg(not(windows))]
    let project_dir = root;
    let relative = |start: usize| parts[start..].iter().copied()
        .filter(|p| *p != ".").collect::<PathBuf>();
    // Prefer a portable UserFile tree, then the original in-project path.
    // A PMM inside UserFile may instead refer to the tree without its prefix.
    if user > 0 && let Some(found) = local_candidate(&root.join(relative(user - 1)))? {
        return Ok(Some(found));
    }
    let text = raw.to_str().unwrap_or_default();
    let absolute = crate::asset_path::drive(text) || text.starts_with(['/', '\\']);
    if raw.is_absolute() && raw.starts_with(project_dir) {
        if let Some(found) = local_candidate(raw)? {
            return Ok(Some(found));
        }
    } else if !absolute
        && let Some(found) = local_candidate(&root.join(relative(0)))?
    {
        return Ok(Some(found));
    }
    if user > 0 && let Some(found) = local_candidate(&root.join(relative(user)))? {
        return Ok(Some(found));
    }
    if let Some(name) = parts.last()
        && let Some(found) = local_candidate(&root.join(name))?
    {
        return Ok(Some(found));
    }
    if user > 0 && raw.is_absolute() && crate::asset_path::drive(text) {
        return local_candidate(raw);
    }
    Ok(None)
}
pub(crate) fn verify_pmm(
    model: &Model,
    bones: &[String],
    faces: &[String],
    controls: &[usize],
) -> Result<()> {
    let same_bones = bones
        .iter()
        .map(String::as_str)
        .eq(model.bones.iter().map(|b| b.name.as_str()));
    let mut faces = faces;
    if model.has_base
        && faces.len() == model.morphs.len() + 1
        && faces[0].eq_ignore_ascii_case(model.pmm_base.as_deref().unwrap_or("base"))
    {
        faces = &faces[1..];
    }
    let same_faces = faces
        .iter()
        .map(String::as_str)
        .eq(model.morphs.iter().map(|m| m.name.as_str()));
    let unique = |list: &[String]| list.iter().collect::<HashSet<_>>().len() == list.len();
    let mut expected: Vec<_> = model.iks.iter().map(|ik| ik.target).collect();
    expected.sort_unstable();
    let mut actual = controls.to_vec();
    actual.sort_unstable();
    ensure!(
        same_bones && same_faces && actual == expected && unique(bones) && unique(faces),
        "「{}」は PMM のボーン・表情・IK の構成と一致しないか、同名の項目があります",
        model.name
    );
    Ok(())
}
pub(crate) fn verify_kind(path: &Path, model: &Model, accessory: bool) -> Result<()> {
    use std::io::Read;
    let mut header = [0u8; 4];
    std::fs::File::open(path)?.read_exact(&mut header)?;
    let valid = match ext(path).as_str() {
        "pmx" => !accessory && &header == b"PMX " && model.pmx,
        "pmd" => !accessory && header.starts_with(b"Pmd") && !model.pmx,
        "x" => accessory && &header == b"xof ",
        _ => false,
    };
    ensure!(valid, "選択したファイルの内容がモデルの形式と一致しません");
    Ok(())
}

type Address = Option<(usize, usize)>;
#[derive(Default)]
struct Redirect {
    camera: Vec<(usize, Address)>,
    accessories: Vec<(usize, usize, Address)>,
    switches: Vec<(usize, usize, crate::parenting::Links)>,
}
impl Redirect {
    fn build(scene: &Scene, slot: usize, new: &Model) -> Result<Self> {
        let mut moves = Self::default();
        let prior = &scene.actors[slot].model;
        let mut indices = HashMap::new();
        for (i, b) in new.bones.iter().enumerate() {
            indices
                .entry(&b.name)
                .and_modify(|id| *id = None)
                .or_insert(Some(i));
        }
        let remap = |index: usize| -> Result<usize> {
            let old = prior
                .bones
                .get(index)
                .context("変更前の親ボーンが見つかりません")?;
            if new.bones.get(index).is_some_and(|b| b.name == old.name) {
                return Ok(index);
            }
            indices.get(&old.name).copied().flatten().with_context(||format!(
                "変更先に「{}」が見つからないか、同名のボーンが複数あります。先に外部親・カメラ・アクセサリの参照を解除してください",old.name
            ))
        };
        let redirect = |address: Address| -> Result<Address> {
            if let Some((owner, index)) = address
                && owner == slot
            {
                return Ok(Some((owner, remap(index)?)));
            }
            Ok(address)
        };
        for (index, k) in scene.camera.iter().enumerate() {
            let next = redirect(k.parent)?;
            if k.parent != next {
                moves.camera.push((index, next))
            }
        }
        for (i, a) in scene.actors.iter().enumerate() {
            for (index, k) in a.accessory.iter().enumerate() {
                let next = redirect(k.parent)?;
                if k.parent != next {
                    moves.accessories.push((i, index, next))
                }
            }
            for (j, k) in a.motion.switches.iter().enumerate() {
                let Some(map) = &k.parents else { continue };
                if map.is_empty()
                    || (i != slot
                        && map
                            .values()
                            .all(|link| link.parent.is_none_or(|(p, _)| p != slot)))
                {
                    continue;
                }
                let mut linked = crate::parenting::Links::new();
                for (&child, p) in map {
                    let new_child = if child >= 0 && slot == i {
                        remap(child as usize)? as i32
                    } else {
                        child
                    };
                    let mut p = p.clone();
                    p.parent = redirect(p.parent)?;
                    ensure!(
                        linked.insert(new_child, p).is_none(),
                        "変更先で外部親が重複します"
                    );
                }
                if &linked != map {
                    moves.switches.push((i, j, linked))
                }
            }
        }
        Ok(moves)
    }
    fn apply(self, scene: &mut Scene) {
        for (i, target) in self.camera {
            scene.camera[i].parent = target
        }
        for (i, j, target) in self.accessories {
            scene.actors[i].accessory[j].parent = target
        }
        for (i, j, links) in self.switches {
            scene.actors[i].motion.switches[j].parents = Some(links)
        }
    }
}
pub struct Pending {
    pub(crate) impact: Impact,
    id: u64,
    version: u64,
    actor: usize,
    model: Model,
    moves: Redirect,
    cache: crate::physics::Cache,
}

#[derive(Default)]
pub(crate) struct Impact {
    pub before: PathBuf,
    pub after: PathBuf,
    pub(crate) images:crate::model::images::Links,
    pub(crate) missing_images:Vec<String>,
    pub assigned_keys: usize,
    pub missing_keys: usize,
    pub missing_ik: usize,
    pub missing_switches: usize,
    pub tracks: Vec<MissingTrack>,
    pub released: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum TrackType {
    Bone,
    Face,
    Ik,
}

pub(crate) struct MissingTrack {
    pub kind: TrackType,
    pub name: String,
    pub count: usize,
    pub first: u32,
    pub last: u32,
}
// Keep only the selected file and destination identity alive across the read.
// A later request can supersede this one even if the same path is chosen again.
#[derive(Clone)]
pub(crate) struct Request(Arc<Replacement>);
struct Replacement {
    tab: u64,
    version: u64,
    actor: usize,
    accessory: bool,
    path: PathBuf,
}
impl Request {
    pub(crate) fn capture(d: &Document, path: &Path) -> Result<Self> {
        ensure!(
            !d.has_drafts(),
            "未登録のポーズを登録するか破棄してください"
        );
        let actor = d
            .scene
            .actors
            .get(d.actor)
            .context("変更するモデルを選択してください")?;
        let accessory = !actor.accessory.is_empty();
        let extension = ext(path);
        if accessory {
            ensure!(extension == "x", "X アクセサリを選択してください")
        } else {
            ensure!(
                matches!(extension.as_str(), "pmd" | "pmx"),
                "PMD または PMX を選択してください"
            )
        }
        Ok(Self(Arc::new(Replacement {
            tab: d.mcp_id,
            version: d.version,
            actor: d.actor,
            accessory,
            path: path.to_owned(),
        })))
    }
    pub(crate) fn current(&self, d: &Document) -> bool {
        let target = &self.0;
        d.mcp_id == target.tab
            && d.version == target.version
            && d.actor == target.actor
            && d.scene
                .actors
                .get(target.actor)
                .is_some_and(|a| a.accessory.is_empty() != target.accessory)
            && !d.has_drafts()
    }
    pub(crate) fn duplicate(&self, d: &Document, path: &Path) -> bool {
        self.current(d)
            && self
                .0
                .path
                .as_os_str()
                .eq_ignore_ascii_case(path.as_os_str())
    }
    pub(crate) fn active(&self, request: &Option<Self>) -> bool {
        request
            .as_ref()
            .is_some_and(|other| Arc::ptr_eq(&self.0, &other.0))
    }
    pub(crate) fn read(&self) -> Result<Model> {
        let path = project::local(&self.0.path, false)?;
        let next = crate::model::load(&path)?;
        verify_kind(&path, &next, self.0.accessory)?;
        ensure!(
            self.0.accessory || !next.bones.is_empty(),
            "操作できるボーンがありません"
        );
        Ok(next)
    }
    pub(crate) fn prepare(&self, d: &Document, model: Model) -> Result<Pending> {
        ensure!(self.current(d), "対象のタブまたはモデルが変わりました");
        plan(d, self.0.actor, model)
    }
}
fn plan(d: &Document, actor: usize, model: Model) -> Result<Pending> {
    let a = &d.scene.actors[actor];
    let moves = Redirect::build(&d.scene, actor, &model)?;
    let (cache, released) = d.cache.replacement(actor, &model);
    let mut impact = Impact {
        before: a.model.path.clone(),
        after: model.path.clone(),
        images:model.previous_images(&a.model),
        missing_images:model.missing_images(),
        released,
        ..Default::default()
    };
    let mut bones = HashMap::<&str, usize>::new();
    let mut morphs = HashMap::<&str, usize>::new();
    let mut ik = HashMap::<&str, usize>::new();
    for b in &model.bones {
        *bones.entry(&b.name).or_default() += 1;
        if b.ik.is_some() {
            *ik.entry(&b.name).or_default() += 1;
        }
    }
    for m in &model.morphs {
        *morphs.entry(&m.name).or_default() += 1;
    }

    // Key counts and extents are available without copying or walking the
    // track. IK switches share frames, so collect their ranges in one pass.
    for (name, keys) in &a.motion.bones {
        if let (Some(first), Some(last)) = (keys.first(), keys.last()) {
            impact.track(TrackType::Bone, name, bones.get(name.as_str()), keys.len(), first.frame, last.frame)?;
        }
    }
    for (name, keys) in &a.motion.faces {
        if let (Some(first), Some(last)) = (keys.first(), keys.last()) {
            impact.track(TrackType::Face, name, morphs.get(name.as_str()), keys.len(), first.frame, last.frame)?;
        }
    }
    let mut switches = HashMap::new();
    for key in &a.motion.switches {
        for name in key.ik.keys() {
            let entry = switches.entry(name.as_str()).or_insert((0, key.frame, key.frame));
            entry.0 += 1;
            entry.2 = key.frame;
        }
    }
    for (name, (count, first, last)) in switches {
        impact.track(TrackType::Ik, name, ik.get(name), count, first, last)?;
    }
    impact.tracks.sort_unstable_by(|a, b| {
        (a.kind, a.first, &a.name).cmp(&(b.kind, b.first, &b.name))
    });
    Ok(Pending {
        impact,
        id: d.mcp_id,
        version: d.version,
        actor,
        model,
        moves,
        cache,
    })
}
impl Impact {
    fn track(&mut self, kind: TrackType, name: &str, matches: Option<&usize>, count: usize, first: u32, last: u32) -> Result<()> {
        match matches.copied().unwrap_or_default() {
            0 => {
                if kind == TrackType::Ik {
                    self.missing_ik += 1;
                    self.missing_switches += count;
                } else {
                    self.missing_keys += count;
                }
                self.tracks.push(MissingTrack { kind, name: name.to_owned(), count, first, last });
            }
            1 if kind != TrackType::Ik => self.assigned_keys += count,
            1 => {}
            _ => bail!("変更先で「{name}」が重複しています。対応先を一意に決められません"),
        }
        Ok(())
    }
}
impl Pending {
    pub(crate) fn keep_images(&mut self) {
        self.model.link_images(&self.impact.images);
    }
    pub fn apply(self, d: &mut Document) -> Result<()> {
        ensure!(
            self.id == d.mcp_id
                && self.version == d.version
                && self.actor == d.actor
                && self.actor < d.scene.actors.len()
                && !d.has_drafts(),
            "編集中のシーンが変わりました。変更先を選び直してください"
        );
        let i = self.actor;
        self.moves.apply(&mut d.scene);
        let a = &mut d.scene.actors[i];
        let guid = a.model.actor_guid.take();
        let placement = a.model.vac_source.take();
        a.model = self.model;
        a.model.actor_guid = guid;
        a.model.vac_source = placement;
        d.actor_tools.invalidate_fingers(i);
        let target = match &d.target {
            Target::Bone(n, k) if *n == i && a.model.bones.iter().any(|b| b.name == *k) => {
                d.target.clone()
            }
            Target::Face(n, k) if *n == i && a.model.morphs.iter().any(|b| b.name == *k) => {
                d.target.clone()
            }
            _ => Document::actor_target(&d.scene, i),
        };
        d.refresh_toon();
        d.cache = self.cache;
        d.parenting = Default::default();
        // A matching name on the new model is not consent to move keys there.
        // Drop both searches and the armed destination only on successful replacement.
        d.assignment = Default::default();
        d.undo.clear();
        d.redo.clear();
        d.surface_edits.clear();
        d.matte_edits.clear();
        let mut range_scopes = std::mem::take(&mut d.timeline.range_scopes);
        range_scopes.remove(&Some(i));
        d.timeline = Default::default();
        d.timeline.range_scopes = range_scopes;
        d.draft.changes.clear();
        d.group = 0;
        d.query.clear();
        d.choose(target);
        d.mark();
        if !self.impact.tracks.is_empty() {
            d.warnings.push(format!(
                "「{}」に未割り当てのトラックが {} 本あります。キーは保持しています。",
                d.scene.actors[i].model.name, self.impact.tracks.len()
            ));
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        model::Bone,
        motion::{Actor, BoneKey, CameraKey, Motion, ParentLink, SwitchKey},
    };
    fn model(names: &[&str]) -> Model {
        Model {
            bones: names
                .iter()
                .map(|name| Bone {
                    name: name.to_string(),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }
    }
    #[test]
    fn pmm_local_absolute_reference_stays_within_the_project() -> Result<()> {
        let root = std::env::temp_dir().join(format!("m3we-pmm-local-{}", std::process::id()));
        std::fs::create_dir(&root)?;
        let path = root.join("companion.pmd");
        std::fs::write(&path, b"model")?;
        let canonical_root = root.canonicalize()?;
        let source = canonical_root.join("scene.pmm");
        let choices = Choices::default();
        let mut session = Session {
            source: &source, choices: &choices, notices: vec![], selected_slots: Default::default(),
        };
        let reference = path.to_str().unwrap();
        let result = session.resolve(&canonical_root, 0, "A", reference, &["pmd"]);
        let outside = session.resolve(&canonical_root.join("other"), 0, "A", reference, &["pmd"]);
        // A short TEMP alias and its resolved directory can have different
        // spellings. Preserve the scope and no-relink assertions.
        let resolved = result.and_then(|(file, changed)| Ok((file.canonicalize()?, changed)));
        std::fs::remove_file(&path)?;
        std::fs::remove_dir(&root)?;
        assert_eq!(resolved?, (canonical_root.join("companion.pmd"), false));
        assert!(outside.unwrap_err().downcast_ref::<Missing>().is_some());
        Ok(())
    }
    #[test]
    fn missing_local_reference_and_scope() -> Result<()> {
        let allowed = &["pmx", "pmd"];
        for path in [
            r"\\host\UserFile\Model\a.pmx",
            r"//host/UserFile/a.pmd",
            r"\\?\C:\a.pmd",
            r"../escape.pmd",
            r"C:test.pmx",
            r"item:alt.pmd",
            r"a.txt",
        ] {
            assert!(reference_parts(path, allowed).is_err(), "{path}")
        }
        let (_, parts, user) = reference_parts(r"\DownLoad\Legacy\UserFile\Model\a.pmd", allowed)?;
        assert_eq!(&parts[user..], &["Model", "a.pmd"]);
        let choices = Choices::default();
        let root = std::env::temp_dir();
        let source = root.join("relink-scope.pmm");
        let mut session = Session {
            source: &source,
            choices: &choices,
            notices: vec![],
            selected_slots: Default::default(),
        };
        let raw = "m3we-missing-scope.pmx";
        let err = session
            .resolve(&root, 0, "A", raw, allowed)
            .context("PMM モデル 1")
            .unwrap_err();
        let info = err.downcast_ref::<Missing>().unwrap();
        assert_eq!(info.extension, "pmx");
        let mut selected = Choices::default();
        assert!(selected.select(info, Path::new("other.pmd")).is_err());
        // Only an explicit choice for this document, slot, and reference
        // may take precedence over the original lookup.
        let mut other = info.clone();
        other.slot = 1;
        selected
            .0
            .insert(info.clone(), PathBuf::from("selected.pmx"));
        assert!(!selected.0.contains_key(&other));
        let rig = model(&["頭", "足"]);
        verify_pmm(&rig, &["頭".into(), "足".into()], &[], &[])?;
        assert!(verify_pmm(&rig, &["足".into(), "頭".into()], &[], &[]).is_err());
        assert!(verify_pmm(&rig, &["頭".into(), "足".into()], &[], &[1]).is_err());
        Ok(())
    }
    #[test]
    fn replacement_review_counts_keys_and_all_unassigned_ranges() -> Result<()> {
        let mut scene = crate::scene::blank();
        let mut motion = Motion::default();
        motion.bones.insert("頭".into(), [2, 8].map(|frame| BoneKey { frame, ..Default::default() }).to_vec());
        for i in 0..6 {
            motion.bones.insert(format!("腕{i}"), vec![BoneKey { frame: 30 - i, ..Default::default() }]);
        }
        motion.faces.insert("笑い".into(), [4, 17, 21].map(|frame|
            crate::motion::FaceKey { frame, value: 0.5 }
        ).to_vec());
        for frame in [1, 12, 20] {
            motion.switches.push(SwitchKey {
                frame,
                ik: [("足IK".to_owned(), frame != 12)].into(),
                ..Default::default()
            });
        }
        scene.actors.push(Actor { motion, model: model(&["頭"]), accessory: vec![] });
        let doc = Document::new(scene, None);
        let impact = plan(&doc, 0, model(&["頭"]))?.impact;
        assert_eq!((impact.assigned_keys, impact.missing_keys), (2, 9));
        assert_eq!((impact.missing_ik, impact.missing_switches), (1, 3));
        assert_eq!(impact.tracks.len(), 8);
        assert_eq!(impact.tracks[0].first, 25);
        let face = &impact.tracks[6];
        assert_eq!((face.kind, face.first, face.last, face.count), (TrackType::Face, 4, 21, 3));
        let ik = &impact.tracks[7];
        assert_eq!((ik.kind, ik.first, ik.last, ik.count), (TrackType::Ik, 1, 20, 3));
        Ok(())
    }

    #[test]
    fn replace_preserves_motion_and_remaps_camera_and_parent() -> Result<()> {
        use crate::sheet::curves::Scope;
        let mut scene = crate::scene::blank();
        for names in [["頭", "左腕"], ["子", "足"]] {
            scene.actors.push(Actor {
                model: model(&names),
                motion: Motion::default(),
                accessory: vec![],
            });
        }
        scene.actors[0].motion.bones.insert(
            "左腕".into(),
            vec![BoneKey {
                frame: 23,
                ..Default::default()
            }],
        );
        scene.camera.push(CameraKey {
            parent: Some((0, 0)),
            ..Default::default()
        });
        scene.actors[1].motion.switches.push(SwitchKey {
            parents: Some(
                [(
                    -1,
                    ParentLink {
                        parent: Some((0, 0)),
                        ..Default::default()
                    },
                )]
                .into(),
            ),
            ..Default::default()
        });
        let mut d = Document::new(scene, None);
        let actor_guid = d.scene.actors[0].model.actor_guid.clone();
        assert!(actor_guid.is_some());
        assert!(plan(&d, 0, model(&["胸"])).is_err());
        assert_eq!(d.scene.camera[0].parent, Some((0, 0)));
        let path = Path::new("model.pmx");
        let request = Request::capture(&d, path)?;
        assert!(request.duplicate(&d, path));
        assert!(request.active(&Some(request.clone())));
        assert!(!request.active(&Some(Request::capture(&d, path)?)));
        assert!(!request.current(&Document::new(crate::scene::blank(), None)));
        let pending = request.prepare(&d, model(&["胸", "頭"]))?;
        d.timeline.range_scopes.insert(Some(0), Scope::Bones);
        d.timeline.range_scopes.insert(Some(1), Scope::Faces);
        d.assignment.source_query = "左".into();
        d.assignment.target_query = "腕".into();
        d.actor = 1;
        assert!(request.prepare(&d, model(&["胸", "頭"])).is_err());
        assert!(pending.apply(&mut d).is_err());
        assert!(d.timeline.range_scopes.get(&Some(0)) == Some(&Scope::Bones));
        assert_eq!(d.assignment.target_query, "腕");
        assert_eq!(d.scene.camera[0].parent, Some((0, 0)));
        d.actor = 0;
        let prepared = request.prepare(&d, model(&["胸", "頭"]))?;
        assert_eq!(prepared.impact.tracks.len(), 1);
        assert_eq!(prepared.impact.missing_keys, 1);
        assert_eq!(d.scene.actors[0].model.bones[0].name, "頭");
        prepared.apply(&mut d)?;
        assert!(!d.timeline.range_scopes.contains_key(&Some(0)));
        assert!(d.timeline.range_scopes.get(&Some(1)) == Some(&Scope::Faces));
        assert!(d.assignment.source_query.is_empty() && d.assignment.target_query.is_empty());
        assert!(!request.current(&d));
        assert_eq!(d.scene.actors[0].model.actor_guid, actor_guid);
        assert_eq!(d.scene.actors[0].motion.bones["左腕"][0].frame, 23);
        assert_eq!(d.scene.camera[0].parent, Some((0, 1)));
        assert_eq!(
            d.scene.actors[1].motion.switches[0]
                .parents
                .as_ref()
                .unwrap()[&-1]
                .parent,
            Some((0, 1))
        );
        let stale = plan(&d, 0, model(&["頭", "左腕"]))?;
        d.mark();
        assert!(stale.apply(&mut d).is_err());
        assert_eq!(d.scene.camera[0].parent, Some((0, 1)));
        Ok(())
    }
}
