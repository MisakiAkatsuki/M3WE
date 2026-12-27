//! Collect one snapshot. Never walk a source folder or write to an input file.
use super::*;
use crate::edit::Document as EditorDoc;
use std::collections::{BTreeMap, BTreeSet};

type ModelKey = (PathBuf, model::images::Links);
type Pictures = BTreeMap<ModelKey, BTreeSet<PathBuf>>;

pub(crate) struct Collection {
    snapshot: SaveSnapshot,
    pictures: Pictures,
}

fn scenes(doc: &EditorDoc) -> impl Iterator<Item=&EditorDoc> {
    std::iter::once(doc).chain(doc.book.iter().flat_map(|b| b.parked.values().map(Box::as_ref)))
}

pub(crate) fn summary(doc: &EditorDoc) -> serde_json::Value {
    let mut models = BTreeSet::new();
    let mut images = BTreeSet::new();
    let mut media = BTreeSet::new();
    let mut missing = 0;
    for scene in scenes(doc) {
        for actor in &scene.scene.actors {
            let m = &actor.model;
            if models.insert((&m.path, &m.texture_links)) {
                images.extend(pictures(m));
                missing += m.missing_images().len();
            }
        }
        let job = scene.committed_output();
        for path in [&job.audio, &job.plate].into_iter().flatten() {
            media.insert(path.clone());
        }
        if let Some(p) = &job.still_plate { media.insert(p.path.clone()); }
        if let Some(p) = scene.editor_view().background.layer { media.insert(p.path); }
    }
    serde_json::json!({
        "scenes":doc.book.as_ref().map_or(1, |b| b.meta.names.len()),
        "models":models.len(), "images":images.len(), "media":media.len(), "missing":missing,
    })
}

fn pictures(m: &model::Model) -> impl Iterator<Item=&PathBuf> {
    m.materials.iter().flat_map(|m| [&m.texture, &m.sphere, &m.toon].into_iter().flatten())
}

impl Collection {
    pub(crate) fn capture(doc: &EditorDoc, include_pending: bool) -> Result<Self> {
        // Either choice works on a private copy. In particular, a transfer
        // never marks the original as saved or changes the undo history.
        let snapshot = if include_pending { doc.recovery_snapshot()? } else { doc.save_snapshot()? };
        let mut paths = Pictures::new();
        for d in scenes(doc) {
            for a in &d.scene.actors {
                let m = &a.model;
                paths.entry((m.path.clone(), m.texture_links.clone()))
                    .or_insert_with(|| pictures(m).cloned().collect());
            }
        }
        Ok(Self { snapshot, pictures: paths })
    }

    // Build exactly the same list for the estimate and the copy. Two models
    // may each require their own copy of a shared image at a different path.
    fn plan(&mut self, root: &Path, en: bool) -> Result<Files> {
        let mut files = Files::default();
        let mut plan = |doc: &mut Document| {
            files.scene(doc, &self.pictures, root, en)
        };
        plan(&mut self.snapshot.0)?;
        if let Some(archive) = &mut self.snapshot.0.assembly {
            for scene in archive.scenes.values_mut() { plan(scene)?; }
        }
        Ok(files)
    }

    pub(crate) fn estimate(mut self, parent: Option<&Path>, stem: &str, en: bool)
        -> Result<crate::export::space::Space>
    {
        let root = parent.unwrap_or(Path::new("")).join(stem);
        let assets = self.plan(&root,en)?.size()?;
        let project = encode_document(&self.snapshot.0)?.len() as u64;
        Ok(crate::export::space::Space::new(parent, assets.saturating_add(project), assets, true))
    }

