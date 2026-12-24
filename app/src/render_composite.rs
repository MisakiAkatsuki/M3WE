//! A camera-space, GPU-only adjustment stack. Sources, blur scratch, and the
//! object matte are independent of the final output so a wipe is preview-only.
use super::*;
use crate::compositing::{Compare, Kind, Mode, SCENE, Stack, Layer, Title};
use present::Backdrop;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Default)]
pub(crate) struct State {
    pub frame: f32,
    pub stack: Arc<Stack>,
    pub draft: Option<Arc<Stack>>,
    pub compare: Compare,
    pub picker: bool,
    pub analyze: bool,
    histogram: OnceLock<gpu::ComputePipeline>,
    pub work: bool,
    pub canvas: [f32;2],
    pub output_height: f32,
    pub alternate: Option<(Camera,f32)>,
    pub monitor_alternate: Option<(Camera,f32)>,
    titles: std::sync::Mutex<std::collections::VecDeque<Stamp>>,
    monitor: bool,
    gate: [f32; 2],
    background: Option<[f32; 4]>,
    plate: [[f32; 4]; 3],
    capture_plate: [[f32; 4]; 3],
    images: [Option<Backdrop>; 2],
    kernel: OnceLock<Kernel>,
    depth_filter: OnceLock<Kernel>,
    id_pipeline: OnceLock<maps::Pipelines>,
    mask_resolve: OnceLock<MaskResolve>,
}
struct Stamp {
    layout:crate::title::Layout,
    texture:gpu::TextureView,
    scale:f32,
    anchor:[f32;2],
    bytes:usize,
}
const MASK: gpu::TextureFormat = gpu::TextureFormat::Rgba8Unorm;
// Near the focal plane the contribution can be much smaller than one byte.
// Preserve the ratio between weighted RGB and alpha until the final pass.
const WEIGHTED: gpu::TextureFormat = gpu::TextureFormat::Rgba16Float;
struct IdMap {
    texture: gpu::Texture,
    view: gpu::TextureView,
    depth: gpu::TextureView,
}

