//! One pipeline per scripted pass. Render targets persist between frames.
use super::attachments::{self, Pool, Reset, Surface};
use super::geometry::Geometry;
use super::{effect::*, *};
use crate::motion::Scene;
use rayon::prelude::*;
use wgpu as g;

use std::collections::BTreeSet;

// The sharing key belongs to one trusted stack, never to the device.
// Resolve the declaration and GPU format across all readers and writers
// before considering execution order (which can differ from file order).
type Key = (String, String, String);
fn key(fx: &Effect, name: &str) -> Key {
    let (ty, sem) = &fx.signatures[name];
    (name.into(), ty.clone(), sem.clone())
}
struct MovieSource {
    path: PathBuf,
    settings: animation::Playback,
    levels: u32,
    source: Options,
}
struct DepthSource {
    desc: (u32, u32, channels::Depth),
    explicit: bool,
    views: attachments::DepthViews,
}
#[derive(Default)]
pub(super) struct Shared {
    pub(super) values: EffectValues,
    images: HashMap<Key, (Texture, g::Texture)>,
    maps: HashMap<Key, asset::Map>,
    depths: HashMap<Key, DepthSource>,
    movies: HashMap<Key, MovieSource>,
    writers: HashMap<Key, usize>,
}
fn compatible32(device: &g::Device, fx: &Effect, name: &str) -> bool {
    let features = device.features();
    let can_filter = features.contains(g::Features::FLOAT32_FILTERABLE);
    let can_blend = features.contains(g::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES);
    // A child material may sample a shared image, or enable blending on
    // its parent's offscreen attachment, without any such pass in the parent.
    let offscreen = fx.scenes.iter().find(|s| s.target == name);
    if offscreen.is_some_and(|s| s.antialias) {
        return false;
    }
    if !can_blend
        && (offscreen.is_some()
            || fx.passes.iter().any(|p| {
                p.blend.is_some() && (p.target == name || p.extra.iter().any(|s| s == name))
            }))
    {
        return false;
    }
    can_filter
        || (!fx.shared.contains(name)
            && !fx.samplers.iter().any(|s| {
                s.texture == name
                    && !s.load_only
                    && (s.filtering() || fx.material || fx.passes.iter().any(|p| p.mesh))
            }))
}
fn target_texture(
    device: &g::Device,
    name: &str,
    t: &Texture,
    levels: u32,
    format: g::TextureFormat,
) -> Result<g::Texture> {
    let limit = device.limits().max_texture_dimension_2d;
    ensure!(t.w > 0 && t.h > 0 && t.w.max(t.h) <= limit,
        "FX の画像 {name} は {}×{} です。この GPU の 2D 画像は一辺 {limit} までです", t.w, t.h);
    asset::allocate(device, &g::TextureDescriptor {
        label: Some(name),
        size: g::Extent3d {
            width: t.w,
            height: t.h,
            depth_or_array_layers: 1,
        },
        mip_level_count: levels,
        sample_count: 1,
        dimension: g::TextureDimension::D2,
        format,
        usage: g::TextureUsages::TEXTURE_BINDING
            | g::TextureUsages::RENDER_ATTACHMENT
            | g::TextureUsages::COPY_SRC
            | g::TextureUsages::COPY_DST,
        view_formats: &[],
    })
}
impl Shared {
    pub(super) fn link(&mut self, device: &g::Device, defs: &mut [Definition]) -> Result<()> {
        let mut declarations = HashMap::<Key, (Texture, u32, bool, bool)>::new();
        for d in defs.iter() {
            let fx = &d.effect;
            for (name, views) in &fx.shared_depths {
                let k = key(fx, name);
                let desc = fx.depths[name];
                let explicit = !fx.implicit_depths.contains(name);
                let entry = self.depths.entry(k).or_insert_with(|| DepthSource {
                    desc,
                    explicit,
                    views: views.clone(),
                });
                if explicit {
                    ensure!(
                        !entry.explicit || entry.desc == desc,
                        "共有深度 {name} の寸法・形式が異なります"
                    );
                    entry.desc = desc;
                    entry.explicit = true;
                }
            }
            for name in &fx.shared {
                let k = key(fx, name);
                if let Some(settings) = fx.animations.get(name) {
                    let source = self.movies.entry(k.clone()).or_insert_with(|| MovieSource {
                        path: fx.resources[name].clone(),
                        settings: settings.clone(),
                        levels: fx.levels[name],
                        source: d.opt.clone(),
                    });
                    ensure!(
                        source.path == fx.resources[name] && source.levels == fx.levels[name],
                        "共有アニメーション {name} のファイル・ミップ数が異なります"
                    );
                    self.writers.entry(k).or_insert(d.layer);
                    continue;
                }
                if fx.imported_animations.contains(name) {
                    continue;
                }
                if let Some(map) = fx.maps.get(name) {
                    if map.file.is_some() {
                        let linked = self.maps.entry(k.clone()).or_insert_with(|| map.clone());
                        ensure!(map == linked, "共有画像 {name} の指定が異なります");
                        self.writers.entry(k).or_insert(d.layer);
                    }
                    continue;
                }
                let explicit = !fx.inherited.contains(name);
                let t = fx.textures[name];
                let levels = fx.levels[name];
                let entry = declarations
                    .entry(k.clone())
                    .or_insert((t, levels, explicit, true));
                if explicit {
                    ensure!(
                        !entry.2 || (entry.0 == t && entry.1 == levels),
                        "共有画像 {name} の寸法・形式・ミップ数が異なります"
                    );
                    entry.0 = t;
                    entry.1 = levels;
                    entry.2 = true;
                }
                entry.3 &= compatible32(device, fx, name);
                if fx.writes_color(name) {
                    if explicit {
                        self.writers.insert(k, d.layer);
                    } else {
                        self.writers.entry(k).or_insert(d.layer);
                    }
                }
            }
        }
        for (k, (t, levels, _, fp32)) in declarations {
            let format = asset::compatible_format(t.color.gpu, fp32);
            let tex = target_texture(device, &k.0, &t, levels, format)?;
            self.images.insert(k, (t, tex));
        }
        for d in defs {
            self.inherit(&mut d.effect, &d.opt)?;
            let fx = &mut d.effect;
            fx.scenes.retain(|s| {
                !fx.inherited.contains(&s.target) || {
                    let (ty, sem) = &fx.signatures[&s.target];
                    self.writers
                        .get(&(s.target.clone(), ty.clone(), sem.clone()))
                        == Some(&d.layer)
                }
            });
        }
        Ok(())
    }
    fn inherit(&self, fx: &mut Effect, options: &Options) -> Result<()> {
        for name in fx.shared_depths.keys().cloned().collect::<Vec<_>>() {
            if let Some(shared) = self.depths.get(&key(fx, &name)) {
                ensure!(
                    fx.implicit_depths.contains(&name) || fx.depths[&name] == shared.desc,
                    "共有深度 {name} の寸法・形式が異なります"
                );
                fx.depths.insert(name.clone(), shared.desc);
                fx.shared_depths.insert(name, shared.views.clone());
            }
        }
        for name in &fx.imported_animations {
            let Some(source) = self.movies.get(&key(fx, name)) else {
                ensure!(
                    !fx.samplers.iter().any(|s| &s.texture == name),
                    "共有アニメーション {name} が未定義です"
                );
                continue;
            };
            let mut settings = source.settings.clone();
            if let animation::Clock::Bound(ref mut s) = settings.clock {
                s.rebind(&source.source, options)?;
                let order = std::sync::atomic::Ordering::Relaxed;
                options
                    .inputs
                    .fetch_or(source.source.inputs.load(order), order);
            }
            fx.animations.insert(name.clone(), settings);
            fx.resources.insert(name.clone(), source.path.clone());
            fx.levels.insert(name.clone(), source.levels);
        }

        for name in &fx.inherited {
            if let Some((t, image)) = self.images.get(&key(fx, name)) {
                fx.textures.insert(name.clone(), *t);
                fx.levels.insert(name.clone(), image.mip_level_count());
            }
        }
        for name in &fx.shared {
            let k = key(fx, name);
            if let Some(map) = fx.maps.get_mut(name)
                && map.file.is_none()
                && let Some(import) = self.maps.get(&k)
            {
                ensure!(
                    map.view == import.view,
                    "共有画像 {name} の次元が異なります"
                );
                *map = import.clone();
                fx.levels.insert(name.clone(), map.levels);
            }
        }
        Ok(())
    }
    fn get(&self, fx: &Effect, name: &str) -> Result<Option<g::Texture>> {
        let Some((source, tex)) = self.images.get(&key(fx, name)) else {
            return Ok(None);
        };
        ensure!(
            *source == fx.textures[name] && tex.mip_level_count() >= fx.levels[name],
            "共有画像 {name} の寸法・形式・ミップ数が異なります"
        );
        Ok(Some(tex.clone()))
    }
}
pub(super) struct Target {
    pub color: channels::Color,
    pub tex: g::Texture,
    pub view: g::TextureView,
    // Read all levels, but render only to level zero.
    pub sample: g::TextureView,
    chain: Option<super::mips::Chain>,
}
impl Target {
    fn new(
        device: &g::Device,
        tex: g::Texture,
        color: channels::Color,
        cache: &mut super::mips::Pipelines,
    ) -> Result<Self> {
        let sample = tex.create_view(&Default::default());
        let chain = (tex.mip_level_count() > 1 || color.pack())
            .then(|| super::mips::Chain::new(device, &tex, cache, color.bits))
            .transpose()?;
        let view = if tex.mip_level_count() > 1 {
            super::mips::level(&tex, 0)
        } else {
            sample.clone()
        };
        Ok(Self {
            tex,
            view,
            sample,
            chain,
            color,
        })
    }
    fn plain(tex: g::Texture, view: g::TextureView) -> Self {
        Self {
            color: channels::Color::SCREEN,
            tex,
            sample: view.clone(),
            view,
            chain: None,
        }
    }
    pub(super) fn update(&self, encoder: &mut g::CommandEncoder) {
        if let Some(levels) = &self.chain {
            levels.build(encoder)
        }
    }
}
struct Draw {
    surface: Surface,
    pipeline: g::RenderPipeline,
    bind: g::BindGroup,
    verts: g::Buffer,
}
pub struct Session {
    cancel: Cancellation,
    pub(super) storage: transient::Storage,
    pub(super) shared_reads: BTreeSet<String>,
    pub(super) shared_writes: BTreeSet<String>,
    pub(super) unbound: BTreeSet<String>,
    device: g::Device,
    queue: g::Queue,
    uniforms: g::Buffer,
    targets: HashMap<String, Target>,
    draws: HashMap<usize, Draw>,
    meshes: HashMap<usize, Geometry>,
    resets: HashMap<usize, Reset>,
    input: Option<Target>,
    float_viewport: std::sync::OnceLock<g::TextureView>,
    movies: animation::Resources,
    snapshots: Vec<(g::Texture, g::Texture)>,
    transfer: Option<super::mips::Chain>,
    objects: Vec<Geometry>,
    current: Vec<(usize, Control)>,
    main: Option<Geometry>,
    clears: Vec<(String, [f32; 4])>,
    // Only the last program is normally read back. A display preview and
    // half-float export may share a session, with different row strides.
    read: [std::sync::OnceLock<g::Buffer>; 2],
}
pub(super) fn check(device: &g::Device, pass: &str) -> Result<()> {
    if let Some(e) = pollster::block_on(device.pop_error_scope()) {
        bail!("パス {pass} の GPU 設定を確認してください\n{e}")
    }
    Ok(())
}
pub(super) fn pipeline(
    device: &g::Device,
    pass: &Pass,
    target: &g::Texture,
    extra: &[&g::Texture],
    code: String,
    layout: Option<&g::PipelineLayout>,
    cull: Option<g::Face>,
    surface: &Surface,
) -> Result<g::RenderPipeline> {
    let mesh = pass.mesh;
    let samples = surface.samples;
    ensure!(
        !pass.stencil.is_enabled() || surface.depth_format.has_stencil_aspect(),
        "ステンシルを使うには対応した深度バッファが必要です"
    );
    let feature = match pass.fill {
        g::PolygonMode::Line => g::Features::POLYGON_MODE_LINE,
        g::PolygonMode::Point => g::Features::POLYGON_MODE_POINT,
        _ => g::Features::empty(),
    };
    ensure!(
        device.features().contains(feature),
        "この GPU で利用できない FillMode です {:?}",
        pass.fill
    );
    let mut outputs = vec![];
    for (index, t) in std::iter::once(target)
        .chain(extra.iter().copied())
        .enumerate()
    {
        ensure!(
            t.size() == target.size(),
            "複数の同時出力先のサイズが異なります"
        );
        outputs.push(Some(g::ColorTargetState {
            format: t.format(),
            blend: pass.blend.map(|mut blend| {
                if !surface.has_alpha[index] {
                    let no_alpha = |factor| match factor {
                        g::BlendFactor::DstAlpha => g::BlendFactor::One,
                        g::BlendFactor::OneMinusDstAlpha => g::BlendFactor::Zero,
                        g::BlendFactor::SrcAlphaSaturated => g::BlendFactor::Zero,
                        value => value,
                    };
                    blend.color.src_factor = no_alpha(blend.color.src_factor);
                    blend.color.dst_factor = no_alpha(blend.color.dst_factor);
                }
                blend
            }),
            write_mask: pass.masks[index],
        }));
    }
    let rounding = if pass.zwrite || pass.compare != g::CompareFunction::Always {
        surface.layout.fragment()
    } else {
        None
    };
    let source = super::coverage::shader(code, pass, samples, &outputs, rounding)?;
    let label = Some(pass.name.as_str());
    device.push_error_scope(g::ErrorFilter::Validation);
    let module = device.create_shader_module(g::ShaderModuleDescriptor { label, source });
    check(device, &pass.name)?;
    device.push_error_scope(g::ErrorFilter::Validation);
    device.push_error_scope(g::ErrorFilter::Internal);
    let pipeline = device.create_render_pipeline(&g::RenderPipelineDescriptor {
        label,
        layout,
        vertex: g::VertexState {
            module: &module,
            entry_point: Some(&pass.vs),
            compilation_options: Default::default(),
            buffers: &[g::VertexBufferLayout {
                array_stride: if mesh { 112 } else { 32 },
                step_mode: g::VertexStepMode::Vertex,
                attributes: &pass.vertices,
            }],
        },
        primitive: g::PrimitiveState {
            topology: if mesh {
                g::PrimitiveTopology::TriangleList
            } else {
                g::PrimitiveTopology::TriangleStrip
            },
            front_face: g::FrontFace::Cw,
            cull_mode: pass.cull.unwrap_or(cull),
            polygon_mode: pass.fill,
            ..Default::default()
        },
        depth_stencil: pass.depth_enabled().then_some(g::DepthStencilState {
            format: surface.depth_format,
            depth_write_enabled: pass.zwrite && surface.depth_format.has_depth_aspect(),
            depth_compare: if surface.depth_format.has_depth_aspect() {
                pass.compare
            } else {
                g::CompareFunction::Always
            },
            stencil: surface.layout.stencil_state(pass.stencil.clone()),
            bias: pass.bias,
        }),
        multisample: g::MultisampleState {
            count: samples,
            ..Default::default()
        },
        fragment: Some(g::FragmentState {
            module: &module,
            entry_point: Some(&pass.ps),
            compilation_options: Default::default(),
            targets: &outputs,
        }),
        multiview: None,
        cache: None,
    });
    let internal = check(device, &pass.name);
    check(device, &pass.name)?;
    internal?;
    Ok(pipeline)
}
impl Session {
    pub fn new(
        device: g::Device,
        queue: g::Queue,
        fx: &Effect,
        slang: &compiler::Slang,
        o: &Options,
        scene: &Scene,
        world: &Scene,
        file: &Path,
        ramps: &crate::render::ToonSource,
        shared: &Shared,
        plan: Plan,
    ) -> Result<Self> {
        slang.cancel.check()?;
        let screen = fx.passes.as_slice();
        let compiled = screen
            .par_iter()
            .enumerate()
            .filter(|(_, p)| !fx.material && !p.mesh)
            .map(|(i, p)| (i, slang.shader(i, fx, p)))
            .collect::<Vec<_>>();
        slang.cancel.check()?;
        let storage = transient::Storage::plan(fx, &compiled, o.companion.is_some(), |name| {
            asset::compatible_format(fx.textures[name].color.gpu, compatible32(&device, fx, name))
        });
        let mut targets = HashMap::new();
        let mut shared_reads = BTreeSet::new();
        let mut shared_writes = BTreeSet::new();
        let mut unbound = BTreeSet::new();
        let mut mip_pipelines = super::mips::Pipelines::default();
        let output = Texture {
            w: o.w,
            h: o.h,
            color: if plan.float_output { channels::Color::FLOAT_SCREEN }
                else { channels::Color::SCREEN },
        };
        let shadow_format = if device.features().contains(g::Features::FLOAT32_FILTERABLE) {
            g::TextureFormat::R32Float
        } else {
            g::TextureFormat::Rgba16Float
        };
        for (name, t) in fx
            .textures
            .iter()
            .map(|(s, t)| (s.as_str(), t))
            .chain([("", &output)])
        {
            slang.cancel.check()?;
            if storage.idle.contains(name) || storage.reuse.contains_key(name) {
                continue;
            }
            let format = asset::compatible_format(t.color.gpu, compatible32(&device, fx, name));
            let levels = fx.levels.get(name).copied().unwrap_or(1);
            let src = if fx.shared.contains(name) {
                shared.get(fx, name)?
            } else {
                None
            };
            let tex = match src {
                Some(tex) => tex,
                None => target_texture(&device, name, t, levels, format)?,
            };
            let target = Target::new(&device, tex, t.color, &mut mip_pipelines)?;
            targets.insert(name.to_owned(), target);
        }
        for (name, owner) in &storage.reuse {
            let tex = targets[owner].tex.clone();
            let target = Target::new(&device, tex, fx.textures[name].color, &mut mip_pipelines)?;
            targets.insert(name.clone(), target);
        }
        for name in &fx.shared {
            if fx.writes_color(name)
                || fx.animations.contains_key(name) && !fx.imported_animations.contains(name)
                || fx.maps.get(name).is_some_and(|m| m.file.is_some())
                    && shared.writers.get(&key(fx, name)) == Some(&o.layer)
            {
                shared_writes.insert(name.clone());
            }
            if fx.samplers.iter().any(|s| s.texture == *name) {
                if shared.writers.contains_key(&key(fx, name)) {
                    shared_reads.insert(name.clone());
                } else {
                    unbound.insert(name.clone());
                }
            }
        }
        let mut movies = animation::Resources::default();
        if !fx.material {
            let mut files = asset::Pool::default();
            for (name, map) in &fx.maps {
                let (tex, view) = files
                    .load(&device, &queue, slang, 0, name, map)
                    .with_context(|| format!("通常テクスチャ {name}"))?;
                targets.insert(name.clone(), Target::plain(tex, view));
            }
            for name in fx.animations.keys() {
                let (tex, view) = movies.bind(&device, slang, fx, 0, name)?;
                targets.insert(name.clone(), Target::plain(tex, view));
            }
        }
        let samplers = fx
            .samplers
            .iter()
            .map(|_| std::sync::OnceLock::new())
            .collect::<Vec<_>>();
        let uniforms = fx.layout.buffer(&device)?;
        let mut objects = Vec::new();
        let mut clears = vec![];
        // Shared textures in offscreen passes must be ready before their consumers.
        if let Some(c) = plan.clear_backdrop {
            clears.push((String::new(), c))
        }
        let child = |path: &Path, offscreen: bool| -> Result<Effect> {
            let src = slang.preprocess(path, &o.root)?;
            let mut mat = Effect::parse(
                &src,
                &Options {
                    file: path.to_owned(),
                    offscreen,
                    params: HashMap::new(),
                    companion: None,
                    ..o.clone()
                },
            )
            .with_context(|| format!("材質用 FX {}", path.display()))?;
            shared.inherit(&mut mat, o)?;
            ensure!(mat.material, "オフスクリーン内の画面用 FX には未対応です");
            Ok(mat)
        };
        let mut pending = Vec::new();
        for sub in &fx.scenes {
            let sources =
                super::geometry::resolve(file, &sub.rules, world, &o.owner, &o.root, slang)?;
            if sources.is_empty() {
                clears.push((sub.target.clone(), sub.clear));
                continue;
            }
            let mut group = Vec::with_capacity(sources.len());
            for (path, selected) in sources {
                let material = if let Some(path) = path {
                    eprintln!(
                        "{} ← {}",
                        sub.target,
                        path.file_name().unwrap_or_default().to_string_lossy()
                    );
                    child(&path, true)?
                } else {
                    super::effect::standard::material()?
                };
                group.push((material, selected));
            }
            pending.push((sub, group));
        }
        let mut companion = o.companion.as_ref().map(|p| child(p, false)).transpose()?;
        // A child material can have private targets with exactly the
        // same spelling as the parent's. Only compatible shared declarations
        // may see each other. An empty shared buffer is transparent until
        // a matching writer fills it.
        let mut local_shared = HashMap::<Key, String>::new();
        for (index, mat) in pending
            .iter_mut()
            .flat_map(|(_, group)| group.iter_mut().map(|(m, _)| m))
            .chain(companion.iter_mut())
            .enumerate()
        {
            let mut aliases = HashMap::new();
            for z in mat.depths.keys() {
                aliases.insert(z.clone(), format!("$child{index}:{z}"));
            }
            for (name, t) in &mat.textures {
                let used = mat.samplers.iter().any(|s| s.texture == *name);
                let writes = mat.writes_color(name);
                if !used && !writes {
                    continue;
                }
                let local = format!("$child{index}:{name}");
                let mut assigned = None;
                if mat.shared.contains(name) {
                    let k = key(mat, name);
                    if used {
                        if shared.writers.contains_key(&k) {
                            shared_reads.insert(name.clone());
                        } else if !writes {
                            unbound.insert(name.clone());
                        }
                    }
                    if writes {
                        shared_writes.insert(name.clone());
                    }
                    if fx.shared.contains(name) && key(fx, name) == k {
                        shared.get(mat, name)?;
                        continue;
                    }
                    if let Some(prior) = local_shared.get(&k) {
                        let previous = &targets[prior].tex;
                        ensure!(
                            mat.inherited.contains(name)
                                || (previous.width() == t.w
                                    && previous.height() == t.h
                                    && previous.mip_level_count() == mat.levels[name]
                                    && targets[prior].color == t.color
                                    && previous.format()
                                        == asset::compatible_format(
                                            t.color.gpu,
                                            compatible32(&device, mat, name)
                                        )),
                            "共有画像 {name} の寸法・形式・ミップ数が異なります"
                        );
                        aliases.insert(name.clone(), prior.clone());
                        continue;
                    }
                    assigned = shared.get(mat, name)?;
                    local_shared.insert(k, local.clone());
                }
                let tex = if let Some(tex) = assigned {
                    tex
                } else {
                    let format =
                        asset::compatible_format(t.color.gpu, compatible32(&device, mat, name));
                    let levels = mat.levels[name];
                    target_texture(&device, name, t, levels, format)?
                };
                let target = Target::new(&device, tex, t.color, &mut mip_pipelines)?;
                targets.insert(local.clone(), target);
                aliases.insert(name.clone(), local);
            }
            mat.scope_targets(&aliases);
        }
        // TEXTUREVALUE is sampled at the start of a frame, independently of
        // any render target writes later in the technique, including clears.
        let mut snapshots = Vec::new();
        for mat in pending
            .iter()
            .flat_map(|(_, g)| g.iter().map(|(m, _)| m))
            .chain(companion.iter())
            .chain([fx])
        {
            for s in mat.samplers.iter().filter(|s| s.load_only) {
                let key = format!("$frame:{}", s.texture);
                if targets.contains_key(&key)
                    || mat.resources.contains_key(&s.texture)
                    || mat.maps.contains_key(&s.texture)
                    || mat.images.contains_key(&s.texture)
                    || mat.animations.contains_key(&s.texture)
                {
                    continue;
                }
                let src = targets.get(&s.texture).context("TEXTUREVALUE")?.tex.clone();
                ensure!(
                    src.usage().contains(g::TextureUsages::COPY_SRC),
                    "TEXTUREVALUE が参照する画像 {} を共有してください",
                    s.texture
                );
                let size = g::Extent3d {
                    width: src.width(),
                    height: src.height(),
                    depth_or_array_layers: 1,
                };
                let tex = asset::allocate(&device, &g::TextureDescriptor {
                    label: Some(&key),
                    size,
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: g::TextureDimension::D2,
                    format: src.format(),
                    usage: g::TextureUsages::TEXTURE_BINDING | g::TextureUsages::COPY_DST,
                    view_formats: &[],
                })?;
                let view = tex.create_view(&Default::default());
                snapshots.push((src, tex.clone()));
                targets.insert(key, Target::plain(tex, view));
            }
        }
        let needs_shadow = |mat: &Effect| mat.samplers.iter().any(|s| s.texture == SHADOW);
        let custom_depth = companion
            .as_ref()
            .or_else(|| (fx.material && !fx.overlay).then_some(fx))
            .filter(|m| m.variants.iter().any(|v| v.role == "zplot"));
        if custom_depth.is_some()
            || (fx.material && needs_shadow(fx))
            || companion.as_ref().is_some_and(needs_shadow)
            || pending
                .iter()
                .any(|(_, group)| group.iter().any(|(m, _)| needs_shadow(m)))
        {
            let size = crate::render::SHADOW_SIZE;
            let tex = asset::allocate(&device, &g::TextureDescriptor {
                label: Some(SHADOW),
                size: g::Extent3d {
                    width: size,
                    height: size,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: g::TextureDimension::D2,
                format: shadow_format,
                usage: g::TextureUsages::TEXTURE_BINDING | g::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            })?;
            let view = tex.create_view(&Default::default());
            targets.insert(SHADOW.to_string(), Target::plain(tex, view));
            let fallback;
            let plot = if let Some(depth) = custom_depth {
                depth
            } else {
                fallback = shadow_program(o)?;
                &fallback
            };
            objects.push(Geometry::new(
                &device,
                &queue,
                slang,
                plot,
                world,
                &targets[SHADOW].tex,
                SHADOW,
                [1.; 4],
                &vec![assignment::Slots::All; world.actors.len()],
                &targets,
                ramps,
            )?);
        }
        while !pending.is_empty() {
            let i = pending
                .iter()
                .position(|(sub, group)| {
                    !group.iter().any(|(mat, _)| {
                        mat.samplers.iter().any(|s| {
                            pending.iter().any(|(other, _)| {
                                other.target == s.texture && other.target != sub.target
                            })
                        })
                    })
                })
                .context("描画先が循環参照しています")?;
            let (sub, group) = pending.remove(i);
            let programs = group
                .iter()
                .map(|(m, selected)| (m, selected.as_slice()))
                .collect::<Vec<_>>();
            objects.push(Geometry::group(
                &device,
                &queue,
                slang,
                &programs,
                world,
                &targets[&sub.target].tex,
                &sub.target,
                sub.clear,
                sub.clear_depth,
                sub.antialias,
                None,
                &targets,
                ramps,
            )?);
        }
        ensure!(
            !(fx.material && o.companion.is_some()),
            "材質用FXの追加指定には画面用FXを選択してください"
        );
        let draw_over = |mat: &Effect, name: &str| -> Result<Geometry> {
            let mask = vec![assignment::Slots::All; world.actors.len()];
            let mut g = Geometry::group(
                &device,
                &queue,
                slang,
                &[(mat, &mask)],
                world,
                &targets[name].tex,
                name,
                fx.background,
                1.,
                false,
                None,
                &targets,
                ramps,
            )?;
            g.clear = None;
            Ok(g)
        };
        let mut main = if plan.finish_backdrop {
            Some(draw_over(&super::effect::standard::material()?, "")?)
        } else if plan.over_backdrop {
            Some(draw_over(companion.as_ref().unwrap_or(fx), &fx.scene)?)
        } else if fx.material {
            Some(Geometry::new(
                &device,
                &queue,
                slang,
                fx,
                scene,
                &targets[""].tex,
                "",
                [1.; 4],
                &vec![assignment::Slots::All; scene.actors.len()],
                &targets,
                ramps,
            )?)
        } else if let Some(mat) = companion {
            Some(Geometry::new(
                &device,
                &queue,
                slang,
                &mat,
                world,
                &targets[&fx.scene].tex,
                &fx.scene,
                fx.background,
                &vec![assignment::Slots::All; world.actors.len()],
                &targets,
                ramps,
            )?)
        } else {
            None
        };
        if let Some(g) = &mut main
            && !plan.over_backdrop
            && !plan.finish_backdrop
            && !fx.material
        {
            if let Some(c) = fx.external_color {
                g.clear = Some(c);
            }
            if let Some(z) = fx.external_depth {
                g.clear_depth = z;
            }
        }
        let mut draws = HashMap::new();
        let mut meshes = HashMap::new();
        let mut resets = HashMap::new();
        let mut pool = Pool::new(&device, &targets, "", false);
        if !fx.material {
            for (i, step) in fx.steps.iter().enumerate() {
                match step {
                    Step::Color(_, _) | Step::Depth(_, _) => {
                        resets.insert(i, pool.reset(fx, step)?);
                    }
                    Step::Draw(index) if fx.passes[*index].mesh => {
                        let pass = &fx.passes[*index];
                        let surface = pass.validation("targets", pool.pass(fx, pass))?;
                        let selected = vec![assignment::Slots::All; scene.actors.len()];
                        let g = Geometry::group(
                            &device,
                            &queue,
                            slang,
                            &[(fx, &selected)],
                            scene,
                            &targets[&pass.target].tex,
                            &pass.target,
                            [0.; 4],
                            1.,
                            false,
                            Some((*index, surface)),
                            &targets,
                            ramps,
                        )?;
                        meshes.insert(*index, g);
                    }
                    _ => {}
                }
            }
        }
        for (index, result) in compiled {
            slang.cancel.check()?;
            let pass = &screen[index];
            let surface = pass.validation("targets", pool.pass(fx, pass))?;
            let code = result?;
            let target = &targets[&pass.target].tex;
            let mut entries = vec![];
            let mut layout = vec![];
            let mut add = |binding, ty, resource| {
                layout.push(g::BindGroupLayoutEntry {
                    binding,
                    visibility: g::ShaderStages::VERTEX_FRAGMENT,
                    ty,
                    count: None,
                });
                entries.push(g::BindGroupEntry { binding, resource });
            };
            add(
                0,
                g::BindingType::Buffer {
                    ty: g::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                uniforms.as_entire_binding(),
            );
            // Entry points use only a subset of the effect's samplers. Slang
            // prunes unreferenced globals when linking this particular pair.
            for (i, s) in fx.samplers.iter().enumerate() {
                let b = 2 * i as u32 + 1;
                if code.contains(&format!("@binding({b})")) {
                    ensure!(
                        s.load_only
                            || (s.texture != pass.target && !pass.extra.contains(&s.texture)),
                        "{} は同じ画像に対して読み書きしています",
                        pass.name
                    );
                    let src = targets
                        .get(&s.source(&targets))
                        .with_context(|| format!("未定義のテクスチャ {}", s.texture))?;
                    add(
                        b,
                        g::BindingType::Texture {
                            sample_type: g::TextureSampleType::Float {
                                filterable: s.filtering(),
                            },
                            view_dimension: fx
                                .maps
                                .get(&s.texture)
                                .map_or(g::TextureViewDimension::D2, |m| m.view),
                            multisampled: false,
                        },
                        g::BindingResource::TextureView(&src.sample),
                    );
                }
                if code.contains(&format!("@binding({})", b + 1)) {
                    add(
                        b + 1,
                        g::BindingType::Sampler(if s.filtering() {
                            g::SamplerBindingType::Filtering
                        } else {
                            g::SamplerBindingType::NonFiltering
                        }),
                        g::BindingResource::Sampler(samplers[i].get_or_init(|| s.sampler(&device))),
                    );
                }
            }
            device.push_error_scope(g::ErrorFilter::Validation);
            let group = device.create_bind_group_layout(&g::BindGroupLayoutDescriptor {
                label: None,
                entries: &layout,
            });
            let bind = device.create_bind_group(&g::BindGroupDescriptor {
                label: None,
                layout: &group,
                entries: &entries,
            });
            let pipeline_layout = device.create_pipeline_layout(&g::PipelineLayoutDescriptor {
                label: None,
                bind_group_layouts: &[&group],
                push_constant_ranges: &[],
            });
            pass.validation("bindings", check(&device, &pass.name))?;
            let pipeline = pass.validation(
                "pipeline",
                pipeline(
                    &device,
                    pass,
                    target,
                    &pass
                        .extra
                        .iter()
                        .map(|n| &targets[n].tex)
                        .collect::<Vec<_>>(),
                    code,
                    Some(&pipeline_layout),
                    None,
                    &surface,
                ),
            )?;
            let verts = pass.validation("vertices", attachments::quad(&device, pass, target))?;
            draws.insert(
                index,
                Draw {
                    surface,
                    pipeline,
                    bind,
                    verts,
                },
            );
        }
        // The source is produced by the scene renderer before the script
        // starts. Never expose it to a pre-pass until ScriptExternal runs.
        let mut transfer = None;
        let input = if (main.is_none() || plan.over_backdrop || fx.overlay)
            && (fx.steps.contains(&Step::External) || !fx.scene.is_empty() || plan.float_output)
        {
            let dst = &targets[&fx.scene].tex;
            let texture = asset::allocate(&device, &g::TextureDescriptor {
                label: Some("MME external input"),
                size: g::Extent3d {
                    width: o.w,
                    height: o.h,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: g::TextureDimension::D2,
                format: g::TextureFormat::Bgra8Unorm,
                usage: g::TextureUsages::RENDER_ATTACHMENT
                    | g::TextureUsages::COPY_SRC
                    | g::TextureUsages::COPY_DST
                    | g::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })?;
            let view = texture.create_view(&Default::default());
            if texture.format() != dst.format() || texture.size() != dst.size() {
                transfer = Some(super::mips::Chain::transfer(&device, &view, dst)?);
            }
            Some(Target::plain(texture, view))
        } else {
            None
        };
        let current = o
            .controls
            .lock()
            .map_err(|_| anyhow::anyhow!("FX control data"))?
            .iter()
            .enumerate()
            .filter(|(_, c)| c.origin.is_none() && (c.current || !c.owner))
            .map(|(i, c)| (ROWS + i * 4, c.clone()))
            .collect();
        Ok(Self {
            cancel: slang.cancel.clone(),
            storage,
            device,
            queue,
            current,
            uniforms,
            targets,
            shared_reads,
            shared_writes,
            unbound,
            read: Default::default(),
            draws,
            meshes,
            resets,
            input,
            float_viewport: Default::default(),
            objects,
            movies,
            snapshots,
            transfer,
            main,
            clears,
        })
    }

    pub(super) fn begin_frame(&self, encoder: &mut g::CommandEncoder) {
        for (source, snapshot) in &self.snapshots {
            encoder.copy_texture_to_texture(
                source.as_image_copy(),
                snapshot.as_image_copy(),
                snapshot.size(),
            );
        }
    }
    pub(super) fn device(&self) -> &g::Device {
        &self.device
    }
    pub(super) fn samples(&self, name: &str) -> Option<u32> {
        self.objects.iter().find_map(|obj| obj.samples_for(name))
    }
    pub(super) fn uses_mesh(&self) -> bool {
        self.main.is_some() || !self.objects.is_empty() || !self.meshes.is_empty()
    }
    pub(super) fn can_capture(&self, shadow: bool) -> bool {
        self.main.as_ref().is_some_and(|m| m.can_capture(shadow))
    }
    pub(super) fn capture(
        &self, gpu: &crate::render::Renderer, enc: &mut g::CommandEncoder,
        target: &g::Texture, depth: &g::TextureView, scene: &crate::motion::Scene,
        poses: &[crate::scene::Pose], data: &super::FrameData,
    ) -> Result<()> {
        let screen = Target::plain(target.clone(), target.create_view(&Default::default()));
        let targets = HashMap::from([(String::new(), screen)]);
        self.main.as_ref().context("MME capture")?.render(
            &self.queue, enc, &targets, scene, poses, data, Some(depth), &[], gpu, None,
        )
    }
    pub(super) fn input(&self, name: &str) -> &Target {
        self.input.as_ref().unwrap_or(&self.targets[name])
    }
    pub(super) fn accepts_float(&self) -> bool {
        self.transfer.is_some()
    }
    pub(super) fn viewport(&self, name: &str, float: bool) -> Result<&g::TextureView> {
        let input = self.input(name);
        if !float {
            return Ok(&input.view);
        }
        if self.float_viewport.get().is_none() {
            let tex = asset::allocate(&self.device, &g::TextureDescriptor {
                label: Some("FX floating point viewport"),
                size: input.tex.size(),
                mip_level_count: 1,
                sample_count: 1,
                dimension: g::TextureDimension::D2,
                format: g::TextureFormat::Rgba16Float,
                usage: g::TextureUsages::RENDER_ATTACHMENT | g::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })?;
            let _ = self.float_viewport.set(tex.create_view(&Default::default()));
        }
        self.float_viewport.get().context("FX viewport")
    }
    pub(super) fn target(&self, name: &str) -> &g::TextureView {
        &self.targets[name].view
    }

    pub(super) fn encode(
        &self,
        encoder: &mut g::CommandEncoder,
        gpu: &Renderer,
        scene: &Scene,
        poses: &[scene::Pose],
        world: &Scene,
        world_poses: &[scene::Pose],
        data: &FrameData,
        fx: &Effect,
        depth: Option<&g::TextureView>,
        float_scene: Option<&g::TextureView>,
        prefix: bool,
        plan: Plan,
    ) -> Result<()> {
        let post = fx.order == "postprocess";
        if !post || prefix {
            self.movies.update(&self.queue, data)?;
            self.queue
                .write_buffer(&self.uniforms, 0, bytemuck::cast_slice(&data[..fx.layout.rows]));
            for (name, clear) in &self.clears {
                let [r, g, b, a] = clear.map(f64::from);
                let _pass = encoder.begin_render_pass(&g::RenderPassDescriptor {
                    color_attachments: &[Some(g::RenderPassColorAttachment {
                        view: &self.targets[name].view,
                        resolve_target: None,
                        ops: g::Operations {
                            load: g::LoadOp::Clear(g::Color { r, g, b, a }),
                            store: g::StoreOp::Store,
                        },
                    })],
                    ..Default::default()
                });
            }
            for (name, _) in &self.clears {
                self.targets[name].update(encoder);
            }
            for geo in &self.objects {
                geo.render(
                    &self.queue,
                    encoder,
                    &self.targets,
                    world,
                    world_poses,
                    data,
                    None,
                    &self.current,
                    gpu,
                    None,
                )?;
            }
        }
        let main = |enc: &mut g::CommandEncoder| -> Result<()> {
            if self.main.is_none() || plan.over_backdrop || self.input.is_some() {
                let dst = &self.targets[&fx.scene];
                if let Some(blit) = &self.transfer {
                    if let Some(view) = float_scene {
                        blit.transfer_from(&self.device, enc, view);
                    } else {
                        blit.build(enc);
                    }
                } else if let Some(src) = &self.input {
                    enc.copy_texture_to_texture(
                        src.tex.as_image_copy(),
                        dst.tex.as_image_copy(),
                        dst.tex.size(),
                    );
                }
                dst.update(enc);
            }
            if let Some(g) = &self.main {
                g.render(
                    &self.queue,
                    enc,
                    &self.targets,
                    scene,
                    poses,
                    data,
                    depth,
                    if fx.overlay { &[] } else { &self.current },
                    gpu,
                    None,
                )?;
            }
            Ok(())
        };
        if fx.material {
            return main(encoder);
        }
        // This boundary is outside all loops and unique in a post script.
        // Keep original step indices for the reset/draw tables.
        let (start, end) = match fx.steps.iter().position(|s| *s == Step::External) {
            Some(split) if prefix => (0, split),
            Some(split) => (split, fx.steps.len()),
            None => {
                if !plan.finish_backdrop {
                    main(encoder)?
                }
                (0, fx.steps.len())
            }
        };
        let mut cursor = iteration::Cursor::watching(&self.cancel);
        while let Some(index) = cursor.next(end - start, data, |i| {
            if let Step::Repeat(r) = fx.steps[start + i] {
                Some(r)
            } else {
                None
            }
        })? {
            let i = start + index;
            match fx.steps[i] {
                Step::Repeat(_) => unreachable!(),
                Step::Depth(..) | Step::Color(..) => {
                    self.resets[&i].run(encoder, &self.targets, None, data)
                }
                Step::External => main(encoder)?,
                Step::Draw(n) => {
                    if let Some(g) = self.meshes.get(&n) {
                        g.render(
                            &self.queue,
                            encoder,
                            &self.targets,
                            scene,
                            poses,
                            data,
                            depth,
                            if fx.overlay { &[] } else { &self.current },
                            gpu,
                            Some(&cursor),
                        )?;
                    } else {
                        let draw = &self.draws[&n];
                        cursor.write(&self.device, encoder, &self.uniforms, fx.layout);
                        let pass = &fx.passes[n];
                        let mut rp = draw.surface.begin(encoder, &self.targets, None, None, None);
                        rp.set_pipeline(&draw.pipeline);
                        rp.set_stencil_reference(pass.reference & draw.surface.layout.stencil);
                        rp.set_blend_constant(pass.blend_factor);
                        rp.set_bind_group(0, &draw.bind, &[]);
                        rp.set_vertex_buffer(0, draw.verts.slice(..));
                        rp.draw(0..4, 0..1);
                        drop(rp);
                        draw.surface.finish(encoder, &self.targets);
                    }
                }
            }
        }
        if plan.finish_backdrop {
            main(encoder)?;
        }
        Ok(())
    }

    pub(super) fn upload(&self, pixels: &mut [u8], fx: &Effect, backdrop: Option<[f32; 4]>) {
        let src = &self.input(&fx.scene).tex;
        let bg = backdrop
            .unwrap_or(fx.background)
            .map(|x| (x.clamp(0., 1.) * 255.).round() as u16);
        for p in pixels.chunks_exact_mut(4) {
            let a = u16::from(p[3]);
            for k in 0..3 {
                p[k] = ((u16::from(p[k]) * a + bg[2 - k] * (255 - a) + 127) / 255) as u8
            }
            p[3] = 255;
        }
        let upload = |tex: &g::Texture, bpp, buf: &[u8]| {
            self.queue.write_texture(
                tex.as_image_copy(),
                buf,
                g::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(tex.width() * bpp),
                    rows_per_image: None,
                },
                tex.size(),
            )
        };
        upload(src, 4, pixels);
    }

    #[cfg(m3we_ui_check)]
    pub(super) fn verify_live(&self, n: u32) -> Result<()> {
        if !matches!(n, 0 | 30) || std::env::var_os("M3WE_CHECK_FX").is_none() {
            return Ok(());
        }
        let dest =
            PathBuf::from(std::env::var("M3WE_CHECK_DIR")?).join(format!("viewport-{n}.png"));
        if dest.exists() {
            return Ok(());
        }
        let tex = &self.targets[""].tex;
        let image = self.read_pixels(
            self.device.create_command_encoder(&Default::default()),
            vec![0; (tex.width() * tex.height() * 4) as usize],
        )?;
        crate::save_png(&dest, image, tex.width(), tex.height())?;
        Ok(())
    }

    pub(super) fn read_pixels(
        &self,
        encoder: g::CommandEncoder,
        pixels: Vec<u8>,
    ) -> Result<Vec<u8>> {
        self.read_into(&self.targets[""].tex, encoder, pixels, true)
    }
    pub(super) fn texture(&self, name: &str) -> &g::Texture {
        &self.targets[name].tex
    }
    pub(super) fn read_output(&self, src: &g::Texture) -> Result<Vec<u8>> {
        let bytes = if src.format() == g::TextureFormat::Rgba16Float { 8 } else { 4 };
        let n = src.width() as usize * src.height() as usize * bytes;
        self.read_into(
            src,
            self.device.create_command_encoder(&Default::default()),
            vec![0; n],
            false,
        )
    }
    fn read_into(
        &self,
        src: &g::Texture,
        mut encoder: g::CommandEncoder,
        mut pixels: Vec<u8>,
        opaque: bool,
    ) -> Result<Vec<u8>> {
        let float = src.format() == g::TextureFormat::Rgba16Float;
        let row = src.width() * if float { 8 } else { 4 };
        ensure!(!opaque || !float, "Expected a display texture");
        ensure!(pixels.len() == row as usize * src.height() as usize, "FX readback size");
        let pitch = row.next_multiple_of(g::COPY_BYTES_PER_ROW_ALIGNMENT);
        let slot = &self.read[usize::from(float)];
        if slot.get().is_none() {
            let buffer = asset::gpu_buffer(&self.device, &g::BufferDescriptor {
                label: Some("FX readback"),
                size: u64::from(pitch) * u64::from(src.height()),
                usage: g::BufferUsages::MAP_READ | g::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })?;
            let _ = slot.set(buffer);
        }
        let read = slot.get().context("FX readback")?;
        encoder.copy_texture_to_buffer(
            src.as_image_copy(),
            g::TexelCopyBufferInfo {
                buffer: read,
                layout: g::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(pitch),
                    rows_per_image: None,
                },
            },
            src.size(),
        );
        let submit = self.queue.submit([encoder.finish()]);
        let view = read.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        view.map_async(g::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        self.device
            .poll(g::Maintain::WaitForSubmissionIndex(submit));
        rx.recv()??;
        let w = row as usize;
        for (row, out) in view
            .get_mapped_range()
            .chunks_exact(pitch as usize)
            .zip(pixels.chunks_exact_mut(w))
        {
            out.copy_from_slice(&row[..w]);
            if opaque {
                for a in out.iter_mut().skip(3).step_by(4) {
                    *a = 255
                }
            }
        }
        read.unmap();
        Ok(pixels)
    }
}
