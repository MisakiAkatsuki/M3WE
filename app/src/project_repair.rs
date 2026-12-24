//! Review a user's replacement folder against the missing references in all
//! scenes. Use only suffixes of validated paths, never a recursive disk search.
use super::{Document, local, read_document, relocate_sources, toon_dir};
use crate::asset_path;
use anyhow::{Result, ensure};
use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
};

const MAX_PATHS: usize = 4096;

#[derive(Clone, Default)]
pub(crate) struct Replacements {
    source: PathBuf,
    pub(crate) links: BTreeMap<PathBuf, PathBuf>,
}

#[derive(Default)]
pub(crate) struct Inventory {
    source: PathBuf,
    // true means a directory containing shared toon maps.
    missing: BTreeMap<PathBuf, bool>,
    image_names: BTreeMap<PathBuf, PathBuf>,
}

fn visit(doc: &mut Document, mut f: impl FnMut(&mut PathBuf, bool)) {
    for actor in &mut doc.actors {
        if actor.builtin.is_none() {
            f(&mut actor.path, false);
            for image in actor.texture_links.values_mut() {
                f(image, false)
            }
        }
    }
    let job = &mut doc.settings.job;
    for path in [&mut job.audio, &mut job.plate].into_iter().flatten() {
        f(path, false)
    }
    if let Some(image) = &mut job.still_plate {
        f(&mut image.path, false)
    }
    if let Some(toon) = &mut job.shared_toon {
        f(toon, true)
    }
}

fn valid(path: &Path, folder: bool) -> Option<PathBuf> {
    if !path.is_absolute() {
        return None;
    }
    if folder {
        toon_dir(path).ok()
    } else {
        local(path, false).ok()
    }
}

// PMM can also store relative Windows names. Only paths validated by
// the PMM reader enter the inventory. Do not ask the OS to resolve them.
fn suffix(path: &Path) -> Option<Vec<&str>> {
    if let Some(parts) = asset_path::suffix_parts(path) {
        return Some(parts);
    }
    let raw = path.to_str()?;
    if raw.len() > 4096 || raw.starts_with('/') {
        return None;
    }
    let raw = raw.strip_prefix('\\').unwrap_or(raw);
    let parts: Vec<_> = raw.split(['/', '\\']).filter(|s| *s != ".").collect();
    if parts.is_empty()
        || parts.len() > 64
        || parts.iter().any(|s| {
            s.is_empty()
                || s.ends_with([' ', '.'])
                || s.contains([':', '*', '?', '"', '<', '>', '|'])
                || s.chars().any(char::is_control)
        })
    {
        return None;
    }
    Some(parts)
}

pub(crate) fn label(path: &Path) -> Option<&str> {
    suffix(path)?.last().copied()
}

fn candidate(root: &Path, source: &Path, folder: bool) -> Option<PathBuf> {
    let parts = suffix(source)?;
    // Preserve as much of the original layout as possible. A selected
    // folder can be the new volume, its asset directory or a single model.
    for i in 0..parts.len() {
        let path = root.join(parts[i..].iter().collect::<PathBuf>());
        if let Some(found) = valid(&path, folder) {
            return Some(found);
        }
    }
    if folder { valid(root, true) } else { None }
}

impl Inventory {
    pub(crate) fn read(path: &Path) -> Result<Self> {
        let source = local(path, false)?;
        if super::extension(&source) == "pmm" {
            let source = source.canonicalize()?;
            let missing = crate::motion::missing_pmm_assets(&source)?
                .into_iter()
                .filter(|p| suffix(p).is_some())
                .map(|p| (p, false))
                .collect();
            return Ok(Self {
                source,
                missing,
                ..Default::default()
            });
        }
        let mut doc = read_document(&source)?;
        let mut list = Self {
            source,
            ..Default::default()
        };
        list.scene(&mut doc)?;
        if let Some(book) = &mut doc.assembly {
            for d in book.scenes.values_mut() {
                list.scene(d)?;
            }
        }
        Ok(list)
    }