    pub(crate) fn write(mut self, parent: &Path, stem: &str, en: bool,
        progress: impl Fn(usize, usize) -> bool,
    ) -> Result<(PathBuf, usize)> {
        let mut output = Output::reserve(parent, stem)?;
        let files = self.plan(&output.root,en)?;
        let size = files.size()?;
        crate::export::space::Space::new(Some(parent), size, size, false).check(en)?;
        let total = files.sources.len();
        let mut buffer = vec![0; 1024 * 1024];
        for (i, (relative, source)) in files.sources.into_iter().enumerate() {
            let mut src = File::open(&source).with_context(|| source.display().to_string())?;
            let stamp = src.metadata()?;
            let mut dst = output.create(&relative)?;
            let mut size = 0;
            loop {
                if !progress(i, total) { bail!(if en { "Copy cancelled." } else { "複製を中止しました。" }); }
                let n = src.read(&mut buffer)?;
                if n == 0 { break; }
                dst.write_all(&buffer[..n])?;
                size += n as u64;
            }
            dst.flush()?;
            let after = src.metadata()?;
            ensure!(size == stamp.len() && size == after.len() && stamp.modified().ok() == after.modified().ok(),
                "{} {}", if en { "File changed during copy:" } else { "複製中に素材が変更されました。" }, source.display());
        }
        if !progress(total, total) { bail!(if en { "Copy cancelled." } else { "複製を中止しました。" }); }
        let target = output.root.join(format!("{stem}.m3we"));
        self.snapshot.write(&target, false)?;
        output.complete = true;
        Ok((target, total))
    }
}

#[derive(Default)]
struct Files {
    sources: BTreeMap<PathBuf, PathBuf>,
    models: BTreeMap<ModelKey, PathBuf>,
    media: BTreeMap<PathBuf, PathBuf>,
    toons: BTreeMap<PathBuf, PathBuf>,
}

fn image(path: &Path) -> bool {
    matches!(extension(path).as_str(), "png"|"jpg"|"jpeg"|"bmp"|"gif"|"tga"|"tif"|"tiff"|"dds"|"webp"|"exr"|"sph"|"spa")
}

impl Files {
    fn size(&self) -> Result<u64> {
        self.sources.values().try_fold(0u64, |n, p| {
            let bytes = p.metadata().with_context(||p.display().to_string())?.len();
            Ok(n.saturating_add(bytes))
        })
    }

    fn add(&mut self, path: &Path, relative: PathBuf, en: bool) -> Result<()> {
        ensure!(!relative.as_os_str().is_empty() && relative.components().all(|p| matches!(p, std::path::Component::Normal(_))),
            "Invalid asset name");
        let source = local(path, false).with_context(|| format!("{} {}", if en {
            "Cannot copy this asset. Check its location and try again."
        } else { "素材の保存場所を確認してから、もう一度複製してください。" }, path.display()))?;
        if let Some(prev) = self.sources.get(&relative) {
            ensure!(prev == &source, "{} {}", if en { "Conflicting texture names:" } else { "同じ名前の画像が重複しています。" }, relative.display());
        } else {
            self.sources.insert(relative, source);
        }
        Ok(())
    }

    fn model(&mut self, key: ModelKey, pictures: &Pictures, en: bool) -> Result<PathBuf> {
        if let Some(dest) = self.models.get(&key) { return Ok(dest.clone()); }
        let (path, links) = &key;
        let source = mesh(path)?;
        let dir = source.canonicalize()?.parent().context("Model directory")?.to_owned();
        let folder = Path::new("Models").join(format!("{:03}", self.models.len()+1));
        let dest = folder.join(source.file_name().context("Model name")?);
        self.add(&source, dest.clone(), en)?;
        // Relinked textures may live on another disk. Restore each one at
        // the original relative name so PMD/PMX/X files stay byte-identical.
        for (name, actual) in links {
            let relative = model::images::relative(name).context("Invalid texture name")?;
            ensure!(image(actual), "Invalid texture type");
            self.add(actual, folder.join(relative), en)?;
        }
        let linked = links.values().collect::<BTreeSet<_>>();
        for actual in pictures.get(&key).context("Missing model slot")? {
            if linked.contains(actual) { continue; }
            if actual.file_name().is_some_and(|f| f.eq_ignore_ascii_case("screen.bmp"))
                && !local(actual, true)?.exists() { continue; }
            ensure!(image(actual), "{} {}", if en { "Unsupported texture:" } else { "対応していないテクスチャです。" }, actual.display());
            let relative = actual.strip_prefix(&dir).context("Texture outside the model directory")?;
            self.add(actual, folder.join(relative), en)?;
        }
        self.models.insert(key, dest.clone());
        Ok(dest)
    }

