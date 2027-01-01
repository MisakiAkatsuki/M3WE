//! Frame effects for full-resolution exports and linked AE projects.
//! Only the editor or an explicit CLI operation can grant permission. A
//! project's serialized settings, recovery data and export JSON cannot.
use super::*;
use crate::{
    export::{Job, SceneFx},
    motion::Scene,
    render::link::Image,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    io::{BufReader, Write},
    sync::Arc,
};

type Digest = [u8; 32];
fn digest(data: &[u8]) -> Result<Digest> {
    crate::model::pmd_digest(data).context("Unable to identify FX source")
}
fn key(path: &Path) -> Result<String> {
    let bytes = digest(path.as_os_str().as_encoded_bytes())?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}
#[derive(Default, Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Manifest(BTreeMap<String, Digest>);

impl Manifest {
    pub(super) fn include(&mut self, other: &Self) -> Result<()> {
        for (path, sha) in &other.0 {
            ensure!(
                self.0
                    .insert(path.clone(), *sha)
                    .is_none_or(|old| old == *sha),
                "準備中に FX の内容が変わりました / Effect changed while preparing the stack"
            );
        }
        Ok(())
    }

    // Check the very bytes sent to the compiler, including expanded includes.
    // A child material or an include cannot acquire trust from its parent.
    pub(super) fn record(
        &mut self,
        path: &Path,
        bytes: &[u8],
        prior: Option<&Manifest>,
    ) -> Result<()> {
        let name = key(path)?;
        let sha = digest(bytes)?;
        let expected = prior.map(|p| p.0.get(&name));
        ensure!(
            expected.is_none_or(|v| v == Some(&sha)) && self.0.get(&name).is_none_or(|v| *v == sha),
            "FX または参照ファイルが変更されました。内容を確認してシーンに再適用してください。 / Review and reapply the changed FX or dependency."
        );
        self.0.insert(name, sha);
        Ok(())
    }
}

#[derive(Debug, Default, Clone)]
pub(crate) enum Access {
    #[default]
    Off,
    // Only set in response to the command-line switch, never by JSON.
    Explicit,
    Approved(Arc<Manifest>),
}

#[derive(Serialize, Deserialize)]
struct Entry {
    settings: Digest,
    files: Arc<Manifest>,
}
type Entries = BTreeMap<u32, Entry>;

