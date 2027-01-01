//! Execute MMDPass=object with the project's posed geometry, including
//! child effects selected by an offscreen render target's DefaultEffect.
use super::assignment::{Assignment, Slots};
use super::{
    attachments::{self, Pool, Reset, Surface},
    effect::{Effect, Role, Step},
    playback::Target,
    *,
};
use crate::motion::Scene;
use wgpu::{self as g, util::DeviceExt};

fn matches(mask: &str, name: &str) -> bool {
    if mask == "*.*" || mask == "*" {
        return true;
    }
    // Wildcards consume Unicode characters. Avoid recursive backtracking and
    // file system glob expansion: the only candidates are loaded actors.
    let mask = mask.to_lowercase().chars().collect::<Vec<_>>();
    let name = name.to_lowercase().chars().collect::<Vec<_>>();
    let (mut i, mut j, mut star, mut restart) = (0, 0, None, 0);
    while j < name.len() {
        if mask.get(i) == Some(&'*') {
            i += 1;
            star = Some(i);
            restart = j;
        } else if mask.get(i).is_some_and(|&c| c == '?' || c == name[j]) {
            i += 1;
            j += 1;
        } else if let Some(index) = star {
            restart += 1;
            j = restart;
            i = index;
        } else {
            return false;
        }
    }
    mask[i..].iter().all(|&c| c == '*')
}
// A target can give different models or accessories their own child
// effect. Do not resolve or load rules which did not match the scene.
pub fn resolve(
    path: &Path,
    rules: &str,
    scene: &Scene,
    owner: &str,
    root: &Path,
    slang: &compiler::Slang,
) -> Result<Vec<(Option<PathBuf>, Vec<Slots>)>> {
    // None is an explicit request for the built-in material. Hidden
    // objects are not in a group. Rules are ordered, including wildcards.
    let mut groups = Vec::<(Option<PathBuf>, Vec<Slots>)>::new();
    let mut add = |idx: usize, file: Option<PathBuf>, slots: Slots| -> Result<()> {
        let choice = if let Some(n) = groups.iter().position(|(p, _)| *p == file) {
            n
        } else {
            groups.push((file, vec![Slots::None; scene.actors.len()]));
            groups.len() - 1
        };
        let selected = &mut groups[choice].1[idx];
        match (selected, slots) {
            (Slots::Some(a), Slots::Some(b)) => {
                a.extend(b);
                a.sort_unstable();
            }
            (dst, v) => *dst = v,
        }
        Ok(())
    };
    let owner = super::control_target(scene, owner, None);
    for (idx, actor) in scene.actors.iter().enumerate() {
        let source = &actor.model.path;
        let name = source
            .file_name()
            .context("モデル名がありません")?
            .to_string_lossy();
        let mut selection = "none";
        for rule in rules.split(';').filter(|s| !s.trim().is_empty()) {
            let (mask, rhs) = rule
                .split_once('=')
                .context("DefaultEffect の書式を確認してください")?;
            let mask = mask.trim();
            if if mask.eq_ignore_ascii_case("self") || mask.eq_ignore_ascii_case("(self)") {
                owner == Some(idx)
            } else {
                matches(mask, &name)
            } {
                selection = rhs.trim();
                break;
            }
        }
        let file = match selection.to_ascii_lowercase().as_str() {
            "hide" => continue,
            "none" => None,
            "main_default" => {
                // Do not execute adjacent project files outside the user's
                // trusted FX directory, even when the model itself is open.
                let model = local(source)?;
                if !model.starts_with(root) {
                    None
                } else if let Some(emd) = Assignment::load(&model, root, slang)? {
                    for (path, slots) in emd.partition(&model, root, &actor.model.materials)? {
                        add(idx, path, slots)?;
                    }
                    continue;
                } else {
                    let candidate = model.with_extension("fx");
                    candidate.is_file().then(|| local(&candidate)).transpose()?
                }
            }
            _ => {
                let child = selection.replace('\\', "/");
                ensure!(
                    !child.is_empty() && Path::new(&child).is_relative() && !child.contains(':'),
                    "材質の参照先を確認してください"
                );
                Some(local(&path.with_file_name(child))?)
            }
        };
        if let Some(p) = &file {
            ensure!(
                p.starts_with(root)
                    && p.is_file()
                    && matches!(crate::project::extension(p).as_str(), "fx" | "fxsub"),
                "材質を同じ配布フォルダー内に置いてください"
            );
        }
        add(idx, file, Slots::All)?;
    }
    Ok(groups)
}

