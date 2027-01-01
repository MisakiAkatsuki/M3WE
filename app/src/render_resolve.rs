//! Resolve native multisampling and reduce supersampled frames before readback.
//! Both reuse the render targets owned by the current output.
use super::{COLOR, gpu, texture};

fn pipeline(device: &gpu::Device, label: &str, entry: &str) -> gpu::RenderPipeline {
    for_format(device, label, entry, COLOR)
}

fn for_format(device: &gpu::Device, label: &str, entry: &str, format: gpu::TextureFormat) -> gpu::RenderPipeline {
    let shader = device.create_shader_module(gpu::include_wgsl!("resolve.wgsl"));
    device.create_render_pipeline(&gpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: None,
        vertex: gpu::VertexState {
            module: &shader,
            entry_point: Some("cover"),
            buffers: &[],
            compilation_options: Default::default(),
        },
        fragment: Some(gpu::FragmentState {
            module: &shader,
            entry_point: Some(entry),
            targets: &[Some(format.into())],
            compilation_options: Default::default(),
        }),
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        multiview: None,
        cache: None,
    })
}

fn draw(
    encoder: &mut gpu::CommandEncoder, label: &str, view: &gpu::TextureView,
    pipeline: &gpu::RenderPipeline, input: &gpu::BindGroup, options: u32,
) {
    let mut pass = encoder.begin_render_pass(&gpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(gpu::RenderPassColorAttachment {
            view,
            resolve_target: None,
            ops: gpu::Operations {
                load: gpu::LoadOp::Clear(gpu::Color::TRANSPARENT),
                store: gpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
    });
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, input, &[]);
    pass.draw(0..3, options..options + 1);
}

// Independent of export downsampling. The views live until the target
// changes size or sample count and are reused by the compositor afterwards.
pub(super) fn fine_edges(
    device: &gpu::Device,
    encoder: &mut gpu::CommandEncoder,
    cache: &std::sync::OnceLock<gpu::RenderPipeline>,
    msaa: &super::MultisampleViews,
    target: &gpu::TextureView,
    coverage: bool,
    fx_color: bool,
) {
    const { assert!(super::SAMPLES == 4); }
    let label = "Fine edge resolve";
    let filter = cache.get_or_init(|| pipeline(device, label, "fine_edges"));
    let group = msaa.resolve_group.get_or_init(|| {
        device.create_bind_group(&gpu::BindGroupDescriptor {
            label: Some(label),
            layout: &filter.get_bind_group_layout(0),
            entries: &[
                gpu::BindGroupEntry { binding: 1, resource: gpu::BindingResource::TextureView(&msaa.color) },
                gpu::BindGroupEntry { binding: 2, resource: gpu::BindingResource::TextureView(&msaa.depth) },
            ],
        })
    });
    draw(encoder, label, target, filter, group, u32::from(coverage) | (u32::from(fx_color)<<1));
}


#[cfg(feature="mme-runtime")]
#[derive(Clone)]
pub(crate) struct FxResolve {
    program: gpu::RenderPipeline,
    input: gpu::BindGroup,
}
#[cfg(feature="mme-runtime")]
impl FxResolve {
    pub(crate) fn new(device: &gpu::Device, msaa: &gpu::TextureView) -> Self {
        let program = pipeline(device, "FX color resolve", "fx_color");
        let input = device.create_bind_group(&gpu::BindGroupDescriptor {
            label: Some("FX multisample colors"),
            layout: &program.get_bind_group_layout(0),
            entries: &[gpu::BindGroupEntry {binding:1, resource:gpu::BindingResource::TextureView(msaa)}],
        });
        Self { program, input }
    }
    pub(crate) fn encode(&self, encoder:&mut gpu::CommandEncoder, target:&gpu::TextureView){
        draw(encoder, "FX color resolve", target, &self.program,&self.input,0);
    }
}

// The display copy is still BGRA8. ScriptExternal may need the same
// composited scene before clamping, including values from additive draws.
pub(super) const FLOAT_COLOR: gpu::TextureFormat = gpu::TextureFormat::Rgba16Float;

pub(super) struct FloatScene {
    pub(super) texture: gpu::Texture,
    pub(super) msaa: Option<gpu::TextureView>,
    pub(super) color: gpu::TextureView,
    coverage: std::sync::OnceLock<AdditiveCoverage>,
    to_display: gpu::RenderPipeline,
    source: gpu::BindGroup,
    reduced: Option<FloatReduction>,
}

pub(super) struct AdditiveCoverage {
    pub(super) view: gpu::TextureView,
    pipeline: gpu::RenderPipeline,
    source: gpu::BindGroup,
}

impl AdditiveCoverage {
    pub(super) fn encode(&self, encoder: &mut gpu::CommandEncoder, dest: &gpu::TextureView) {
        draw(encoder, "FX additive coverage", dest, &self.pipeline, &self.source, 0);
    }
}

struct FloatReduction {
    pipeline: gpu::RenderPipeline,
    source: gpu::BindGroup,
    texture: gpu::Texture,
    view: gpu::TextureView,
    scale: u32,
}

impl FloatScene {
    pub(super) fn new(device: &gpu::Device, extent: gpu::Extent3d, samples: u32, scale: u32) -> Self {
        use gpu::TextureUsages as Usage;
        let make = |size| {
            texture(device, "FX scene", size, FLOAT_COLOR, 1,
                Usage::RENDER_ATTACHMENT | Usage::TEXTURE_BINDING | Usage::COPY_SRC)
        };
        let msaa = (samples > 1).then(|| {
            texture(device, "FX scene MSAA", extent, FLOAT_COLOR, samples,
                Usage::RENDER_ATTACHMENT | Usage::TEXTURE_BINDING)
                .create_view(&Default::default())
        });
        let texture = make(extent);
        let color = texture.create_view(&Default::default());
        let bind = |p: &gpu::RenderPipeline| device.create_bind_group(&gpu::BindGroupDescriptor {
            label: Some("FX scene input"),
            layout: &p.get_bind_group_layout(0),
            entries: &[gpu::BindGroupEntry {
                binding: 0,
                resource: gpu::BindingResource::TextureView(&color),
            }],
        });
        let to_display = pipeline(device, "FX scene display", "float_scene");
        let source = bind(&to_display);
        let reduced = (scale > 1).then(|| {
            let size = gpu::Extent3d { width: extent.width / scale, height: extent.height / scale, ..extent };
            let pipeline = for_format(device, "FX scene reduction", "float_scene", FLOAT_COLOR);
            let source = bind(&pipeline);
            let texture = make(size);
            let view = texture.create_view(&Default::default());
            FloatReduction { pipeline, source, texture, view, scale }
        });
        Self { texture, msaa, color, to_display, source, reduced, coverage: Default::default() }
    }

    // Apply the additive coverage rule once per camera, before any grading,
    // plate or transition can change RGB. Reuse the stage's MSAA attachment.
    pub(super) fn additive(&self, device: &gpu::Device) -> &AdditiveCoverage {
        self.coverage.get_or_init(|| {
            use gpu::TextureUsages as Usage;
            let (entry, binding, view) = match &self.msaa {
                Some(view) => ("float_coverage_msaa", 1, view.clone()),
                None => ("float_coverage", 0,
                    texture(device, "FX additive input", self.texture.size(), FLOAT_COLOR, 1,
                        Usage::RENDER_ATTACHMENT | Usage::TEXTURE_BINDING)
                        .create_view(&Default::default())),
            };
            let pipeline = for_format(device, "FX additive coverage", entry, FLOAT_COLOR);
            let source = device.create_bind_group(&gpu::BindGroupDescriptor {
                label: Some("FX additive samples"),
                layout: &pipeline.get_bind_group_layout(0),
                entries: &[gpu::BindGroupEntry {
                    binding, resource: gpu::BindingResource::TextureView(&view),
                }],
            });
            AdditiveCoverage { view, pipeline, source }
        })
    }

    pub(super) fn encode(&self, encoder: &mut gpu::CommandEncoder, display: Option<&gpu::TextureView>) {
        if let Some(view) = display {
            draw(encoder, "FX scene display", view, &self.to_display, &self.source, 1);
        }
        if let Some(r) = &self.reduced {
            draw(encoder, "FX scene reduction", &r.view, &r.pipeline, &r.source, r.scale);
        }
    }
    pub(super) fn view(&self) -> &gpu::TextureView {
        self.reduced.as_ref().map_or(&self.color, |r| &r.view)
    }
    pub(super) fn result(&self) -> &gpu::Texture {
        self.reduced.as_ref().map_or(&self.texture, |r| &r.texture)
    }
}

pub(super) struct Reduction {
    pub output: gpu::Texture,
    view: gpu::TextureView,
    pipeline: gpu::RenderPipeline,
    input: gpu::BindGroup,
}

impl Reduction {
    pub(super) fn new(
        device: &gpu::Device,
        source: &gpu::TextureView,
        extent: gpu::Extent3d,
    ) -> Self {
        let pipeline = pipeline(device, "Downsample before readback", "reduce");
        let input = device.create_bind_group(&gpu::BindGroupDescriptor {
            label: Some("Supersampled image"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[gpu::BindGroupEntry {
                binding: 0,
                resource: gpu::BindingResource::TextureView(source),
            }],
        });
        let output = texture(
            device,
            "Output size",
            extent,
            COLOR,
            1,
            gpu::TextureUsages::RENDER_ATTACHMENT | gpu::TextureUsages::COPY_SRC | gpu::TextureUsages::TEXTURE_BINDING,
        );
        let view = output.create_view(&Default::default());
        Self {
            output,
            view,
            pipeline,
            input,
        }
    }

    pub(super) fn encode(&self, encoder: &mut gpu::CommandEncoder, scale: u32, additive: bool) {
        let options = scale | (u32::from(additive) << 3);
        draw(encoder, "Supersampling", &self.view, &self.pipeline, &self.input, options);
    }
}