    fn scene(&mut self, doc: &mut Document, pictures: &Pictures, root: &Path, en: bool) -> Result<()> {
        for actor in &mut doc.actors {
            let key = (actor.path.clone(), std::mem::take(&mut actor.texture_links));
            actor.path = root.join(self.model(key, pictures, en)?);
        }
        let settings = &mut doc.settings;
        let job = &mut settings.job;
        let work = settings.editor_view.as_mut().and_then(|v| v.background.layer.as_mut());
        for (path, audio) in [
            (job.audio.as_mut(), true), (job.plate.as_mut(), false),
            (job.still_plate.as_mut().map(|p| &mut p.path), false),
            (work.map(|p| &mut p.path), false),
        ] {
            let Some(path) = path else { continue; };
            let kind = if audio && crate::export::audio_extension(&extension(path)) { "Audio" }
                else if !audio && crate::export::Plate::is_movie(path) { "Videos" }
                else if !audio && image(path) { "Backgrounds" }
                else { bail!("{} {}", if en { "Unsupported media:" } else { "対応していない素材です。" }, path.display()); };
            if let Some(dest) = self.media.get(path) { *path = root.join(dest); continue; }
            let dest = Path::new(kind).join(format!("{:03}", self.media.len()+1)).join(path.file_name().context("Media name")?);
            self.add(path, dest.clone(), en)?;
            self.media.insert(path.clone(), dest.clone());
            *path = root.join(dest);
        }
        // A portable copy must bring the resolved textures along even when
        // the source only relied on the adjacent MMD installation.
        job.shared_toon = job.toon_folder().clone();
        if let Some(dir) = &mut job.shared_toon {
            if !self.toons.contains_key(dir) {
                let dest = Path::new("Textures").join(format!("Toon{:03}", self.toons.len()+1));
                toon_dir(dir)?;
                for n in 1..=10 {
                    let file = format!("toon{n:02}.bmp");
                    let source = dir.join(&file);
                    if source.is_file() { self.add(&source, dest.join(&file), en)?; }
                }
                self.toons.insert(dir.clone(), dest);
            }
            *dir = root.join(&self.toons[dir]);
        }
        // A PMM import carries provenance for an explicit later re-export.
        // It is not an asset, and must never be probed to gather this copy.
        Ok(())
    }
}

// Never merge with an existing directory. On failure remove only entries
// opened with create_new by this run, leaving any other files untouched.
struct Output {
    root: PathBuf,
    files: Vec<PathBuf>,
    dirs: Vec<PathBuf>,
    complete: bool,
}

