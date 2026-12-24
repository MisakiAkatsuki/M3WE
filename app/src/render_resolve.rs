//! Resolve native multisampling and reduce supersampled frames before readback.
//! Both reuse the render targets owned by the current output.
use super::{COLOR, gpu, texture};

fn pipeline(device: &gpu::Device, label: &str, entry: &str) -> gpu::RenderPipeline {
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
            targets: &[Some(COLOR.into())],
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
    draw(encoder, label, target, filter, group, u32::from(coverage));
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