// A grant belongs to one local account, one canonical project path, one
// scene and one set of controls. Sharing the project does not share access.
fn receipt(project: &Path) -> Result<PathBuf> {
    let p = local(project)?;
    ensure!(
        crate::project::extension(&p) == "m3we" && p.is_file(),
        "先に作品を保存してください / Save the project first."
    );
    Ok(crate::locations::profile()?
        .join("linked-fx")
        .join(format!("{}.json", key(&p)?)))
}
fn records(file: &Path) -> Result<Entries> {
    match fs::File::open(file) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Entries::new()),
        f => {
            let f = f?;
            Ok(serde_json::from_reader(BufReader::new(f))?)
        }
    }
}
pub(crate) fn link(
    project: &Path,
    id: u32,
    enable: Option<(&SceneFx, Arc<Manifest>)>,
) -> Result<()> {
    let file = receipt(project)?;
    let mut entries = records(&file)?;
    if let Some((saved, files)) = enable {
        ensure!(!files.0.is_empty(), "Empty FX manifest");
        entries.insert(
            id,
            Entry {
                settings: digest(&serde_json::to_vec(saved)?)?,
                files,
            },
        );
    } else if entries.remove(&id).is_none() {
        return Ok(());
    }
    let folder = file.parent().context("FX permissions")?;
    fs::create_dir_all(folder)?;
    let mut temp = tempfile::NamedTempFile::new_in(folder)?;
    let bytes = serde_json::to_vec(&entries)?;
    temp.write_all(&bytes)?;
    temp.as_file().sync_all()?;
    temp.persist(file)?;
    Ok(())
}
pub(crate) fn stamp(project: &Path) -> Result<(std::time::SystemTime, u64)> {
    let p = receipt(project)?;
    match p.metadata() {
        Ok(meta) => Ok((meta.modified()?, meta.len())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok((std::time::UNIX_EPOCH, 0)),
        Err(e) => Err(e.into()),
    }
}
pub(crate) fn is_linked(project: &Path, id: u32, settings: &SceneFx) -> Result<bool> {
    let saved = records(&receipt(project)?)?;
    let sha = digest(&serde_json::to_vec(settings)?)?;
    Ok(saved.get(&id).is_some_and(|e| e.settings == sha))
}
pub(crate) fn restore(project: &Path, doc: &mut crate::edit::Document) -> Result<()> {
    let entries = records(&receipt(project)?)?;
    let apply = |d: &mut crate::edit::Document, id| -> Result<()> {
        if let (Some(fx), Some(allowed)) = (&d.output.scene_fx, entries.get(&id))
            && digest(&serde_json::to_vec(fx)?)? == allowed.settings
        {
            d.output.fx_access = Access::Approved(allowed.files.clone());
        }
        Ok(())
    };
    apply(doc, doc.book.as_ref().map_or(1, |b| b.meta.active))?;
    if let Some(book) = &mut doc.book {
        for (&id, d) in &mut book.parked {
            apply(d, id)?;
        }
    }
    Ok(())
}

impl crate::export::FxLayer {
    pub(crate) fn arguments(&self) -> Result<Vec<String>> {
        let mut args = vec![
            "--scale".into(),
            self.scale.to_string(),
            "--opacity".into(),
            self.opacity.to_string(),
        ];
        ensure!(
            Path::new(&self.file).is_absolute(),
            "FX の絶対パスを指定してください"
        );
        crate::project::local(Path::new(&self.file), false)?;
        if !self.root.is_empty() {
            let root = crate::project::local_directory(Path::new(&self.root))?;
            args.extend(["--root".into(), root.to_string_lossy().into_owned()]);
        }
        if !self.material.is_empty() {
            crate::project::local(Path::new(&self.material), false)?;
            args.extend(["--material".into(), self.material.clone()]);
        }
        for kv in self.params.split_whitespace() {
            let (name, value) = kv.split_once('=').context("Name=0.5")?;
            ensure!(
                !name.is_empty()
                    && name.bytes().all(|x| x.is_ascii_alphanumeric() || x == b'_')
                    && value.parse::<f32>()?.is_finite(),
                "Name=0.5"
            );
            args.extend(["--set".into(), kv.into()]);
        }
        Ok(args)
    }
}

pub(crate) fn assign(job: &mut Job, permit: impl Fn(&Arc<SceneFx>) -> Access) {
    if let Some(saved) = &job.scene_fx {
        job.fx_access = permit(saved);
    }
    if let Some(reel) = &mut job.reel
        && reel.sources.values().any(|s| s.job.scene_fx.is_some())
    {
        for source in Arc::make_mut(reel).sources.values_mut() {
            if let Some(fx) = &source.job.scene_fx {
                let grant = permit(fx);
                Arc::make_mut(source).job.fx_access = grant;
            }
        }
    }
}
pub(crate) fn watch_stop(job: &mut Job, stop: &Arc<std::sync::atomic::AtomicBool>) {
    job.fx_cancel = Cancellation::new(stop);
    if let Some(reel) = &mut job.reel
        && reel.sources.values().any(|s| s.job.scene_fx.is_some())
    {
        for source in Arc::make_mut(reel).sources.values_mut() {
            if source.job.scene_fx.is_some() {
                Arc::make_mut(source).job.fx_cancel = job.fx_cancel.clone();
            }
        }
    }
}

pub(crate) fn link_command(args: &[String]) -> Result<()> {
    ensure!(
        (2..=3).contains(&args.len()),
        "--mme-link PROJECT.m3we allow|revoke [SCENE_ID]"
    );
    let project = Path::new(&args[0]);
    let doc = crate::edit::Document::open(project)?;
    let id = if let Some(id) = args.get(2) {
        id.parse()?
    } else {
        doc.book.as_ref().map_or(1, |b| b.meta.last_scene)
    };
    ensure!(id > 0, "シーンを選択してください");
    if args[1] == "revoke" {
        return link(project, id, None);
    }
    ensure!(args[1] == "allow", "allow | revoke");
    let d = doc.scene_slot(id).context("シーンがありません")?;
    let saved = d.output.scene_fx.as_ref().context("FX がありません")?;
    let renderer = Renderer::new()?;
    let (device, queue) = renderer.fx_context();
    let fx = Live::new(&d.scene, saved, device, queue, &d.output.toon_source(), &d.output.fx_cancel)?;
    link(project, id, Some((saved, fx.manifest())))
}

// Reuse the final output's skinned mesh, output camera and composed color
// texture. The same GPU pass feeds Link's shared image or one CPU readback.
pub(crate) struct Output {
    live: Live,
    alpha: bool,
}
impl Live {
    pub(crate) fn manifest(&self) -> Arc<Manifest> {
        self.0.manifest.clone()
    }
}
impl Output {
    pub(crate) fn opaque_clear(
        &self,
        scene: &Scene,
        poses: &[scene::Pose],
        cam: &scene::Camera,
        time: f32,
    ) -> crate::render::SceneInput {
        self.live.opaque_clear(scene, poses, cam, time)
    }
    pub(crate) fn trace(&self) -> serde_json::Value {
        serde_json::Value::Array(self.live.programs().enumerate().map(|(index,p)|{
            serde_json::json!({
                "index":p.layer+1,"executionIndex":index+1,"kind":if p.effect.overlay {"accessory"}else if p.effect.material {"material"}else{"screen"},
                "standardRoles":p.effect.defaults.keys().collect::<Vec<_>>(),
                "skippedTechniques":p.opt.skipped.lock().unwrap_or_else(|v|v.into_inner()).iter().map(|(file,name,stage)|serde_json::json!({"file":file,"name":name,"stage":stage})).collect::<Vec<_>>(),
                "emptyTechniques":p.effect.variants.iter().filter(|v|v.range.is_empty()).map(|v|if v.role.is_empty() {"object"}else{v.role.as_str()}).collect::<Vec<_>>(),
                "offscreenTargets":p.effect.scenes.iter().map(|s| serde_json::json!({"name":s.target,"description":s.description,"defaultEffect":s.rules,"antiAlias":s.antialias,"samples":p.render.samples(&s.target),"clearDepth":s.clear_depth})).collect::<Vec<_>>(),
                "passCount":p.effect.declared_passes,"passes":p.effect.passes.iter().take(p.effect.declared_passes).map(|v|v.name.as_str()).collect::<Vec<_>>(),
                "offscreenCount":p.effect.scenes.len(),"textures":p.effect.textures.len(),
                "renderTargets":p.effect.textures.iter().map(|(name,t)|serde_json::json!({
                    "name":name, "width":t.w, "height":t.h,
                    "format":t.color.name,"requested":format!("{:?}",t.color.gpu),
                    "actual":(!p.render.storage.idle.contains(name)).then(||format!("{:?}",p.render.texture(name).format())),
                    "allocated":!p.render.storage.idle.contains(name),
                    "reusedFrom":p.render.storage.reuse.get(name),
                    "levels":p.effect.levels.get(name).copied().unwrap_or(1)
                })).collect::<Vec<_>>(),
                "depthTargets":p.effect.depths.iter().map(|(name,(w,h,format))|serde_json::json!({
                    "name":name, "width":w, "height":h, "format":format!("{:?}",format.gpu(p.render.device())),
                    "requested":format.name,"stencilBits":format.stencil.count_ones()
                })).collect::<Vec<_>>(),
                "imageTextures":p.effect.maps.iter().map(|(name,map)|serde_json::json!({
                    "name":name,"type":format!("{:?}",map.view),"dimensions":if map.file.is_none(){map.size([64;3]).map(Some)}else{map.dims},"levels":map.levels,
                    "fromFile":map.file.is_some(),"format":map.file.is_none().then_some(map.color.name)
                })).collect::<Vec<_>>(),
                "externalClear":p.effect.explicit_clear.then_some(p.effect.background),
                "scriptClass":p.effect.class,"scriptOrder":p.effect.order,
                "semantics":p.effect.semantics,"animatedTextures":p.effect.animations.len(),
                "materialRoles":p.effect.variants.iter().map(|v|if v.role.is_empty() {"object"}else{v.role.as_str()}).collect::<std::collections::BTreeSet<_>>(),
                "materialRedraw":p.redraws_scene(),
                "sharedInputs":p.render.shared_reads,"sharedOutputs":p.render.shared_writes,
                "sharedParameterInputs":p.effect.value_reads,"sharedParameterOutputs":p.effect.value_writes,
                "unboundSharedInputs":p.render.unbound
            })
        }).collect())
    }

    pub(crate) fn new(
        scene: &Scene,
        job: &Job,
        gpu: &Renderer,
        size: (u32, u32),
    ) -> Result<Option<Self>> {
        let Some(fx) = job.scene_fx.as_deref() else {
            return Ok(None);
        };
        let expected = match &job.fx_access {
            Access::Off => return Ok(None),
            Access::Explicit => None,
            Access::Approved(permit) => Some(permit.clone()),
        };
        let (w, h) = size;
        let (device, queue) = gpu.fx_context();
        let mut live = Live::compile(
            scene,
            &fx.first.file,
            &fx.first.arguments()?,
            &fx.after,
            w,
            h,
            device,
            queue,
            &job.toon_source(),
            expected,
            job.format == crate::export::Format::Exr,
            &job.fx_cancel,
        )?;
        live.2.output_rate(job.fps);
        Ok(Some(Self {
            live,
            alpha: job.transparent && job.format.alpha() && !job.use_plate,
        }))
    }
    pub(crate) fn file_layout(&self, format: crate::export::Format) -> crate::export::PixelLayout {
        use crate::export::{Format, PixelLayout};
        if format == Format::Exr {
            PixelLayout::Float
        } else if self.alpha && format.alpha() {
            PixelLayout::Straight
        } else {
            PixelLayout::Premultiplied
        }
    }
    pub(crate) fn apply(
        &self,
        gpu: &mut Renderer,
        scene: &Scene,
        poses: &[scene::Pose],
        cam: &scene::Camera,
        time: f32,
        input: Image,
        layout: crate::export::PixelLayout,
    ) -> Result<Image> {
        let run = &self.live.0;
        let (w, h) = (run.opt.w, run.opt.h);
        let mut cam = *cam;
        cam.aspect = w as f32 / h as f32;
        let (device, queue) = gpu.fx_context();
        let mut encoder = device.create_command_encoder(&Default::default());
        // This image includes the completed camera blend and any background.
        // Reading the raw renderer target here would bypass those operations.
        let mut float_scene = None;
        if !run.redraws_scene() {
            let src = if self.alpha {
                input.fx_straight()?
            } else {
                input.clone()
            };
            if src.texture.format() == wgpu::TextureFormat::Rgba16Float {
                ensure!(run.render.accepts_float(), "FX input format");
                float_scene = Some(src.texture.create_view(&Default::default()));
            } else {
                let dest = &run.render.input(&run.effect.scene).tex;
                ensure!(
                    src.texture.size() == dest.size() && src.texture.format() == dest.format(),
                    "FX input size or format"
                );
                encoder.copy_texture_to_texture(
                    src.texture.as_image_copy(),
                    dest.as_image_copy(),
                    dest.size(),
                );
            }
        }
        self.live
            .encode(gpu, &mut encoder, float_scene.as_ref(), scene, poses, &cam, &cam, (w, h), time)?;
        queue.submit([encoder.finish()]);
        let result = gpu.link_image(self.live.last().render.texture("").clone());
        result.fx_result(&input, self.alpha, self.live.last().effect.overlay, layout)
    }
    pub(crate) fn read(&self, image: Image) -> Result<Vec<u8>> {
        self.live.last().render.read_output(&image.texture)
    }
}