struct MaskResolve {
    draw: maps::Pipelines,
    resolve: gpu::RenderPipeline,
}
impl MaskResolve {
    fn new(src: &PipelineSource) -> Self {
        // The renderer's only multisampled mode is 4x. The shader reads
        // all four IDs individually, so a format change cannot silently
        // turn a boundary between objects into a third ID.
        const { assert!(SAMPLES == 4); }
        let shader = src.device.create_shader_module(gpu::include_wgsl!("composite.wgsl"));
        let resolve = src.device.create_render_pipeline(&gpu::RenderPipelineDescriptor {
            label: Some("Actor coverage resolve"),
            layout: None,
            vertex: gpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(gpu::FragmentState {
                module: &shader,
                entry_point: Some("resolve_ids"),
                targets: &[Some(MASK.into())],
                compilation_options: Default::default(),
            }),
            primitive: Default::default(),
            depth_stencil: Some(gpu::DepthStencilState {
                format: gpu::TextureFormat::Depth32Float,
                depth_write_enabled: true,
                depth_compare: gpu::CompareFunction::Always,
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            multiview: None,
            cache: None,
        });
        Self { draw: maps::pipelines(src, COLOR, SAMPLES), resolve }
    }

    fn encode(&self, d: &gpu::Device, enc: &mut gpu::CommandEncoder, msaa: &MultisampleViews, ids: &IdMap) {
        let sources = d.create_bind_group(&gpu::BindGroupDescriptor {
            label: Some("Actor samples"),
            layout: &self.resolve.get_bind_group_layout(0),
            entries: &[
                gpu::BindGroupEntry { binding: 8, resource: gpu::BindingResource::TextureView(&msaa.color) },
                gpu::BindGroupEntry { binding: 9, resource: gpu::BindingResource::TextureView(&msaa.depth) },
            ],
        });
        let mut pass = enc.begin_render_pass(&gpu::RenderPassDescriptor {
            label: Some("Resolve actor coverage and depth"),
            color_attachments: &[Some(gpu::RenderPassColorAttachment {
                view: &ids.view,
                resolve_target: None,
                ops: gpu::Operations { load: gpu::LoadOp::Clear(gpu::Color::TRANSPARENT), store: gpu::StoreOp::Store },
            })],
            depth_stencil_attachment: Some(gpu::RenderPassDepthStencilAttachment {
                view: &ids.depth,
                depth_ops: Some(gpu::Operations { load: gpu::LoadOp::Clear(1.), store: gpu::StoreOp::Store }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        pass.set_pipeline(&self.resolve);
        pass.set_bind_group(0, &sources, &[]);
        pass.draw(0..3, 0..1);
    }
}

pub(super) struct Targets {
    last: AtomicUsize,
    colors: [OnceLock<gpu::TextureView>; 3],
    blur: OnceLock<gpu::TextureView>,
    weighted: OnceLock<[gpu::TextureView; 2]>,
    near_focus: OnceLock<[gpu::TextureView; 2]>,
    branch: OnceLock<gpu::TextureView>,
    camera: OnceLock<gpu::TextureView>,
    mask: OnceLock<IdMap>,
}
impl Targets {
    fn empty() -> Self {
        Self {
            last: AtomicUsize::new(3),
            colors: Default::default(),
            blur: OnceLock::new(),
            weighted: OnceLock::new(),
            near_focus: OnceLock::new(),
            branch: OnceLock::new(),
            camera: OnceLock::new(),
            mask: OnceLock::new(),
        }
    }
    fn color<'a>(&'a self, r: &Renderer, out: &'a Output, i: usize) -> &'a gpu::TextureView {
        if i == 3 {
            return &out.target.resolved_view;
        }
        let slot = match i { 4=>&self.blur, 5=>&self.branch, 6=>&self.camera, _=>&self.colors[i] };
        slot.get_or_init(|| {
            texture(
                &r.device,
                "Adjustment",
                out.extent,
                COLOR,
                1,
                gpu::TextureUsages::TEXTURE_BINDING | gpu::TextureUsages::RENDER_ATTACHMENT,
            )
            .create_view(&Default::default())
        })
    }
    fn weighted(&self, r: &Renderer, out: &Output) -> &[gpu::TextureView; 2] {
        self.weighted.get_or_init(|| {
            ["Weighted scene", "Horizontal depth blur"].map(|label| {
                texture(
                    &r.device, label, out.extent, WEIGHTED, 1,
                    gpu::TextureUsages::TEXTURE_BINDING | gpu::TextureUsages::RENDER_ATTACHMENT,
                ).create_view(&Default::default())
            })
        })
    }
    // Only whole-scene depth blur needs the near-side footprint. Two
    // half-size maps are shared by every layer, including dissolves.
    fn near_focus(&self, r: &Renderer, out: &Output) -> &[gpu::TextureView; 2] {
        self.near_focus.get_or_init(|| {
            let size = gpu::Extent3d {
                width: out.extent.width.div_ceil(2),
                height: out.extent.height.div_ceil(2),
                depth_or_array_layers: 1,
            };
            ["Near blur footprint", "Horizontal near blur"].map(|label| {
                texture(
                    &r.device, label, size, COLOR, 1,
                    gpu::TextureUsages::TEXTURE_BINDING | gpu::TextureUsages::RENDER_ATTACHMENT,
                ).create_view(&Default::default())
            })
        })
    }
    fn mask(&self, r: &Renderer, out: &Output) -> &IdMap {
        self.mask.get_or_init(|| {
            let image = texture(
                &r.device,
                "Visible actor IDs",
                out.extent,
                MASK,
                1,
                gpu::TextureUsages::RENDER_ATTACHMENT
                    | gpu::TextureUsages::TEXTURE_BINDING
                    | gpu::TextureUsages::COPY_SRC,
            );
            let depth = texture(
                &r.device,
                "Actor depth",
                out.extent,
                gpu::TextureFormat::Depth32Float,
                1,
                gpu::TextureUsages::RENDER_ATTACHMENT | gpu::TextureUsages::TEXTURE_BINDING,
            );
            IdMap {
                view: image.create_view(&Default::default()),
                texture: image,
                depth: depth.create_view(&Default::default()),
            }
        })
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Default)]
struct Params {
    task: [i32; 4],
    values: [f32; 8],
    screen: [f32; 4],
    bg: [f32; 4],
    plate: [[f32; 4]; 3],
}
struct Kernel {
    pipeline: gpu::RenderPipeline,
    sampler: gpu::Sampler,
    layout: gpu::BindGroupLayout,
    empty_depth: gpu::TextureView,
}
impl Kernel {
    fn new(d: &gpu::Device) -> Self {
        Self::with_format(d, COLOR)
    }
    fn with_format(d: &gpu::Device, format: gpu::TextureFormat) -> Self {
        let shader = d.create_shader_module(gpu::include_wgsl!("composite.wgsl"));
        let pipeline = d.create_render_pipeline(&gpu::RenderPipelineDescriptor {
            label: Some("Compositing"),
            layout: None,
            vertex: gpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(gpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                targets: &[Some(format.into())],
                compilation_options: Default::default(),
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview: None,
            cache: None,
        });
        let sampler = d.create_sampler(&gpu::SamplerDescriptor {
            min_filter: gpu::FilterMode::Linear,
            mag_filter: gpu::FilterMode::Linear,
            ..Default::default()
        });
        let layout = pipeline.get_bind_group_layout(0);
        let empty_depth = texture(d, "Unused effect depth", gpu::Extent3d {
            width: 1, height: 1, depth_or_array_layers: 1,
        }, gpu::TextureFormat::Depth32Float, 1, gpu::TextureUsages::TEXTURE_BINDING)
            .create_view(&Default::default());
        Self {
            empty_depth,
            pipeline,
            sampler,
            layout,
        }
    }
    fn draw(
        &self,
        d: &gpu::Device,
        enc: &mut gpu::CommandEncoder,
        out: &gpu::TextureView,
        images: [&gpu::TextureView; 4],
        data: Params,
        clip: Option<(u32, u32, u32)>,
    ) {
        self.draw_depth(d, enc, out, images, data, clip, &self.empty_depth);
    }
    fn draw_depth(
        &self,
        d: &gpu::Device,
        enc: &mut gpu::CommandEncoder,
        out: &gpu::TextureView,
        images: [&gpu::TextureView; 4],
        data: Params,
        clip: Option<(u32, u32, u32)>,
        depth: &gpu::TextureView,
    ) {
        let uniform = d.create_buffer_init(&gpu::util::BufferInitDescriptor {
            label: Some("Adjustment parameters"),
            contents: bytemuck::bytes_of(&data),
            usage: gpu::BufferUsages::UNIFORM,
        });
        let image = |i: u32| gpu::BindGroupEntry {
            binding: i,
            resource: gpu::BindingResource::TextureView(images[(i - 1) as usize]),
        };
        let group = d.create_bind_group(&gpu::BindGroupDescriptor {
            layout: &self.layout,
            label: None,
            entries: &[
                gpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_entire_binding(),
                },
                image(1),
                image(2),
                image(3),
                image(4),
                gpu::BindGroupEntry {
                    binding: 5,
                    resource: gpu::BindingResource::Sampler(&self.sampler),
                },
                gpu::BindGroupEntry {
                    binding: 7,
                    resource: gpu::BindingResource::TextureView(depth),
                },
            ],
        });
        let mut pass = enc.begin_render_pass(&gpu::RenderPassDescriptor {
            label: Some("Adjustment pass"),
            color_attachments: &[Some(gpu::RenderPassColorAttachment {
                view: out,
                resolve_target: None,
                ops: gpu::Operations {
                    load: if clip.is_some() {
                        gpu::LoadOp::Load
                    } else {
                        gpu::LoadOp::Clear(gpu::Color::TRANSPARENT)
                    },
                    store: gpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &group, &[]);
        if let Some((x, w, h)) = clip {
            pass.set_scissor_rect(x, 0, w - x, h);
        }
        pass.draw(0..3, 0..1);
    }
}

impl State {
    pub(super) fn second_view(&self,readback:bool)->Option<(Camera,f32)> {
        if !readback && self.monitor {self.monitor_alternate} else {self.alternate}
    }

    // Keep the first shot on the GPU. The second submission overwrites the usual
    // render target and can reuse the same depth, shadows and resident pose.
    pub(super) fn blend_views(&self,r:&Renderer,out:&Output,enc:&mut gpu::CommandEncoder,weight:f32){
        let t=out.post.get_or_init(Targets::empty);
        let kernel=self.kernel.get_or_init(||Kernel::new(&r.device));
        let view=|n|t.color(r,out,n);
        if weight<0. {
            kernel.draw(&r.device,enc,view(6),[view(3);4],Params::default(),None);
        }else{
            kernel.draw(&r.device,enc,view(0),[view(3),view(6),view(3),view(3)],
                Params{task:[15,0,0,0],screen:[weight,0.,0.,0.],..Default::default()},None);
            kernel.draw(&r.device,enc,view(3),[view(0);4],Params::default(),None);
            t.last.store(0,Ordering::Relaxed);
        }
    }

    fn glyphs(&self,r:&Renderer,title:&Title)->Result<(gpu::TextureView,f32,[f32;2])> {
        let key=crate::title::Layout::from(title);
        let mut cache=self.titles.lock().unwrap_or_else(|e|e.into_inner());
        let item=if let Some(index)=cache.iter().position(|entry|entry.layout==key){
            cache.remove(index).unwrap()
        }else{
            let mask=crate::title::rasterize(&key)?;
            let size=gpu::Extent3d{width:mask.width,height:mask.height,depth_or_array_layers:1};
            let tex=texture(&r.device,"Text coverage",size,MASK,1,
                gpu::TextureUsages::TEXTURE_BINDING|gpu::TextureUsages::COPY_DST);
            r.queue.write_texture(tex.as_image_copy(),&mask.pixels,gpu::TexelCopyBufferLayout{
                offset:0,bytes_per_row:Some(4*mask.width),rows_per_image:None
            },size);
            Stamp{layout:key,texture:tex.create_view(&Default::default()),scale:mask.scale,
                anchor:mask.anchor,bytes:mask.pixels.len()}
        };
        let result=(item.texture.clone(),item.scale,item.anchor);
        cache.push_front(item);
        while cache.len()>32 || cache.iter().map(|v|v.bytes).sum::<usize>()>48*1024*1024 {
            cache.pop_back();
        }
        Ok(result)
    }
    fn view_stack(&self) -> &Stack {
        if self.monitor {
            &self.stack
        } else {
            self.draft.as_deref().unwrap_or(&self.stack)
        }
    }
    pub(super) fn needs_view(&self) -> bool {
        !self.work && (self.picker || self.compare.mode == Mode::Mask || self.view_stack().active(self.frame))
    }
    fn configure(&mut self, job: &crate::export::Job, size: (u32, u32), gate: [f32; 2]) {
        self.gate = gate;
        self.background = job.use_plate.then(|| {
            let [a, b, c] = job.background.map(|x| x as f32 / 255.);
            [a, b, c, 1.]
        });
        if job.use_plate {
            self.plate = present::placement(&self.images, job, size, gate);
            self.capture_plate = if gate == [1., 1.] {
                self.plate
            } else {
                present::placement(&self.images, job, (job.width.max(1), job.height.max(1)), [1., 1.])
            };
        }
    }
    pub(super) fn output_pixels(&self, size: [u32; 2], readback: bool) -> [f32; 2] {
        let h = if self.output_height > 0. { self.output_height } else { size[1] as f32 };
        let gate = if readback || self.monitor || self.gate[1] <= 0. { 1. } else { self.gate[1] };
        let y = h.max(1.) / gate;
        let x = y * size[0] as f32 / size[1].max(1) as f32;
        [x, y]
    }
    pub(super) fn set_view(
        &mut self,
        job: &crate::export::Job,
        images: &[Option<Backdrop>; 2],
        size: (u32, u32),
        gate: [f32; 2],
        monitor: bool,
    ) {
        self.monitor = monitor;
        self.gate = gate;
        self.output_height = if job.height > 0 { job.height as f32 } else { self.canvas[1] };
        self.stack = job.compositing.clone();
        if self.analyze || !self.stack.is_empty() || self.draft.is_some() {
            self.images.clone_from(images);
            self.configure(job, size, gate);
        } else if self.images.iter().any(Option::is_some) {
            self.images = [None, None];
        }
    }
    fn encode_ids<'a>(
        &'a self,
        r: &Renderer,
        out: &Output,
        poses: &[Pose],
        enc: &mut gpu::CommandEncoder,
        t: &'a Targets,
    ) -> Result<&'a IdMap> {
        let ids = t.mask(r, out);
        let target = &out.target;
        if let Some(msaa) = &target.msaa {
            let pass = self.mask_resolve.get_or_init(|| MaskResolve::new(&r.pipeline_source));
            r.encode_map(enc, &target.frame_group, poses, maps::ACTOR_IDS, &msaa.color, &target.depth, &pass.draw)?;
            pass.encode(&r.device, enc, msaa, ids);
        } else {
            let pipes = self.id_pipeline.get_or_init(|| maps::pipelines(&r.pipeline_source, MASK, 1));
            r.encode_map(enc, &target.frame_group, poses, maps::ACTOR_IDS, &ids.view, &ids.depth, pipes)?;
        }
        Ok(ids)
    }
    pub(super) fn encode(
        &self,
        r: &Renderer,
        out: &Output,
        poses: &[Pose],
        camera: &Camera,
        enc: &mut gpu::CommandEncoder,
        readback: bool,
        fix: bool,
    ) -> Result<()> {
        let final_out = readback || self.monitor;
        if !final_out && self.work {
            return Ok(());
        }
        let cmp = if final_out {
            Compare::default()
        } else {
            self.compare
        };
        let stack = if final_out {
            &*self.stack
        } else {
            self.view_stack()
        };
        if let Some(t) = out.post.get() {
            t.last.store(3, Ordering::Relaxed);
        }
        let mask = cmp.mode == Mode::Mask;
        let picker = !final_out && self.picker;
        let analysis = !final_out && self.analyze;
        let enabled = (analysis || (!mask && cmp.mode != Mode::Before)) && stack.active(self.frame);
        if !enabled && !mask && !picker && !(analysis && self.background.is_some()) {
            return Ok(());
        }
        let t = out.post.get_or_init(Targets::empty);
        let view = |i| t.color(r, out, i);
        let need_ids = mask
            || picker
            || stack.passes(self.frame).any(|pass| {
                let targeted=|l:&Layer|l.target!=SCENE || l.effects.iter().any(|e|e.enabled && e.needs_geometry());
                targeted(pass.first)||pass.second.is_some_and(|(b,_)|targeted(b))
            });
        let geometry = if need_ids {
            Some(self.encode_ids(r, out, poses, enc, t)?)
        } else {
            None
        };
        let ids = geometry.map_or_else(|| view(3), |map| &map.view);
        if !enabled && !mask && !(analysis && self.background.is_some()) {
            return Ok(());
        }
        let kernel = self.kernel.get_or_init(|| Kernel::new(&r.device));
        if mask && !analysis {
            kernel.draw(
                &r.device,
                enc,
                view(3),
                [ids; 4],
                Params {
                    task: [12, 0, cmp.target, 0],
                    ..Default::default()
                },
                None,
            );
            return Ok(());
        }
        let (w, h) = (out.extent.width, out.extent.height);
        let [gw, gh] = if final_out {
            [1., 1.]
        } else {
            self.gate.map(|x| x.max(0.0001))
        };
        let mut current = 3;
        if let Some(bg) = self.background {
            let img = |i: usize| self.images[i].as_ref().map_or(view(3), |v| &v.view);
            kernel.draw(
                &r.device,
                enc,
                view(0),
                [view(3), img(0), img(1), ids],
                Params {
                    task: [13, 0, 0, fix as i32],
                    bg,
                    plate: if readback { self.capture_plate } else { self.plate },
                    ..Default::default()
                },
                None,
            );
            current = 0;
        }
        let process=|layer:&Layer,source:usize,enc:&mut gpu::CommandEncoder|->Result<usize>{
            let mut current=source;
            let opacity=layer.opacity_at(self.frame);
            if opacity<=0. {return Ok(source)}
            if let Some(text)=&layer.text {
                let zoom=text.scale.at(self.frame)*0.01;
                if zoom<=0. || text.body.trim().is_empty(){return Ok(source)}
                let (glyphs,scale,anchor)=self.glyphs(r,text)?;
                let dest=if source==0{1}else{0};
                let (sin,cos)=text.rotation.at(self.frame).to_radians().sin_cos();
                let [x,y]=self.canvas;
                let [red,green,blue]=text.fill.map(|v|v as f32/255.);
                let [r2,g2,b2]=text.outline.map(|v|v as f32/255.);
                let params=Params{
                    task:[16,layer.mode as i32,SCENE,(fix&&source==3) as i32],
                    values:[text.x.at(self.frame),text.y.at(self.frame),cos,sin,
                        x.max(1.),y.max(1.),anchor[0],anchor[1]],
                    screen:[opacity,scale/zoom,gw,gh],
                    bg:[red,green,blue,text.shadow as f32*0.01],
                    plate:[[r2,g2,b2,1.],[0.;4],[0.;4]],
                };
                kernel.draw(&r.device,enc,view(dest),[view(source),view(source),&glyphs,ids],params,None);
                return Ok(dest)
            }
            // Keep the unmodified layer input until its final blend. At most
            // three scratch colours are needed, independent of layer count.
            let mut effects = layer.effects.iter().filter(|e| e.enabled).peekable();
            let mut filters_alpha = false;
            while let Some(e) = effects.next() {
                let dest = (0..3).find(|&i| i != source && i != current).unwrap();
                let values = e.values(self.frame);
                let radius = if e.kind == Kind::Glow {
                    values[1]
                } else {
                    values[0]
                };
                let blend = if effects.peek().is_none() {
                    layer.mode as i32 + 1
                } else {
                    0
                };
                let mut params = Params {
                    task: [e.kind as i32, blend, layer.target, (fix && current == 3) as i32],
                    values,
                    screen: [opacity, radius, gw, gh],
                    ..Default::default()
                };
                let a = view(current);
                let depth = geometry.map_or(&kernel.empty_depth, |g| &g.depth);
                let is_blur = matches!(e.kind, Kind::Blur | Kind::Focus);
                if is_blur {
                    params.values[6] = e.blur_mask_mode(layer.target);
                    if e.depth_map {
                        params.bg = [VIEW_NEAR, VIEW_FAR, 0., 0.];
                        params.values[4] = (camera.distance.abs() + values[4]).max(VIEW_NEAR);
                        params.values[7] = if camera.perspective { 1. } else { 2. };
                    }
                }
                let transparent_blur = is_blur && params.values[6] == 0.
                    && r.style.transparent && self.background.is_none();
                filters_alpha |= transparent_blur;
                params.bg[3] = transparent_blur as u8 as f32;
                // A later effect can be the one that blends the layer.
                params.plate[0][0] = filters_alpha as u8 as f32;
                params.plate[0][1] = (fix && source == 3) as u8 as f32;
                params.plate[0][2] = (is_blur && r.style.transparent && self.background.is_none()
                    && (1.0..=2.0).contains(&params.values[6])) as u8 as f32;
                // A defocused foreground can cover the scene behind it. Reuse
                // the mask binding here, where the target is the whole scene.
                let mut guide = if is_blur && e.depth_map && params.values[6] == 0.
                    && radius * h as f32 * gh >= 3920. * 0.45 && values[1] > 0.
                {
                    let [near, temp] = t.near_focus(r, out);
                    let mut footprint = params;
                    footprint.task[0] = 18;
                    kernel.draw_depth(&r.device, enc, near, [a; 4], footprint, None, depth);
                    footprint.task[0] = 19;
                    kernel.draw(&r.device, enc, temp, [near; 4], footprint, None);
                    footprint.task[0] = 20;
                    kernel.draw(&r.device, enc, near, [temp; 4], footprint, None);
                    params.bg[2] = 1.;
                    near
                } else {
                    ids
                };
                let blur = if matches!(e.kind, Kind::Glow | Kind::Blur | Kind::Focus) {
                    let mut horizontal = params;
                    horizontal.task[0] = if e.kind == Kind::Glow { 11 } else { 10 };
                    // Only depth-weighted images need extra precision. Ordinary blurs
                    // can reuse the free destination, and glow needs no mask pass.
                    let (filter, masked, intermediate) = if is_blur && e.depth_map {
                        let filter = self.depth_filter.get_or_init(|| Kernel::with_format(&r.device, WEIGHTED));
                        let [masked, intermediate] = t.weighted(r, out);
                        (filter, masked, intermediate)
                    } else {
                        (kernel, view(dest), view(4))
                    };
                    let source = if is_blur && (e.depth_map || params.values[6] > 0.) {
                        let mut prepare = params;
                        prepare.task[0] = 17;
                        filter.draw_depth(&r.device, enc, masked, [a, a, a, guide], prepare, None, depth);
                        masked
                    } else {
                        a
                    };
                    filter.draw_depth(&r.device, enc, intermediate, [source, source, source, guide], horizontal, None, depth);
                    if transparent_blur && e.depth_map && values[1] > 0. && radius > 0. {
                        // Weighted alpha normalizes the colour, so it cannot
                        // also represent the optical coverage. The previous
                        // input is now free for horizontal coverage and CoC.
                        let mut coverage = params;
                        coverage.task[0] = 21;
                        filter.draw_depth(&r.device, enc, masked, [a, a, a, guide], coverage, None, depth);
                        guide = masked;
                        params.bg[2] = 2.;
                    }
                    intermediate
                } else {
                    a
                };
                if e.subject_focus(layer.target) && e.focus == crate::compositing::MISSING {
                    params.values[1] = 0.;
                }
                kernel.draw_depth(
                    &r.device,
                    enc,
                    view(dest),
                    [a, view(source), blur, guide],
                    params,
                    None,
                    depth,
                );
                current = dest;
            }
            Ok(current)
        };
        for pass in stack.passes(self.frame) {
            let a=process(pass.first,current,enc)?;
            current=if let Some((second,weight))=pass.second {
                // Blend two independent looks over the same lower layers. Two
                // successive opacity fades would leak the background at 50%.
                kernel.draw(&r.device,enc,view(5),[view(a);4],Params::default(),None);
                let b=process(second,current,enc)?;
                let dest=if b==0{1}else{0};
                kernel.draw(&r.device,enc,view(dest),[view(5),view(b),view(5),view(5)],
                    Params{task:[15,0,0,0],screen:[weight,0.,gw,gh],..Default::default()},None);
                dest
            }else{a};
        }
        if mask && current == 3 {
            kernel.draw(&r.device, enc, view(0), [view(3); 4], Params::default(), None);
            current = 0;
        }
        t.last.store(current, Ordering::Relaxed);
        if mask {
            kernel.draw(
                &r.device,
                enc,
                view(3),
                [ids; 4],
                Params {
                    task: [12, 0, cmp.target, 0],
                    ..Default::default()
                },
                None,
            );
            return Ok(());
        }
        if !enabled || cmp.mode == Mode::Before || current==3 {
            return Ok(());
        }
        let clip = if cmp.mode == Mode::Split {
            let x = (w as f32 * cmp.wipe.clamp(0., 1.)).round() as u32;
            if x >= w {
                return Ok(());
            }
            Some((x, w, h))
        } else {
            None
        };
        kernel.draw(
            &r.device,
            enc,
            view(3),
            [view(current); 4],
            Params::default(),
            clip,
        );
        Ok(())
    }
}
impl Renderer {
    // The grade pass records the texture it wrote. Count submitted frames
    // in the benchmark without a GPU readback or a second stack evaluation.
    pub(crate) fn graded_preview(&self) -> bool {
        !self.post.work
            && self.post.compare.mode == Mode::After
            && self.output.as_ref().and_then(|out| out.post.get())
                .is_some_and(|t| t.last.load(Ordering::Relaxed) != 3)
    }

    /// The scope uses the final graded texture, before the presentation-only
    /// wipe or matte. Only 384 counters are mapped, even on high-DPI displays.
    pub(crate) fn composite_histogram(&self) -> Result<Vec<Vec<u32>>> {
        let out = self.output.as_ref().context("プレビューの表示を待ってください")?;
        let view = out
            .post
            .get()
            .map(|t| t.color(self, out, t.last.load(Ordering::Relaxed)))
            .unwrap_or(&out.target.resolved_view);
        let d = &self.device;
        let pipe = self.post.histogram.get_or_init(|| {
            let shader = d.create_shader_module(gpu::include_wgsl!("composite.wgsl"));
            d.create_compute_pipeline(&gpu::ComputePipelineDescriptor {
                label: Some("Histogram"),
                module: &shader,
                entry_point: Some("histogram"),
                compilation_options: Default::default(),
                layout: None,
                cache: None,
            })
        });
        let size = 384 * 4;
        let counts = d.create_buffer(&gpu::BufferDescriptor {
            label: Some("RGB bins"),
            size,
            usage: gpu::BufferUsages::STORAGE | gpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let staging = Output::staging_buffer(d, size);
        let group = d.create_bind_group(&gpu::BindGroupDescriptor {
            layout: &pipe.get_bind_group_layout(0),
            label: None,
            entries: &[
                gpu::BindGroupEntry {
                    binding: 1,
                    resource: gpu::BindingResource::TextureView(view),
                },
                gpu::BindGroupEntry {
                    binding: 6,
                    resource: counts.as_entire_binding(),
                },
            ],
        });
        let mut enc = d.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_compute_pass(&Default::default());
            pass.set_pipeline(pipe);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(out.extent.width.div_ceil(16), out.extent.height.div_ceil(16), 1);
        }
        enc.copy_buffer_to_buffer(&counts, 0, &staging, 0, size);
        self.queue.submit([enc.finish()]);
        let slice = staging.slice(..);
        let (tx, rx) = mpsc::channel();
        slice.map_async(gpu::MapMode::Read, move |v| {
            let _ = tx.send(v);
        });
        let _ = d.poll(gpu::Maintain::Wait);
        rx.recv()??;
        let result = slice.get_mapped_range();
        Ok(bytemuck::cast_slice::<u8, u32>(&result)
            .chunks_exact(128)
            .map(|bins| bins.to_vec())
            .collect())
    }
    pub(super) fn composite_link(&mut self, job: &crate::export::Job, image: gpu::Texture) {
        let size = (image.width(), image.height());
        self.post.images = [Some(Backdrop::linked(image)), None];
        self.post.configure(job, size, [1., 1.]);
    }
    pub(crate) fn composite_output(
        &mut self,
        job: &crate::export::Job,
        size: (u32, u32),
        images: [(Option<i64>, Option<&image::RgbaImage>); 2],
    ) -> Result<()> {
        present::upload(&mut self.post.images, &self.device, &self.queue, images)?;
        self.post.configure(job, size, [1., 1.]);
        Ok(())
    }
    /// Only the eyedropper reads an ID back to the host. Normal playback and
    /// mask previews never wait for a mapped buffer.
    pub(crate) fn composite_actor(&self, uv: [f32; 2]) -> Result<i32> {
        let output = self.output.as_ref().context("プレビューの表示を待ってください")?;
        let ids = output
            .post
            .get()
            .and_then(|t| t.mask.get())
            .context("マスクの表示を待ってください")?;
        let pixel = |x: f32, w: u32| ((x * w as f32) as u32).min(w - 1);
        let mut image = ids.texture.as_image_copy();
        image.origin = gpu::Origin3d {
            x: pixel(uv[0], output.extent.width),
            y: pixel(uv[1], output.extent.height),
            z: 0,
        };
        let mut enc = self.device.create_command_encoder(&Default::default());
        let buf = Output::staging_buffer(&self.device, 4);
        enc.copy_texture_to_buffer(
            image,
            gpu::TexelCopyBufferInfo {
                buffer: &buf,
                layout: Default::default(),
            },
            gpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        self.queue.submit([enc.finish()]);
        let slice = buf.slice(..);
        let (tx, rx) = mpsc::channel();
        slice.map_async(gpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        let _ = self.device.poll(gpu::Maintain::Wait);
        rx.recv()??;
        let px = slice.get_mapped_range();
        let slot = i32::from(px[0]) + 256 * i32::from(px[1]);
        Ok(if slot == 0 {
            crate::compositing::STAGE
        } else {
            slot - 1
        })
    }
}