    fn scene(&mut self, doc: &mut Document) -> Result<()> {
        if let (Some(old), Some(now)) = (doc.settings.source_folder.take(), self.source.parent())
            && old != now
        {
            relocate_sources(doc, &old, now)?;
        }
        visit(doc, |path, folder| {
            if self.missing.len() < MAX_PATHS
                && asset_path::suffix_parts(path).is_some()
                && valid(path, folder).is_none()
            {
                self.missing.insert(path.clone(), folder);
            }
        });
        Ok(())
    }
    pub(crate) fn images(source: &Path, doc: &crate::edit::Document) -> Self {
        let mut list = Self {
            source: source.to_owned(),
            ..Default::default()
        };
        list.add_images(doc);
        list
    }

    // Missing relative maps become known only after the model has loaded.
    // Include the model directory in the key to distinguish two skin.png files.
    fn add_images(&mut self, doc: &crate::edit::Document) {
        for actor in &doc.scene.actors {
            let Some(dir) = actor.model.path.parent() else {
                continue;
            };
            for name in actor.model.missing_images() {
                if self.missing.len() >= MAX_PATHS {
                    return;
                }
                let old = dir.join(&name);
                if asset_path::suffix_parts(&old).is_some() {
                    self.image_names.insert(old.clone(), name.into());
                    self.missing.insert(old, false);
                }
            }
        }
        if let Some(book) = &doc.book {
            for scene in book.parked.values() {
                self.add_images(scene);
            }
        }
    }

    pub(crate) fn count(&self) -> usize {
        self.missing.len()
    }
    pub(crate) fn names(&self) -> String {
        self.missing
            .keys()
            .take(4)
            .filter_map(|p| label(p))
            .collect::<Vec<_>>()
            .join("、")
    }

    pub(crate) fn plan(&self, root: &Path) -> Result<Replacements> {
        ensure!(
            root.is_absolute(),
            "素材を移動したフォルダーを選んでください"
        );
        let root = checked_root(root)?;
        let mut found = Replacements {
            source: self.source.clone(),
            ..Default::default()
        };
        let mut count = HashMap::new();
        for (old, &folder) in &self.missing {
            if let Some(new) = candidate(&root, old, folder)
                && self
                    .image_names
                    .get(old)
                    .is_none_or(|name| new.ends_with(name))
            {
                *count.entry(target_key(&new)).or_insert(0usize) += 1;
                found.links.insert(old.clone(), new);
            }
        }
        // Distinct originals with the same filename cannot be merged safely.
        found.links.retain(|_, new| count[&target_key(new)] == 1);
        Ok(found)
    }

    pub(crate) fn accept(&mut self, plan: Replacements, into: &mut Replacements) {
        if self.source != plan.source {
            return;
        }
        if into.source != plan.source {
            *into = Replacements {
                source: plan.source,
                ..Default::default()
            }
        }
        for (from, to) in plan.links {
            if self.missing.remove(&from).is_some() {
                into.links.insert(from, to);
            }
        }
    }
}

fn target_key(path: &Path) -> String {
    // Err on the side of asking on case-insensitive disks.
    path.to_string_lossy().to_lowercase()
}

fn checked_root(root: &Path) -> Result<PathBuf> {
    super::local_path(root, false, true)
}

impl Replacements {
    pub(crate) fn pmm(&self, source: &Path, raw: &str) -> Result<Option<PathBuf>> {
        if self.source != source {
            return Ok(None);
        }
        self.links
            .get(Path::new(raw))
            .map(|path| local(path, false))
            .transpose()
    }

    pub(crate) fn apply_images(
        &self,
        source: &Path,
        doc: &mut crate::edit::Document,
    ) -> Result<()> {
        if self.source != source || self.links.is_empty() {
            return Ok(());
        }
        let mut changed = false;
        for actor in &mut doc.scene.actors {
            let model = &mut actor.model;
            let Some(dir) = model.path.parent() else {
                continue;
            };
            let mut links = crate::model::images::Links::new();
            for name in model.missing_images() {
                if let Some(path) = self.links.get(&dir.join(&name)) {
                    links.insert(name, local(path, false)?);
                }
            }
            if !links.is_empty() {
                model.link_images(&links);
                ensure!(
                    links
                        .iter()
                        .all(|(n, p)| model.texture_links.get(n) == Some(p)),
                    "画像を再接続できません。画像名とフォルダーを確認してください"
                );
                changed = true;
            }
        }
        if let Some(book) = &mut doc.book {
            for scene in book.parked.values_mut() {
                self.apply_images(source, scene)?;
                changed |= scene.dirty();
            }
        }
        if changed {
            doc.mark();
        }
        Ok(())
    }

