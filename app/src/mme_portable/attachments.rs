//! A color target can be rebound without losing the contents of its depth
//! surface. The two are independent in D3D9, even across separate passes.
use super::{
    effect::{Effect, Pass, Step},
    playback::Target,
    *,
};
use std::collections::HashSet;
use wgpu as g;

type Images = HashMap<String, Target>;

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
struct Key {
    colors: Vec<String>,
    z: Option<String>,
}

#[derive(Clone)]
struct Plane {
    view: g::TextureView,
    resolve: Option<crate::render::FxResolve>,
}

#[derive(Clone)]
pub(super) struct Surface {
    pub names: Vec<String>,
    pub has_alpha: Vec<bool>,
    pub samples: u32,
    pub depth_format: g::TextureFormat,
    pub layout: channels::Depth,
    pub(super) depth: Option<g::TextureView>,
    pub(super) shared: bool,
    use_overlay: bool,
    multi: Vec<Plane>,
}
impl Surface {
    pub fn direct(&self) -> bool {
        self.samples == 1
            && self.names.len() == 1
            && self.names[0].is_empty()
            && (self.use_overlay || self.depth.is_none())
    }
    pub fn screen_depth(&self) -> bool {
        self.use_overlay
    }
    pub fn has_depth(&self) -> bool {
        self.depth.is_some()
    }
    pub fn begin<'a>(
        &self,
        enc: &'a mut PassEncoder<'_>,
        images: &Images,
        overlay: Option<&g::TextureView>,
        color: Option<[f32; 4]>,
        z: Option<f32>,
    ) -> g::RenderPass<'a> {
        let clear = color.map(|v| {
            let [r, g, b, a] = v.map(f64::from);
            g::Color { r, g, b, a }
        });
        let colors = self
            .names
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let view = &images[name].view;
                let plane = self.multi.get(i);
                Some(g::RenderPassColorAttachment {
                    view: plane.map_or(view, |p| &p.view),
                    resolve_target: plane.filter(|p| p.resolve.is_none()).map(|_| view),
                    ops: g::Operations {
                        load: clear.map_or(g::LoadOp::Load, g::LoadOp::Clear),
                        store: g::StoreOp::Store,
                    },
                })
            })
            .collect::<Vec<_>>();
        let depth = self
            .depth
            .as_ref()
            .map(|view| g::RenderPassDepthStencilAttachment {
                view: if self.use_overlay {
                    overlay.unwrap_or(view)
                } else {
                    view
                },
                depth_ops: self.depth_format.has_depth_aspect().then(|| g::Operations {
                    load: z.map_or(g::LoadOp::Load, |v| g::LoadOp::Clear(self.layout.clear(v))),
                    store: g::StoreOp::Store,
                }),
                stencil_ops: self
                    .depth_format
                    .has_stencil_aspect()
                    .then_some(g::Operations {
                        load: if z.is_some() {
                            g::LoadOp::Clear(0)
                        } else {
                            g::LoadOp::Load
                        },
                        store: g::StoreOp::Store,
                    }),
            });
        enc.next_pass().begin_render_pass(&g::RenderPassDescriptor {
            color_attachments: &colors,
            depth_stencil_attachment: depth,
            ..Default::default()
        })
    }
    pub fn finish(&self, enc: &mut PassEncoder<'_>, images: &Images) {
        for (i, name) in self.names.iter().enumerate() {
            if let Some(resolve) = self.multi.get(i).and_then(|p| p.resolve.as_ref()) {
                resolve.encode(enc.next_pass(), &images[name].view);
            }
            images[name].update(enc)
        }
    }
}