// screen.bmp can be supplied by the renderer without a disk file. Bind
// the current feed at draw time so camera and movie changes are respected.
struct MonitorBindings {
    uniform: bool,
    slots: Vec<u32>,
    images: Vec<(u32, g::TextureView, Option<g::Sampler>)>,
}
impl MonitorBindings {
    fn bind(
        &self,
        gpu: &Renderer,
        uniforms: &g::Buffer,
        program: &Program,
    ) -> Option<g::BindGroup> {
        let (device, feed) = gpu.fx_screen()?;
        let mut entries = Vec::with_capacity(1 + 2 * self.images.len());
        if self.uniform {
            entries.push(g::BindGroupEntry {
                binding: 0,
                resource: uniforms.as_entire_binding(),
            });
        }
        for (i, view, sampler) in &self.images {
            entries.push(g::BindGroupEntry {
                binding: *i,
                resource: g::BindingResource::TextureView(if self.slots.contains(i) {
                    feed
                } else {
                    view
                }),
            });
            if let Some(s) = sampler {
                entries.push(g::BindGroupEntry {
                    binding: *i + 1,
                    resource: g::BindingResource::Sampler(s),
                });
            }
        }
        Some(device.create_bind_group(&g::BindGroupDescriptor {
            label: Some("MATERIALTEXTURE screen"),
            layout: &program.pipeline.get_bind_group_layout(0),
            entries: &entries,
        }))
    }
}
struct Part {
    slot: usize,
    shadowed: Option<bool>,
    program: usize,
    index: std::ops::Range<u32>,
    group: Option<g::BindGroup>,
    monitor: Option<MonitorBindings>,
    reads_target: bool,
    uniforms: g::Buffer,
    layout: iteration::Layout,
    toon: [f32; 4],
}
struct Mesh {
    actor: usize,
    plans: [Schedule; 2],
    vertex: g::Buffer,
    index: g::Buffer,
    parts: Vec<Part>,
}
struct Program {
    role: Role,
    pipeline: g::RenderPipeline,
    surface: Surface,
    quad: Option<g::Buffer>,
    reference: u32,
    blend: g::Color,
}
/// Script state is evaluated in the same object and material scope as the
/// corresponding draw. A clear or skipped loop may have no Part of its own.
#[derive(Clone, Copy)]
struct Scope {
    actor: usize,
    slot: usize,
    role: Role,
    toon: [f32; 4],
}
// All drawing paths use the first matching rule, including an empty
// technique. Texture predicates apply only to the two object roles.
fn select(
    fx: &Effect,
    label: &str,
    slot: usize,
    material: &crate::model::Material,
    model_mesh: bool,
) -> Option<std::ops::Range<usize>> {
    let flags = [
        material.texture.is_some(),
        material.sphere.is_some(),
        model_mesh,
    ];
    fx.variants
        .iter()
        .find(|v| {
            (v.role == label || label == "object" && v.role.is_empty())
                && (v.subsets.is_empty() || v.subsets.iter().any(|r| r.contains(&slot)))
                && (!matches!(label, "object" | "object_ss")
                    || v.flags
                        .iter()
                        .zip(flags)
                        .all(|(a, b)| a.is_none_or(|v| v == b)))
        })
        .map(|v| v.range.clone())
        .or_else(|| fx.defaults.get(label).cloned())
}
impl Scope {
    fn constants(
        self,
        frame: &FrameData,
        model: &crate::model::Model,
        pose: &scene::Pose,
        model_mesh: bool,
        style: crate::render::SurfaceOptions,
    ) -> Vec<[f32; 4]> {
        let Self {
            slot, role, toon, ..
        } = self;
        let mut u = frame.to_vec();
        let m = pose.materials.get(slot).unwrap_or(&model.materials[slot]);
        u[21] = m.diffuse.to_array();
        u[21][3] *= pose.opacity;
        u[22] = m.ambient.extend(1.).to_array();
        u[23] = m.specular.extend(m.power).to_array();
        u[24] = m.edge_color.to_array();
        if model_mesh && matches!(role, Role::Edge | Role::Ground) {
            // Same reference point as the normal renderer. The fourth word
            // carries the angular scale until it becomes the all-edges flag.
            if let Some(origin) = pose.joints.get(1).filter(|p| p.is_finite())
                && frame[STROKE][3] > 0.
            {
                let eye = glam::Vec3::from_slice(&frame[1]);
                u[STROKE][0] = eye.distance(*origin) * frame[STROKE][3];
            }
        }
        u[STROKE][3] = 0.;
        if role == Role::Edge {
            if style.all_edges && (!m.edge || m.edge_color.w <= 0.) {
                u[24] = [0., 0., 0., 1.];
            }
            if let Some(rgb) = style.line_color {
                for (channel, shift) in [16, 8, 0].into_iter().enumerate() {
                    u[24][channel] = ((rgb >> shift) & 255) as f32 / 255.;
                }
            }
            u[24][3] *= pose.opacity;
            let width = if style.all_edges && (!m.edge || m.edge_size <= 0.) {
                1.
            } else {
                m.edge_size.max(0.)
            };
            u[STROKE][0] *= style.width * width;
            u[STROKE][2] = if style.fixed_width {
                style.width_px
            } else {
                0.
            };
            u[STROKE][3] = u8::from(style.all_edges) as f32;
        } else if role == Role::Ground {
            u[STROKE][0] *= style.width * m.edge_size.max(0.);
            u[GROUND][3] *= pose.opacity * m.edge_color.w.clamp(0., 1.);
        }
        if model_mesh {
            u[25] = m.tint.to_array();
            u[26] = m.tint_add.to_array();
            u[56] = m.sphere_tint.to_array();
            u[57] = m.sphere_tint_add.to_array();
            u[58] = m.toon_tint.to_array();
            u[59] = m.toon_tint_add.to_array();
        } else {
            // Accessories never use the model material morph deltas.
            for row in [25, 56, 58] {
                u[row] = [1.; 4];
            }
            for row in [26, 57, 59] {
                u[row] = [0.; 4];
            }
        }
        u[55] = toon;
        u[60] = [
            m.texture.is_some(),
            m.sphere.is_some(),
            model_mesh,
            m.sphere.is_some() && m.sphere_add,
        ]
        .map(|v| u8::from(v) as f32);
        u[FLAGS][0] = u8::from(m.sphere.is_some() && m.sphere_mode == 3) as f32;
        u[FLAGS][1] = u8::from(style.additive) as f32;
        u[FLAGS][2] = u8::from(m.receive_shadow && self_shadow(pose, frame)) as f32;
        u[61][..3].copy_from_slice(&[
            model.vertices.len() as f32,
            model.materials.len() as f32,
            slot as f32,
        ]);
        u
    }
}
// An X accessory's shadow switch is keyed independently of the camera.
// It controls selection of object vs object_ss, including omitted MMDPass.
pub(super) fn self_shadow(pose: &scene::Pose, frame: &FrameData) -> bool {
    frame[61][3] != 0. && (pose.x_transform.is_none() || pose.cast)
}