    pub(super) fn apply(&self, source: &Path, doc: &mut Document) -> Result<()> {
        if source != self.source || self.links.is_empty() {
            return Ok(());
        }
        let mut failed = false;
        visit(doc, |p, folder| {
            if let Some(candidate) = self.links.get(p)
                && valid(p, folder).is_none()
            {
                if let Some(checked) = valid(candidate, folder) {
                    *p = checked;
                } else {
                    failed = true;
                }
            }
        });
        ensure!(
            !failed,
            "確認後に移動先の素材が変更されました。もう一度選んでください"
        );
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        project,
        relink::{Choices, reopen},
    };
    use std::fs;

    struct Work(PathBuf);
    impl Work {
        fn new() -> Result<Self> {
            let path = std::env::temp_dir().join(format!("M3WE-repair-{}", project::guid()?));
            fs::create_dir(&path)?;
            Ok(Self(checked_root(&path)?))
        }
    }
    impl Drop for Work {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn moved_assets_reconnect_after_review_without_rewriting_source() -> Result<()> {
        let tmp = Work::new()?;
        let folder = tmp.0.join("外付け 新しい場所");
        fs::create_dir_all(folder.join("アクセサリ"))?;
        fs::create_dir_all(folder.join("音声"))?;
        fs::create_dir_all(folder.join("明暗"))?;
        let model = folder.join("アクセサリ/三角.x");
        let wave = folder.join("音声/無音.wav");
        let still = tmp.0.join("残す.png");
        fs::write(
            &model,
            b"xof 0303txt 0032\nMesh {3;0;0;0;,1;0;0;,0;1;0;;1;3;0,1,2;;}",
        )?;
        fs::write(&wave, b"")?;
        fs::write(&still, b"")?;
        fs::write(folder.join("明暗/toon01.bmp"), b"")?;
        let mut scene = crate::scene::blank();
        scene.actors.push(project::open_model(&model)?);
        let mut doc = project::snapshot(&scene, project::Settings::default())?.0;
        doc.actors[0].path = r"Z:\前\アクセサリ\三角.x".into();
        doc.settings.job.audio = Some("/Volumes/old/音声/無音.wav".into());
        doc.settings.job.shared_toon = Some(r"Z:\前\明暗".into());
        doc.settings.job.plate = Some(still.clone());
        let file = tmp.0.join("テスト.m3we");
        let bytes = project::encode_document(&doc)?;
        fs::write(&file, &bytes)?;
        let mut list = Inventory::read(&file)?;
        assert_eq!(list.count(), 3);
        let pending = list.plan(&folder)?;
        assert_eq!(pending.links.len(), 3);
        let mut choices = Choices::default();
        assert!(reopen(&file, &choices).is_err());
        choices.accept_folder(&mut list, pending);
        assert_eq!(list.count(), 0);
        let opened = reopen(&file, &choices)?;
        assert!(opened.dirty());
        assert_eq!(opened.scene.actors[0].model.path, model);
        assert_eq!(opened.output.audio, Some(wave));
        assert_eq!(opened.output.plate, Some(still));
        assert_eq!(opened.output.shared_toon, Some(folder.join("明暗")));
        assert_eq!(fs::read(&file)?, bytes);
        let second = tmp.0.join("copy.m3we");
        fs::write(&second, &bytes)?;
        assert!(reopen(&second, &choices).is_err());
        opened.save_snapshot()?.write(&file, true)?;
        assert_eq!(project::open(&file)?.0.actors[0].model.path, model);
        Ok(())
    }