#[derive(Clone)]
pub(super) enum Reset {
    Color(Surface, effect::ColorValue),
    Depth(Surface, effect::DepthValue),
}
impl Reset {
    pub fn screen(&self) -> bool {
        match self {
            Self::Color(s, _) => s.names.iter().any(String::is_empty),
            Self::Depth(s, _) => s.screen_depth(),
        }
    }
    pub fn run(
        &self,
        enc: &mut PassEncoder<'_>,
        images: &Images,
        overlay: Option<&g::TextureView>,
        data: &FrameData,
    ) {
        match self {
            Self::Color(s, c) => {
                drop(s.begin(enc, images, None, Some(c.value(data)), None));
                s.finish(enc, images);
            }
            Self::Depth(s, z) => drop(s.begin(enc, images, overlay, None, Some(z.value(data)))),
        }
    }
}

// Pools for different programs have independent private depth surfaces.
// Matching shared declarations use a single surface per sample count.
pub(super) type DepthViews = std::sync::Arc<std::sync::Mutex<HashMap<u32, g::TextureView>>>;

pub(super) struct Pool<'a> {
    device: &'a g::Device,
    images: &'a Images,
    base: &'a str,
    msaa: HashSet<String>,
    msaa_depth: HashSet<String>,
    planes: HashMap<String, Plane>,
    depth: HashMap<(String, u32, u32, u32), g::TextureView>,
    views: HashMap<Key, Surface>,
}