impl Output {
    fn reserve(parent: &Path, stem: &str) -> Result<Self> {
        ensure!(!stem.trim().is_empty() && Path::new(stem).file_name() == Some(stem.as_ref())
            && !stem.contains(['/', '\\', ':']), "Invalid project name");
        let parent = local_path(parent, false, true)?;
        for i in 1..=9999 {
            let root = parent.join(if i == 1 { stem.to_owned() } else { format!("{stem} ({i})") });
            match fs::create_dir(&root) {
                Ok(()) => return Ok(Self { root: root.clone(), dirs: vec![root], files: vec![], complete: false }),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e.into()),
            }
        }
        bail!("Choose another destination")
    }
    fn create(&mut self, relative: &Path) -> Result<File> {
        let mut dir = self.root.clone();
        for part in relative.parent().context("No parent")?.components() {
            dir.push(part);
            match fs::create_dir(&dir) {
                Ok(()) => self.dirs.push(dir.clone()),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    local_path(&dir, false, true)?;
                }
                Err(e) => return Err(e.into()),
            }
        }
        let dest = local(&self.root.join(relative), true)?;
        let file = File::create_new(&dest).with_context(|| dest.display().to_string())?;
        self.files.push(dest);
        Ok(file)
    }
}
impl Drop for Output {
    fn drop(&mut self) {
        if self.complete { return; }
        for file in &self.files {
            if local(file, false).is_ok() { let _ = fs::remove_file(file); }
        }
        for dir in self.dirs.iter().rev() {
            if local_path(dir, false, true).is_ok() { let _ = fs::remove_dir(dir); }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Temp(PathBuf);
    impl Temp {
        fn create() -> Result<Self> {
            let p = std::env::temp_dir().join(format!("M3WE-collect-{}", guid()?));
            fs::create_dir(&p)?;
            Ok(Self(p.canonicalize()?))
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
    }

    fn example(dir: &Path, relink: bool, mark: u8) -> Result<EditorDoc> {
        let root = if relink {dir.join("other")} else {dir.to_owned()};
        fs::create_dir_all(root.join("tex"))?;
        let file = dir.join("同名.x");
        fs::write(&file, br#"xof 0303txt 0032
            Mesh {3;0;0;0;,1;0;0;,0;1;0;;1;3;0,1,2;;
              MeshMaterialList {1;1;0;;
                Material test {1;1;1;1;;0;0;0;0;;0;0;0;;TextureFilename {"tex/color.png";}}
              }
            }"#)?;
        let image = root.join("tex/color.png");
        fs::write(&image,[mark])?;
        let mut actor = open_model(&file)?;
        if relink {
            let name = actor.model.missing_images().remove(0);
            actor.model.link_images(&BTreeMap::from([(name,image)]));
        }
        let mut scene = crate::scene::blank();
        scene.actors.push(actor);
        let mut d = EditorDoc::new(scene,None);
        for name in ["sound.wav","back.png","clip.mp4","trace.mov","toon01.bmp","unused.png"] {
            fs::write(dir.join(name),[mark])?;
        }
        d.output.audio=Some(dir.join("sound.wav"));
        d.output.plate=Some(dir.join("clip.mp4"));
        d.output.still_plate=Some(crate::export::PlateLayer{path:dir.join("back.png"),..Default::default()});
        d.output.shared_toon=Some(dir.to_owned());
        d.output_state.work_background.layer=Some(crate::export::PlateLayer{path:dir.join("trace.mov"),..Default::default()});
        Ok(d)
    }

    #[test]
    fn shared_toon_discovery_respects_model_slots_and_explicit_choices() -> Result<()> {
        let root = Temp::create()?;
        let mut d = example(&root.0.join("UserFile/Model/Character"), false, 1)?;
        d.output.shared_toon = None;
        let data = root.0.join("Data");
        fs::create_dir(&data)?;
        let ramp = image::RgbImage::new(2, 32);
        ramp.save(data.join("toon10.bmp"))?;
        fs::write(data.join("toon01.bmp"), b"invalid")?;
        for m in &mut d.scene.actors[0].model.materials { m.shared_toon = 0; }
        d.refresh_toon();
        assert!(d.output.toon_folder().is_none());
        ramp.save(data.join("toon01.bmp"))?;
        d.refresh_toon();
        assert_eq!(d.output.toon_folder().as_ref(), Some(&data));
        let stored: crate::export::Job = serde_json::from_value(serde_json::to_value(&d.output)?)?;
        assert!(stored.auto_toon() && stored.toon_folder().is_none());

        let local = root.0.join("Scene/Data");
        fs::create_dir_all(&local)?;
        ramp.save(local.join("toon01.bmp"))?;
        d.imported_project = Some(root.0.join("Scene/scene.pmm"));
        d.refresh_toon();
        assert_eq!(d.output.toon_folder().as_ref(), Some(&local));
        d.begin_settings();
        d.set_shared_toon(None, false);
        assert!(d.output.toon_folder().is_none());
        d.finish_settings(false);
        assert_eq!(d.output.toon_folder().as_ref(), Some(&local));
        d.set_shared_toon(Some(data.clone()), false);
        d.refresh_toon();
        assert_eq!(d.output.toon_folder().as_ref(), Some(&data));
        d.set_shared_toon(None, false);
        let mut off: crate::export::Job = serde_json::from_value(serde_json::to_value(&d.output)?)?;
        off.resolve_toon(None, &d.scene.actors);
        assert!(!off.auto_toon() && off.toon_folder().is_none());
        d.history(false);
        assert_eq!(d.output.toon_folder().as_ref(), Some(&data));
        d.history(false);
        assert!(d.output.auto_toon());
        assert_eq!(d.output.toon_folder().as_ref(), Some(&local));
        Ok(())
    }

    #[test]
    fn collected_auto_toon_is_portable_without_pinning_the_source() -> Result<()> {
        let tmp = Temp::create()?;
        let mut d = example(&tmp.0.join("MMD/UserFile/Model"), false, 5)?;
        d.output.shared_toon = None;
        d.scene.actors[0].model.materials[0].shared_toon = 1;
        let data = tmp.0.join("MMD/Data");
        fs::create_dir(&data)?;
        image::RgbImage::new(2, 32).save(data.join("toon02.bmp"))?;
        let original = fs::read(data.join("toon02.bmp"))?;
        d.refresh_toon();
        let (file, _) = Collection::capture(&d, false)?.write(&tmp.0, "Copy", false, |_,_|true)?;
        fs::rename(tmp.0.join("MMD"), tmp.0.join("Removed"))?;
        let (_, settings) = open(&file)?;
        let copied = settings.job.shared_toon.unwrap();
        assert!(copied.starts_with(file.parent().unwrap()));
        assert_eq!(fs::read(copied.join("toon02.bmp"))?, original);
        assert!(d.output.auto_toon() && d.output.shared_toon.is_none());
        Ok(())
    }

    #[test]
    fn collect_moves_scenes_and_relinked_textures_without_overwriting() -> Result<()> {
        let tmp=Temp::create()?;
        let root=&tmp.0;
        let mut d=example(&root.join("A"),false,1)?;
        let other=example(&root.join("B"),true,2)?;
        d.ensure_book();
        let book=d.book.as_mut().unwrap();
        book.meta.names.insert(2,"Second".to_owned());
        book.parked.insert(2,Box::new(other));
        d.switch_slot(0)?;
        fs::create_dir(root.join("作品"))?;
        fs::write(root.join("作品/残す.png"),b"untouched")?;
        let (file,count)=Collection::capture(&d,false)?.write(root,"作品",false,|_,_|true)?;
        assert_eq!(count,14);
        assert_eq!(fs::read(root.join("作品/残す.png"))?,b"untouched");
        assert_eq!(file.parent(),Some(root.join("作品 (2)").as_path()));
        let moved=root.join("移動先");
        fs::rename(file.parent().unwrap(),&moved)?;
        let (_,settings)=open(&moved.join("作品.m3we"))?;
        let book=settings.book.unwrap();
        assert_eq!(book.parked.len(),2);
        for (id,scene,settings) in book.parked {
            let model=&scene.actors[0].model;
            let texture=model.materials.iter().find_map(|m|m.texture.as_ref()).unwrap();
            assert!(model.path.starts_with(&moved));
            assert_eq!(fs::read(texture)?,[id as u8]);
            let j=settings.job;
            for p in [j.audio.unwrap(),j.plate.unwrap(),j.still_plate.unwrap().path,
                j.shared_toon.unwrap().join("toon01.bmp"),
                settings.editor_view.unwrap().background.layer.unwrap().path] {
                assert!(p.starts_with(&moved),"{}",p.display());
                assert_eq!(fs::read(p)?,[id as u8]);
            }
        }
        assert_eq!(d.scene_slot(1).unwrap().scene.actors[0].model.path,root.join("A/同名.x"));
        Ok(())
    }

    #[test]
    fn collect_cancellation_and_missing_source_do_not_publish_a_partial_copy() -> Result<()> {
        let tmp=Temp::create()?;
        let root=&tmp.0;
        let d=example(&root.join("A"),false,8)?;
        assert!(Collection::capture(&d,false)?.write(root,"stop",true,|n,_|n==0).is_err());
        assert!(!root.join("stop").exists());
        let task=Collection::capture(&d,false)?;
        fs::remove_file(root.join("A/sound.wav"))?;
        assert!(task.write(root,"missing",false,|_,_|true).is_err());
        assert!(!root.join("missing").exists());
        assert_eq!(fs::read(root.join("A/tex/color.png"))?,[8]);
        Ok(())
    }
}