#[test]
fn mmd_accessory_shadow_key_selects_role_per_frame() {
    let mut data = [[0.; 4]; ROWS];
    let mut pose = scene::Pose { cast: false, ..Default::default() };
    data[61][3] = 1.;
    assert!(self_shadow(&pose, &data)); // model, independent of accessory keys
    pose.x_transform = Some((glam::Vec3::ZERO, glam::Quat::IDENTITY, 10.));
    for mode in [0., 1., 2.] {
        data[61][3] = mode;
        for cast in [false, true, false] {
            pose.cast = cast;
            assert_eq!(self_shadow(&pose, &data), cast && mode != 0.);
        }
    }
}

enum Command {
    Draw {
        program: usize,
        parts: Vec<(usize, usize)>,
    },
    Clear(Scope, Reset),
    Repeat(Scope, iteration::Repeat),
}
#[derive(Default)]
struct Schedule {
    commands: Vec<Command>,
    edge: Vec<Command>,
    ground: Vec<Command>,
}
impl Schedule {
    fn batch(&mut self, role: Role) -> &mut Vec<Command> {
        match role {
            Role::Edge => &mut self.edge,
            Role::Ground => &mut self.ground,
            _ => &mut self.commands,
        }
    }
    fn push(&mut self, role: Role, program: usize, m: usize, p: usize, quad: bool) {
        let dst = self.batch(role);
        if let Some(Command::Draw { program: id, parts }) = dst.last_mut()
            && *id == program
        {
            if !quad {
                parts.push((m, p))
            }
        } else {
            dst.push(Command::Draw {
                program,
                parts: vec![(m, p)],
            })
        }
    }
}
pub struct Geometry {
    cancel: Cancellation,
    meshes: Vec<Mesh>,
    programs: Vec<Program>,
    movies: animation::Resources,
    base: Option<Surface>,
    pub(super) clear_depth: effect::DepthValue,
    target: String,
    pub(super) clear: Option<effect::ColorValue>,
}