    #[test]
    fn pmm_folder_is_explicit_scoped_and_preserves_media_settings() -> Result<()> {
        let tmp = Work::new()?;
        let old = tmp.0.join("素材");
        let new = tmp.0.join("SSD 2");
        fs::create_dir_all(old.join("物"))?;
        let mesh = old.join("物/三角.x");
        fs::write(
            &mesh,
            b"xof 0303txt 0032\nMesh {3;0;0;0;,1;0;0;,0;1;0;;1;3;0,1,2;;}",
        )?;
        for name in ["音声.wav", "動画.avi", "背景.png"] {
            fs::write(old.join(name), b"media reference")?;
        }
        let mut scene = crate::scene::blank();
        scene.actors.push(project::open_model(&mesh)?);
        let mut doc = crate::edit::Document::new(scene, None);
        doc.output.audio = Some(old.join("音声.wav"));
        doc.output.plate = Some(old.join("動画.avi"));
        doc.output.use_plate = true;
        doc.output.plate_visible = true;
        doc.output.plate_x = -25;
        doc.output.still_plate = Some(crate::export::PlateLayer {
            path: old.join("背景.png"),
            visible: false,
            x: 10,
            y: 20,
            scale: 0.5,
            opacity: 1.,
            ..Default::default()
        });
        let file = tmp.0.join("テスト.pmm");
        crate::pmm_out::write(&doc, &file)?;
        let original = fs::read(&file)?;
        assert!(Inventory::read(&file)?.missing.is_empty());
        fs::rename(&old, &new)?;
        let mut list = Inventory::read(&file)?;
        assert_eq!(list.count(), 4, "{:?}", list.missing);
        let pending = list.plan(&new)?;
        assert_eq!(pending.links.len(), 4, "{:?}", pending.links);
        let mut choices = Choices::default();
        assert!(reopen(&file, &choices).is_err());
        choices.accept_folder(&mut list, pending);
        let opened = reopen(&file, &choices)?;
        assert!(opened.dirty());
        assert!(opened.path.is_none());
        assert_eq!(
            opened.scene.actors[0].model.path.canonicalize()?,
            new.join("物/三角.x").canonicalize()?
        );
        assert_eq!(
            opened.output.audio.as_ref().unwrap().canonicalize()?,
            new.join("音声.wav").canonicalize()?
        );
        assert_eq!(
            opened.output.plate.as_ref().unwrap().canonicalize()?,
            new.join("動画.avi").canonicalize()?
        );
        assert_eq!(opened.output.plate_x, -25);
        let still = opened.output.still_plate.as_ref().unwrap();
        assert_eq!(
            still.path.canonicalize()?,
            new.join("背景.png").canonicalize()?
        );
        assert_eq!(
            (still.x, still.y, still.scale, still.visible),
            (10, 20, 0.5, false)
        );
        let other = tmp.0.join("別の作品.pmm");
        fs::write(&other, &original)?;
        assert!(reopen(&other, &choices).is_err());
        assert_eq!(fs::read(&file)?, original);
        let saved = tmp.0.join("修復済み.m3we");
        opened.save_snapshot()?.write(&saved, false)?;
        assert!(project::open(&saved).is_ok());
        fs::rename(&new, tmp.0.join("removed"))?;
        assert!(reopen(&file, &choices).is_err());
        Ok(())
    }

    #[test]
    #[ignore = "requires a local PMD or PMX in M3WE_TEST_MODEL"]
    fn pmm_model_recovery_checks_the_original_channel_layout() -> Result<()> {
        let tmp = Work::new()?;
        let input = PathBuf::from(std::env::var_os("M3WE_TEST_MODEL").expect("M3WE_TEST_MODEL"));
        let original = tmp.0.join("models");
        let moved = tmp.0.join("SSD");
        fs::create_dir(&original)?;
        let name = format!("model.{}", project::extension(&input));
        fs::copy(&input, original.join(&name))?;
        let mut scene = crate::scene::blank();
        scene
            .actors
            .push(project::open_model(&original.join(&name))?);
        let doc = crate::edit::Document::new(scene, None);
        let file = tmp.0.join("moved.pmm");
        crate::pmm_out::write(&doc, &file)?;
        fs::rename(&original, &moved)?;
        let mut list = Inventory::read(&file)?;
        let mut choices = Choices::default();
        assert_eq!(list.count(), 1);
        let pending = list.plan(&moved)?;
        choices.accept_folder(&mut list, pending);
        let opened = reopen(&file, &choices)?;
        let model = &opened.scene.actors[0].model;
        assert_eq!(model.path.canonicalize()?, moved.join(name).canonicalize()?);
        assert_eq!(model.bones.len(), doc.scene.actors[0].model.bones.len());
        assert_eq!(model.morphs.len(), doc.scene.actors[0].model.morphs.len());
        Ok(())
    }