impl<'a> Pool<'a> {
    pub fn new(device: &'a g::Device, images: &'a Images, base: &'a str, aa: bool) -> Self {
        let mut msaa = HashSet::new();
        if aa && Self::can_resolve(device, &images[base].tex) {
            msaa.insert(base.to_owned());
        }
        Self {
            device,
            images,
            base,
            msaa,
            msaa_depth: HashSet::new(),
            planes: HashMap::new(),
            depth: HashMap::new(),
            views: HashMap::new(),
        }
    }
    fn can_resolve(device: &g::Device, target: &g::Texture) -> bool {
        target
            .format()
            .guaranteed_format_features(device.features())
            .flags
            .contains(
                g::TextureFormatFeatureFlags::MULTISAMPLE_X4
                    | g::TextureFormatFeatureFlags::MULTISAMPLE_RESOLVE,
            )
    }
    /// All color attachments of a pass have the same sample count. Track the
    /// transitive set, including clears and later rebindings of an auxiliary
    /// output. A separate depth-only clear must target the same samples.
    pub fn connect<'b>(&mut self, effects: impl Iterator<Item = &'b Effect>) {
        if self.msaa.is_empty() {
            return;
        }
        let mut groups = Vec::new();
        let mut depths = Vec::new();
        for fx in effects {
            for p in &fx.passes {
                let main = self.name(&p.target);
                if p.depth_enabled() && !p.depth.is_empty() {
                    depths.push((main.clone(), p.depth.clone()));
                }
                if !p.extra.is_empty() {
                    let mut group = vec![main];
                    group.extend(p.extra.iter().map(|s| self.name(s)));
                    groups.push(group);
                }
            }
            for step in &fx.steps {
                if let Step::Color(names, _) = step
                    && names.len() > 1
                {
                    groups.push(names.iter().map(|s| self.name(s)).collect());
                }
            }
        }
        let mut neighbors: HashMap<String, Vec<String>> = HashMap::new();
        for g in groups {
            for key in &g[1..] {
                neighbors.entry(g[0].clone()).or_default().push(key.clone());
                neighbors.entry(key.clone()).or_default().push(g[0].clone());
            }
        }
        let mut pending = vec![self.base.to_owned()];
        while let Some(item) = pending.pop() {
            if let Some(others) = neighbors.remove(&item) {
                for other in others {
                    if self.msaa.insert(other.clone()) {
                        pending.push(other);
                    }
                }
            }
        }
        for (color, depth) in depths {
            if self.msaa.contains(&color) {
                self.msaa_depth.insert(depth);
            }
        }
    }

    fn plane(&mut self, name: &str) -> Result<Plane> {
        if let Some(p) = self.planes.get(name) {
            return Ok(p.clone());
        }
        let target = &self
            .images
            .get(name)
            .with_context(|| format!("描画先がありません {name}"))?
            .tex;
        ensure!(
            Self::can_resolve(self.device, target),
            "4サンプルの同時出力に対応していない形式です {name}"
        );
        let view = asset::allocate(
            self.device,
            &g::TextureDescriptor {
                label: Some("MME MSAA"),
                size: target.size(),
                mip_level_count: 1,
                sample_count: 4,
                dimension: g::TextureDimension::D2,
                format: target.format(),
                usage: g::TextureUsages::RENDER_ATTACHMENT | g::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            },
        )?
        .create_view(&Default::default());
        let resolve = (target.format() == g::TextureFormat::Bgra8Unorm)
            .then(|| crate::render::FxResolve::new(self.device, &view));
        let plane = Plane { view, resolve };
        self.planes.insert(name.to_owned(), plane.clone());
        Ok(plane)
    }
    fn name(&self, s: &str) -> String {
        if s.is_empty() {
            self.base.to_owned()
        } else {
            s.to_owned()
        }
    }
    fn make(&mut self, fx: &Effect, key: Key) -> Result<Surface> {
        if let Some(s) = self.views.get(&key) {
            return Ok(s.clone());
        }
        let base = self.base;
        let name = key.colors.first().map_or(base, String::as_str);
        let target = self
            .images
            .get(name)
            .with_context(|| format!("描画先がありません {name}"))?;
        let size = (target.tex.width(), target.tex.height());
        let main = name == self.base;
        let sampled = if key.colors.is_empty()
            && let Some(z) = &key.z
            && !z.is_empty()
        {
            self.msaa_depth.contains(z)
        } else {
            self.msaa.contains(name)
        };
        let samples = if sampled { 4 } else { 1 };
        let mut multi = Vec::new();
        if sampled {
            for item in &key.colors {
                multi.push(self.plane(item)?);
            }
        }
        let mut use_overlay = false;
        let mut layout = channels::Depth::DEFAULT;
        let mut depth_format = layout.gpu(self.device);
        let depth = if let Some(z) = &key.z {
            let mut dims = size;
            if !z.is_empty() {
                let &(w, h, format) = fx
                    .depths
                    .get(z)
                    .with_context(|| format!("深度の出力先がありません {z}"))?;
                let (w, h) = fx.physical_depth(w, h);
                ensure!(
                    key.colors.is_empty() || size == (w, h),
                    "色と深度の画像サイズが異なります {name}, {z}"
                );
                dims = (w, h);
                layout = format;
                depth_format = layout.gpu(self.device);
            } else {
                use_overlay = main
            }
            let (w, h) = dims;
            let id = (z.clone(), w, h, samples);
            if !self.depth.contains_key(&id) {
                let allocate = || -> Result<g::TextureView> {
                    Ok(asset::allocate(
                        self.device,
                        &g::TextureDescriptor {
                            label: Some(z),
                            size: g::Extent3d {
                                width: w,
                                height: h,
                                depth_or_array_layers: 1,
                            },
                            mip_level_count: 1,
                            sample_count: samples,
                            dimension: g::TextureDimension::D2,
                            format: depth_format,
                            usage: g::TextureUsages::RENDER_ATTACHMENT,
                            view_formats: &[],
                        },
                    )?
                    .create_view(&Default::default()))
                };
                let view = if let Some(share) = fx.shared_depths.get(z) {
                    let mut views = share.lock().map_err(|_| anyhow::anyhow!("shared depth"))?;
                    if let Some(view) = views.get(&samples) {
                        view.clone()
                    } else {
                        let view = allocate()?;
                        views.insert(samples, view.clone());
                        view
                    }
                } else {
                    allocate()?
                };
                self.depth.insert(id.clone(), view);
            }
            Some(self.depth[&id].clone())
        } else {
            None
        };
        let s = Surface {
            shared: key.colors.iter().any(|c| fx.shared.contains(c))
                || key.z.as_ref().is_some_and(|z| fx.shared_depths.contains_key(z)),
            names: key.colors.clone(),
            has_alpha: key
                .colors
                .iter()
                .map(|c| self.images[c].color.has_alpha())
                .collect(),
            samples,
            depth_format,
            layout,
            depth,
            use_overlay,
            multi,
        };
        self.views.insert(key, s.clone());
        Ok(s)
    }
    pub fn base(&mut self, fx: &Effect) -> Result<Surface> {
        self.make(
            fx,
            Key {
                colors: vec![self.base.to_owned()],
                z: Some(String::new()),
            },
        )
    }
    pub fn pass(&mut self, fx: &Effect, pass: &Pass) -> Result<Surface> {
        let mut colors = vec![self.name(&pass.target)];
        colors.extend(pass.extra.iter().map(|s| self.name(s)));
        for (i, name) in colors.iter().enumerate() {
            ensure!(
                self.images.contains_key(name) && !colors[..i].contains(name),
                "描画先が重複または未定義です {name}"
            );
        }
        self.make(
            fx,
            Key {
                colors,
                z: pass.depth_enabled().then(|| pass.depth.clone()),
            },
        )
    }
    pub fn reset(&mut self, fx: &Effect, step: &Step) -> Result<Reset> {
        Ok(match step {
            Step::Color(names, v) => {
                let colors = names.iter().map(|s| self.name(s)).collect();
                Reset::Color(self.make(fx, Key { colors, z: None })?, *v)
            }
            Step::Depth(name, v) => Reset::Depth(
                self.make(
                    fx,
                    Key {
                        colors: vec![],
                        z: Some(name.clone()),
                    },
                )?,
                *v,
            ),
            _ => bail!("クリア命令を確認してください"),
        })
    }
}
type Quad = [[[f32; 4]; 7]; 4];
pub(super) fn draw_quad(rp: &mut g::RenderPass<'_>, verts: &g::Buffer) {
    let bytes = std::mem::size_of::<Quad>() as u64;
    for page in 0..verts.size() / bytes {
        rp.set_vertex_buffer(0, verts.slice(page * bytes..(page + 1) * bytes));
        rp.draw(0..4, 0..1);
    }
}