#[derive(Default)]
pub(super) struct Textures {
    cache: HashMap<(Option<PathBuf>, u32), (g::Texture, g::TextureView)>,
    shadows: HashMap<PathBuf, [u8; 4]>,
}
impl Textures {
    pub(super) fn image(
        &mut self,
        device: &g::Device,
        queue: &g::Queue,
        path: &Option<PathBuf>,
        levels: u32,
    ) -> Result<(g::Texture, g::TextureView)> {
        let key = (path.clone(), levels);
        if let Some(v) = self.cache.get(&key) {
            return Ok(v.clone());
        }
        let image = if let Some(p) = path {
            crate::export::read_rgba(
                p,
                device.limits().max_texture_dimension_2d,
                isize::MAX as u64,
            )
            .with_context(|| format!("材質画像の読み込み {}", p.display()))?
        } else {
            image::RgbaImage::from_pixel(1, 1, image::Rgba([255; 4]))
        };
        if let Some(p) = path {
            self.shadows
                .insert(p.clone(), image.get_pixel(0, image.height() - 1).0);
        }
        let max = 1 + image.width().max(image.height()).ilog2();
        let levels = if levels == 0 { max } else { levels.min(max) };
        let size = g::Extent3d {
            width: image.width(),
            height: image.height(),
            depth_or_array_layers: 1,
        };
        let tex = asset::allocate(device, &g::TextureDescriptor {
            label: None,
            size,
            mip_level_count: levels,
            sample_count: 1,
            dimension: g::TextureDimension::D2,
            format: g::TextureFormat::Rgba8Unorm,
            usage: g::TextureUsages::TEXTURE_BINDING | g::TextureUsages::COPY_DST,
            view_formats: &[],
        })?;
        let mut mip = image;
        for level in 0..levels {
            asset::upload(queue, &tex, level, [mip.width(), mip.height(), 1],
                &mip, device.limits().max_buffer_size)?;
            if level + 1 < levels {
                mip = image::imageops::thumbnail(
                    &mip,
                    (mip.width() / 2).max(1),
                    (mip.height() / 2).max(1),
                );
            }
        }
        let view = tex.create_view(&Default::default());
        self.cache.insert(key, (tex.clone(), view.clone()));
        Ok((tex, view))
    }
}
// Both the geometry and the producer of a previous-frame matrix must
// work in the same pixel convention, including during camera movement.
impl Geometry {
    // Only replay direct object draws. An effect that clears, reads the
    // monitor or updates another target must not mutate its history twice.
    pub(super) fn can_capture(&self, shadow: bool) -> bool {
        // Check only the selected role. A synthesized, inactive object_ss
        // pass may own a shadow target even for an unlit object.
        self.target.is_empty() && self.meshes.iter().all(|m| {
            let s = &m.plans[usize::from(shadow)];
            s.commands.iter().chain(&s.edge).chain(&s.ground).all(|c| match c {
                Command::Draw { program, parts } => self.programs[*program].surface.direct()
                    && parts.iter().all(|&(mesh, part)| {
                        let p = &self.meshes[mesh].parts[part];
                        !p.reads_target && p.monitor.is_none()
                    }),
                Command::Repeat(..) => true,
                Command::Clear(..) => false,
            })
        })
    }
    pub(super) fn samples_for(&self, name: &str) -> Option<u32> {
        if self.target == name {
            self.base.as_ref().map(|s| s.samples)
        } else {
            None
        }
    }
    pub fn new(
        device: &g::Device,
        queue: &g::Queue,
        compiler: &compiler::Slang,
        fx: &Effect,
        scene: &Scene,
        target: &g::Texture,
        name: &str,
        clear: [f32; 4],
        selected: &[Slots],
        targets: &HashMap<String, Target>,
        ramps: &crate::render::ToonSource,
    ) -> Result<Self> {
        Self::group(
            device,
            queue,
            compiler,
            &[(fx, selected)],
            scene,
            target,
            name,
            clear,
            1.,
            name != effect::SHADOW && !fx.overlay,
            None,
            targets,
            ramps,
        )
    }