    #[test]
    fn pmm_suffixes_stay_below_the_selected_root() {
        assert_eq!(
            suffix(Path::new(r".\UserFile\model\名前.pmx")).unwrap(),
            vec!["UserFile", "model", "名前.pmx"]
        );
        for name in [
            r"\\server\share\mesh.x",
            r"folder\..\lost.pmx",
            r"/tmp/../model.pmd",
            "D:relative.pmx",
            "http://example.invalid/asset.pmx",
            "a\0b.x",
            "./",
            "a//b.x",
        ] {
            assert_eq!(suffix(Path::new(name)), None, "{name}");
        }
    }

    #[test]
    fn loose_maps_are_scoped_by_model_and_survive_another_save() -> Result<()> {
        let tmp = Work::new()?;
        let src = tmp.0.join("a.x");
        fs::write(
            &src,
            br#"xof 0303txt 0032
            Mesh {3;0;0;0;,1;0;0;,0;1;0;;1;3;0,1,2;;
              MeshMaterialList {1;1;0;;
                Material test {1;1;1;1;;0;0;0;0;;0;0;0;;TextureFilename {"tex/color.png";}}
              }
            }"#,
        )?;
        let mut scene = crate::scene::blank();
        scene.actors.push(project::open_model(&src)?);
        let mut doc = crate::edit::Document::new(scene, None);
        assert_eq!(doc.scene.actors[0].model.missing_images().len(), 1);
        let assets = tmp.0.join("移動先");
        fs::create_dir_all(assets.join("tex"))?;
        let map = assets.join("tex/color.png");
        fs::write(&map, b"texture reference")?;
        let file = tmp.0.join("画像.m3we");
        let mut list = Inventory::images(&file, &doc);
        assert_eq!(list.count(), 1);
        let plan = list.plan(&assets)?;
        assert_eq!(plan.links.len(), 1);
        let mut links = Replacements::default();
        list.accept(plan, &mut links);
        links.apply_images(&tmp.0.join("other.m3we"), &mut doc)?;
        assert_eq!(doc.scene.actors[0].model.missing_images().len(), 1);
        links.apply_images(&file, &mut doc)?;
        assert!(doc.scene.actors[0].model.missing_images().is_empty());
        assert_eq!(
            doc.scene.actors[0].model.materials[0].texture.as_deref(),
            Some(map.as_path())
        );
        doc.save_snapshot()?.write(&file, false)?;
        let saved = project::open(&file)?.0;
        assert_eq!(
            saved.actors[0].model.materials[0].texture.as_deref(),
            Some(map.as_path())
        );
        Ok(())
    }

    #[test]
    fn ambiguous_or_unsafe_references_do_not_get_assigned() -> Result<()> {
        let tmp = Work::new()?;
        let root = tmp.0.join("moved");
        fs::create_dir(&root)?;
        fs::write(root.join("same.x"), b"")?;
        let mut list = Inventory::default();
        for value in [
            r"D:\left\same.x",
            "/Volumes/right/same.x",
            r"\\server\share\same.x",
            r"E:\..\same.x",
            "/net/../same.x",
            "/Volumes/old/file.x:track",
        ] {
            list.missing.insert(value.into(), false);
        }
        assert!(list.plan(&root)?.links.is_empty());
        fs::create_dir(root.join("left"))?;
        fs::write(root.join("left/same.x"), b"")?;
        assert_eq!(list.plan(&root)?.links.len(), 2);
        assert!(list.plan(Path::new("relative")).is_err());
        #[cfg(target_os = "macos")]
        {
            let link = tmp.0.join("alias");
            std::os::unix::fs::symlink(&root, &link)?;
            assert!(list.plan(&link).is_err());
        }
        Ok(())
    }
}