pub(super) fn quad(
    device: &g::Device,
    fx: &Effect,
    pass: &Pass,
    target: &g::Texture,
) -> Result<g::Buffer> {
    use g::util::DeviceExt;
    // D3D9's UV origin is the first pixel's center, not the viewport edge.
    let (dx, dy) = (0.5 / target.width() as f32, 0.5 / target.height() as f32);
    // Draw=Buffer can share a vertex entry with Draw=Geometry. The normal
    // on the MME quad is (0,0,0,1) and extra UV streams are zero.
    let layout = fx.pages.get(&pass.target);
    ensure!(
        pass.extra.iter().all(|n| fx.pages.get(n) == layout),
        "同時に書き込む描画先の分割方法が異なります"
    );
    let quad = |page| {
        [[0., 0.], [1., 0.], [0., 1.], [1., 1.]].map(|[u, v]| {
            let ([u, v], [tx, ty]) =
                layout.map_or(([u, v], [u - dx, v - dy]), |p| p.corner(page, [u, v]));
            let mut row = [[0.0_f32; 4]; 7];
            row[0] = [2. * u - 1., 1. - 2. * v, 0., 1.];
            row[1] = [tx, ty, 0., 1.];
            row[2][3] = 1.;
            row
        })
    };
    let primary = quad(0);
    let tiled;
    let vertices = if let Some(p) = layout {
        tiled = (0..p.count).map(quad).collect::<Vec<_>>();
        bytemuck::cast_slice(tiled.as_slice())
    } else {
        bytemuck::cast_slice(&primary)
    };
    Ok(device.create_buffer_init(&g::util::BufferInitDescriptor {
        label: Some(&pass.name),
        contents: vertices,
        usage: g::BufferUsages::VERTEX,
    }))
}