    // Keep one depth attachment and the original per-actor draw order.
    pub fn group(
        device: &g::Device,
        queue: &g::Queue,
        compiler: &compiler::Slang,
        effects: &[(&Effect, &[Slots])],
        scene: &Scene,
        _target: &g::Texture,
        name: &str,
        clear: [f32; 4],
        clear_depth: f32,
        antialias: bool,
        single: Option<(usize, Surface)>,
        targets: &HashMap<String, Target>,
        ramps: &crate::render::ToonSource,
    ) -> Result<Self> {
        compiler.cancel.check()?;
        let single_pass = single.as_ref().map(|(i, _)| *i);
        let mut pool = Pool::new(device, targets, name, antialias);
        pool.connect(effects.iter().map(|(fx, _)| *fx));
        let base = if single.is_none() {
            Some(pool.base(effects[0].0)?)
        } else {
            None
        };
        let mut programs = Vec::new();
        let mut program_map = HashMap::new();
        let mut textures = Textures::default();
        let mut files = asset::Pool::default();
        let mut movies = animation::Resources::default();
        let mut meshes = Vec::new();
        let mut seen = vec![false; scene.actors.len()];
        for actor in scene
            .draw_order
            .iter()
            .copied()
            .chain(0..scene.actors.len())
        {
            if actor >= seen.len() || std::mem::replace(&mut seen[actor], true) {
                continue;
            }
            if !effects
                .iter()
                .any(|(_, filter)| !matches!(filter[actor], Slots::None))
            {
                continue;
            }
            let model = &scene.actors[actor].model;
            if model.indices.is_empty() {
                continue;
            }
            ensure!(
                model
                    .indices
                    .iter()
                    .all(|&x| (x as usize) < model.vertices.len())
                    && model.vertices.len() as u64 * 112 <= device.limits().max_buffer_size,
                "モデルの頂点を確認してください"
            );
            let vertex = asset::gpu_buffer(device, &g::BufferDescriptor {
                label: Some("MME vertices"),
                size: model.vertices.len() as u64 * 112,
                usage: g::BufferUsages::VERTEX | g::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })?;
            let index = asset::checked_gpu(device, "MME indices", || device.create_buffer_init(&g::util::BufferInitDescriptor {
                label: None,
                contents: bytemuck::cast_slice(&model.indices),
                usage: g::BufferUsages::INDEX,
            }))?;
            let mut plans: [Schedule; 2] = Default::default();
            let mut parts = Vec::new();
            let mut offset = 0u32;
            for (slot, material) in model.materials.iter().enumerate() {
                if material.count == 0 {
                    continue;
                }
                let end = offset
                    .checked_add(material.count)
                    .context("材質の範囲を確認してください")?;
                let Some((effect_id, &(fx, _))) = effects
                    .iter()
                    .enumerate()
                    .find(|(_, (_, filter))| filter[actor].contains(slot))
                else {
                    offset = end;
                    continue;
                };
                let (toon, fallback) = ramps.fx_ramp(material);
                let find = |label: &str| {
                    select(
                        fx,
                        label,
                        slot,
                        material,
                        scene.actors[actor].accessory.is_empty(),
                    )
                };
                let normal = find("object");
                let ss = find("object_ss");
                let mut variants = Vec::with_capacity(4);
                if let Some(id) = single_pass {
                    let k = fx
                        .steps
                        .iter()
                        .position(|s| s == &Step::Draw(id))
                        .context("Draw=Geometry")?;
                    variants.push((k..k + 1, None, Role::Object))
                } else if name == effect::SHADOW {
                    if let Some(plot) = find("zplot") {
                        variants.push((plot, None, Role::ZPlot))
                    }
                } else {
                    if let Some(a) = normal {
                        variants.push((a, material.receive_shadow.then_some(false), Role::Object));
                    }
                    if material.receive_shadow
                        && let Some(b) = ss
                    {
                        variants.push((b, Some(true), Role::Object));
                    }
                    for (label, role) in [("edge", Role::Edge), ("shadow", Role::Ground)] {
                        if let Some(v) = find(label) {
                            variants.push((v, None, role));
                        }
                    }
                }
                let color = if let Some(path) = &toon {
                    textures.image(device, queue, &toon, 1)?;
                    textures.shadows.get(path).copied().unwrap_or(fallback)
                } else {
                    fallback
                };
                for (range, shadowed, role) in variants {
                    let scope = Scope {
                        actor,
                        slot,
                        role,
                        toon: color.map(|x| x as f32 / 255.),
                    };
                    for step in &fx.steps[range] {
                        let active = |idx: usize| shadowed.is_none_or(|s| s == (idx == 1));
                        if let Step::Repeat(r) = step {
                            for (idx, plan) in plans.iter_mut().enumerate() {
                                if active(idx) {
                                    plan.batch(role).push(Command::Repeat(scope, *r));
                                }
                            }
                            continue;
                        }
                        let i = if let Step::Draw(id) = step {
                            *id
                        } else {
                            let clear = pool.reset(fx, step)?;
                            for (idx, plan) in plans.iter_mut().enumerate() {
                                if active(idx) {
                                    plan.batch(role).push(Command::Clear(scope, clear.clone()))
                                }
                            }
                            continue;
                        };
                        let key = (effect_id, i, material.double_sided);
                        if !program_map.contains_key(&key) {
                            let pass = &fx.passes[i];
                            let code = compiler.shader(i, fx, pass)?;
                            let id = programs.len();
                            let surface = if let Some((_, s)) = &single {
                                s.clone()
                            } else {
                                pass.validation("targets", pool.pass(fx, pass))?
                            };
                            let color = &targets[&surface.names[0]].tex;
                            let extra = surface.names[1..]
                                .iter()
                                .map(|name| &targets[name].tex)
                                .collect::<Vec<_>>();
                            let quad = if pass.mesh {
                                None
                            } else {
                                Some(attachments::quad(device, pass, color)?)
                            };
                            let pipeline = pass.validation(
                                "pipeline",
                                playback::pipeline(
                                    device,
                                    pass,
                                    color,
                                    &extra,
                                    code.clone(),
                                    None,
                                    if !pass.mesh {
                                        None
                                    } else {
                                        match pass.role {
                                            Role::Edge => Some(g::Face::Front),
                                            Role::Ground => None,
                                            _ => (!material.double_sided).then_some(g::Face::Back),
                                        }
                                    },
                                    &surface,
                                ),
                            )?;
                            programs.push(Program {
                                role,
                                pipeline,
                                surface,
                                quad,
                                reference: pass.reference,
                                blend: pass.blend_factor,
                            });
                            program_map.insert(key, (id, code));
                        }
                        let (program, code) = &program_map[&key];
                        let uniforms = fx.layout.buffer(device)?;
                        let mut entries = vec![];
                        if code.contains("@binding(0)") {
                            entries.push(g::BindGroupEntry {
                                binding: 0,
                                resource: uniforms.as_entire_binding(),
                            })
                        }
                        let mut images = Vec::new();
                        let mut screens = Vec::new();
                        let mut reads_target = false;
                        for (idx, s) in fx.samplers.iter().enumerate() {
                            let b = idx as u32 * 2 + 1;
                            if !code.contains(&format!("@binding({b})")) {
                                continue;
                            }
                            let view = if fx.animations.contains_key(&s.texture) {
                                movies.bind(device, compiler, fx, effect_id, &s.texture)?.1
                            } else if let Some(map) = fx.maps.get(&s.texture) {
                                files
                                    .load(device, queue, compiler, effect_id, &s.texture, map)?
                                    .1
                            } else if !fx.images.contains_key(&s.texture)
                                && let Some(src) = targets.get(&s.source(targets))
                            {
                                reads_target = true;
                                ensure!(
                                    s.load_only
                                        || !programs[*program].surface.names.contains(&s.texture),
                                    "材質の出力先を同時には参照できません"
                                );
                                src.sample.clone()
                            } else {
                                let path = match fx.images.get(&s.texture).map(String::as_str) {
                                    Some("MATERIALTEXTURE") => &material.texture,
                                    Some("MATERIALSPHEREMAP") => &material.sphere,
                                    Some("MATERIALTOONTEXTURE") => &toon,
                                    _ => bail!("未対応の材質テクスチャ {}", s.texture),
                                };
                                let path = if let Some(file) = path
                                    && fx
                                        .images
                                        .get(&s.texture)
                                        .is_some_and(|v| v == "MATERIALTEXTURE")
                                    && file
                                        .file_name()
                                        .is_some_and(|v| v.eq_ignore_ascii_case("screen.bmp"))
                                {
                                    screens.push(b);
                                    if file.is_file() { path } else { &None }
                                } else {
                                    path
                                };
                                textures
                                    .image(
                                        device,
                                        queue,
                                        path,
                                        fx.levels
                                            .get(&s.texture)
                                            .copied()
                                            .unwrap_or(if s.use_levels { 0 } else { 1 }),
                                    )?
                                    .1
                            };
                            let sampler = s.sampler(device);
                            images.push((b, view, sampler));
                        }
                        for (b, view, sampler) in &images {
                            entries.push(g::BindGroupEntry {
                                binding: *b,
                                resource: g::BindingResource::TextureView(view),
                            });
                            if code.contains(&format!("@binding({})", b + 1)) {
                                entries.push(g::BindGroupEntry {
                                    binding: b + 1,
                                    resource: g::BindingResource::Sampler(sampler),
                                });
                            }
                        }
                        let group = if entries.is_empty() {
                            None
                        } else {
                            device.push_error_scope(g::ErrorFilter::Validation);
                            let group = device.create_bind_group(&g::BindGroupDescriptor {
                                label: None,
                                layout: &programs[*program].pipeline.get_bind_group_layout(0),
                                entries: &entries,
                            });
                            fx.passes[i]
                                .validation("bindings", playback::check(device, "材質画像"))?;
                            Some(group)
                        };
                        let pass = &fx.passes[i];
                        for (idx, plan) in plans.iter_mut().enumerate() {
                            if active(idx) {
                                plan.push(role, *program, meshes.len(), parts.len(), !pass.mesh)
                            }
                        }
                        parts.push(Part {
                            slot,
                            shadowed,
                            program: *program,
                            index: offset..end,
                            uniforms,
                            layout: fx.layout,
                            reads_target,
                            toon: color.map(|x| x as f32 / 255.),
                            group,
                            monitor: (!screens.is_empty()).then(|| MonitorBindings {
                                uniform: code.contains("@binding(0)"),
                                slots: screens,
                                images: images
                                    .into_iter()
                                    .map(|(i, view, sampler)| {
                                        (
                                            i,
                                            view,
                                            code.contains(&format!("@binding({})", i + 1))
                                                .then_some(sampler),
                                        )
                                    })
                                    .collect(),
                            }),
                        });
                    }
                }
                offset = end;
            }
            ensure!(
                offset as usize == model.indices.len(),
                "材質の面数を確認してください"
            );
            meshes.push(Mesh {
                actor,
                plans,
                vertex,
                index,
                parts,
            });
        }
        ensure!(!meshes.is_empty(), "材質を描画できるモデルがありません");
        Ok(Self {
            cancel: compiler.cancel.clone(),
            meshes,
            programs,
            base,
            clear_depth: effect::DepthValue::Literal(clear_depth),
            movies,
            target: name.to_owned(),
            clear: Some(effect::ColorValue::Literal(clear)),
        })
    }
    pub fn render(
        &self,
        queue: &g::Queue,
        encoder: &mut g::CommandEncoder,
        targets: &HashMap<String, Target>,
        scene: &Scene,
        poses: &[scene::Pose],
        data: &FrameData,
        surface: Option<&g::TextureView>,
        controls: &[(usize, Control)],
        gpu: &Renderer,
        enclosing: Option<&iteration::Cursor>,
    ) -> Result<()> {
        self.movies.update(queue, data)?;
        if let Some(base) = &self.base
            && surface.is_none()
        {
            drop(base.begin(
                encoder,
                targets,
                None,
                self.clear.map(|c| c.value(data)),
                Some(self.clear_depth.value(data)),
            ));
        }
        let object = |actor: usize| {
            let pose = &poses[actor];
            let mut frame = data.to_vec();
            let viewport = &targets[&self.target].tex;
            frame[0][0] = viewport.width() as f32;
            frame[0][1] = viewport.height() as f32;
            for (start, control) in controls {
                let which = if control.current {
                    actor
                } else if let Some(i) = super::control_target(scene, &control.file, Some(actor)) {
                    i
                } else {
                    continue;
                };
                control.actor(
                    &scene.actors[which],
                    &poses[which],
                    frame[0][2] * 30.,
                    &mut frame[*start..*start + 4],
                );
            }
            super::set_world(&mut frame, pose.x_transform);
            let luma = (gpu.style.ground_brightness * 0.5).clamp(0., 1.);
            frame[GROUND] = [luma, luma, luma, gpu.style.ground_opacity.clamp(0., 1.)];
            frame
        };
        let subset = |frame: &FrameData, scope: Scope| {
            let actor = &scene.actors[scope.actor];
            let (style, _) = gpu.fx_surface(scope.actor).unwrap_or_default();
            scope.constants(
                frame,
                &actor.model,
                &poses[scope.actor],
                actor.accessory.is_empty(),
                style,
            )
        };
        let script_frame = |scope: Scope| subset(&object(scope.actor), scope);
        for mesh in &self.meshes {
            let model = &scene.actors[mesh.actor].model;
            let pose = &poses[mesh.actor];
            if pose.opacity <= 0. {
                continue;
            }
            ensure!(
                pose.x_transform.is_some()
                    || (model.vertices.len() == pose.positions.len()
                        && model.vertices.len() == pose.normals.len()),
                "変形後の頂点数が一致しません"
            );
            let vertices = model
                .vertices
                .iter()
                .enumerate()
                .map(|(i, v)| {
                    let (p, n) = if pose.x_transform.is_some() {
                        (v.pos, v.normal)
                    } else {
                        (pose.positions[i], pose.normals[i])
                    };
                    let uv = pose.uvs.get(i).copied().unwrap_or(v.uv);
                    let mut row = [0.; 28];
                    row[..12].copy_from_slice(&[
                        p.x,
                        p.y,
                        p.z,
                        1.,
                        uv.x,
                        uv.y,
                        0.,
                        1.,
                        n.x,
                        n.y,
                        n.z,
                        v.edge_scale,
                    ]);
                    if let Some(extra) = pose.uv_channels.get(i).or_else(|| model.extra_uvs.get(i))
                    {
                        for (dst, src) in row[12..].chunks_exact_mut(4).zip(extra) {
                            dst.copy_from_slice(&src.to_array())
                        }
                    }
                    row
                })
                .collect::<Vec<_>>();
            queue.write_buffer(&mesh.vertex, 0, bytemuck::cast_slice(&vertices));
            let frame = object(mesh.actor);
            let receive = self_shadow(pose, data);
            for part in &mesh.parts {
                // Match the selected schedule before looking up attachments.
                // An inactive technique may write a private render target
                // which is intentionally absent from a stage screen capture.
                if part.shadowed.is_some_and(|s| s != receive) {
                    continue;
                }
                let prog = &self.programs[part.program];
                let tex = &targets.get(&prog.surface.names[0])
                    .context("MME の描画先が見つかりません")?.tex;
                let mut u = subset(
                    &frame,
                    Scope {
                        actor: mesh.actor,
                        slot: part.slot,
                        role: prog.role,
                        toon: part.toon,
                    },
                );
                if prog.quad.is_none() {
                    u[RASTER] = [1. / tex.width() as f32, -1. / tex.height() as f32, 0., 0.];
                }
                let constants = bytemuck::cast_slice(&u[..part.layout.rows]);
                if surface.is_some() && gpu.has_screen() {
                    // Queue writes precede the entire submission. Record each
                    // camera's constants next to its draws instead.
                    use g::util::DeviceExt;
                    let src = gpu.fx_context().0.create_buffer_init(&g::util::BufferInitDescriptor {
                        label: Some("MME capture constants"),
                        contents: constants,
                        usage: g::BufferUsages::COPY_SRC,
                    });
                    encoder.copy_buffer_to_buffer(&src, 0, &part.uniforms, 0, src.size());
                } else {
                    queue.write_buffer(&part.uniforms, 0, constants);
                }
            }
        }
        let plans = || self.meshes.iter().filter_map(|mesh| {
            let pose = &poses[mesh.actor];
            let receive = self_shadow(pose, data);
            (self.target != effect::SHADOW || receive)
                .then_some(&mesh.plans[usize::from(receive)])
        });
        // Adjacent subsets in the same technique must keep a single
        // render pass even when a loop controls visibility. Reopening a
        // multisampled surface between subsets can quantize interpolants
        // on tile-based GPUs. A repeated subset starts a fresh batch before
        // its loop counters are overwritten.
        let flush = |id: usize,
                     batch: &mut Vec<(usize, usize)>,
                     encoder: &mut g::CommandEncoder| {
            let program = &self.programs[id];
            let parts = batch.as_slice();
            let mut rp = program.surface.begin(encoder, targets, surface, None, None);
            rp.set_pipeline(&program.pipeline);
            rp.set_stencil_reference(program.reference & program.surface.layout.stencil);
            rp.set_blend_constant(program.blend);
            let mut last = None;
            for &(index, part) in parts {
                let mesh = &self.meshes[index];
                let pose = &poses[mesh.actor];
                if pose.opacity <= 0. {
                    continue;
                }
                let part = &mesh.parts[part];
                let m = pose
                    .materials
                    .get(part.slot)
                    .unwrap_or(&scene.actors[mesh.actor].model.materials[part.slot]);
                if self.target == effect::SHADOW
                    && (data[61][3] == 0. || !m.casts_mmd_shadow(pose.x_transform.is_some()))
                {
                    continue;
                }
                if program.role == Role::Edge {
                    let (s, _) = gpu.fx_surface(mesh.actor).unwrap_or_default();
                    if !s.edges
                        || pose.x_transform.is_some()
                        || m.diffuse.w <= 0.
                        || !s.all_edges && (!m.edge || m.edge_color.w <= 0. || m.edge_size <= 0.)
                        || (if s.fixed_width { s.width_px } else { s.width }) <= 0.
                    {
                        continue;
                    }
                }
                if program.role == Role::Ground
                    && (!m.cast_ground
                        || m.edge_color.w <= 0.
                        || !gpu.fx_surface(mesh.actor).is_some_and(|s| s.1))
                {
                    continue;
                }
                let dynamic = part
                    .monitor
                    .as_ref()
                    .and_then(|m| m.bind(gpu, &part.uniforms, program));
                if let Some(group) = dynamic.as_ref().or(part.group.as_ref()) {
                    rp.set_bind_group(0, group, &[]);
                }
                if let Some(quad) = &program.quad {
                    rp.set_vertex_buffer(0, quad.slice(..));
                    rp.draw(0..4, 0..1);
                } else {
                    if last != Some(index) {
                        rp.set_vertex_buffer(0, mesh.vertex.slice(..));
                        rp.set_index_buffer(mesh.index.slice(..), g::IndexFormat::Uint32);
                        last = Some(index)
                    }
                    rp.draw_indexed(part.index.clone(), 0, 0..1);
                }
            }
            drop(rp);
            program.surface.finish(encoder, targets);
            batch.clear();
        };
        let draw = |commands: &[Command], encoder: &mut g::CommandEncoder| -> Result<()> {
            let mut pending = None;
            let mut batch = Vec::<(usize, usize)>::new();
            let mut cursor = iteration::Cursor::watching(&self.cancel);
            while let Some(i) = cursor.next(commands.len(), data, |i| {
                if let Command::Repeat(scope, r) = commands[i] {
                    Some(r.resolve(&script_frame(scope)))
                } else {
                    None
                }
            })? {
                let (id, parts) = match &commands[i] {
                    Command::Repeat(..) => unreachable!(),
                    Command::Clear(scope, reset) => {
                        if let Some(id) = pending.take() {
                            flush(id, &mut batch, encoder);
                        }
                        if poses[scope.actor].opacity > 0. {
                            reset.run(encoder, targets, surface, &script_frame(*scope))
                        }
                        continue;
                    }
                    Command::Draw { program, parts } => (*program, parts),
                };
                let program = &self.programs[id];
                if let Some(prev) = pending
                    && (prev != id || program.quad.is_some() || batch.last() >= parts.first())
                {
                    flush(prev, &mut batch, encoder);
                }
                pending = Some(id);
                batch.extend_from_slice(parts);
                let indices = enclosing.unwrap_or(&cursor);
                if indices.active() {
                    for &(mesh, part) in parts {
                        let part = &self.meshes[mesh].parts[part];
                        indices.write(&gpu.fx_context().0, encoder, &part.uniforms, part.layout);
                    }
                }
            }
            if let Some(id) = pending {
                flush(id, &mut batch, encoder);
            }
            Ok(())
        };
        for plan in plans() {
            draw(&plan.commands, encoder)?;
        }
        if gpu.style.shadows != crate::render::Shadows::Off
            && gpu.style.ground_opacity > 0.
            && (gpu.style.ground || gpu.style.shadows == crate::render::Shadows::Floor)
        {
            for plan in plans() {
                draw(&plan.ground, encoder)?;
            }
        }
        if gpu.style.edges {
            for plan in plans() {
                draw(&plan.edge, encoder)?;
            }
        }
        if let Some(base) = &self.base {
            base.finish(encoder, targets)
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "material_tests.rs"]
mod material_tests;
