//! Generate the requested mip levels only after a producer has finished.
//! No CPU readback, and no pass binds an attachment it is writing as input.
use super::*;
use wgpu as g;

struct Step {
    source: g::BindGroup,
    destination: g::TextureView,
}
pub(super) type Pipelines = HashMap<(g::TextureFormat, [i8; 4], bool), g::RenderPipeline>;

struct Pack {
    input: g::Texture,
    scratch: g::Texture,
    pipeline: g::RenderPipeline,
    step: Step,
}
pub(super) struct Chain {
    pack: Option<Pack>,
    pipeline: g::RenderPipeline,
    steps: Vec<Step>,
}

// Wgpu has no renderable RGB565 target. Quantize the blended output
// before it is sampled or reused and quantize each generated mip again.
fn storage(bits: [i8; 4]) -> String {
    let mut code = String::from("fn store_fx(v: vec4f)->vec4f { var c=v; ");
    for (n, field) in bits.into_iter().zip(["x", "y", "z", "w"]) {
        if n == 0 {
            continue;
        }
        let top = (1u32 << (n.unsigned_abs() - u8::from(n < 0))) - 1;
        let low = if n < 0 { "-1.0" } else { "0.0" };
        code += &format!("c.{field}=round(clamp(v.{field},{low},1.0)*{top}.0)/{top}.0; ");
    }
    code += "return c; }\n";
    code += include_str!("mips.wgsl");
    code
}
pub(super) fn level(texture: &g::Texture, n: u32) -> g::TextureView {
    texture.create_view(&g::TextureViewDescriptor {
        base_mip_level: n,
        mip_level_count: Some(1),
        ..Default::default()
    })
}
impl Chain {
    pub fn new(
        device: &g::Device,
        texture: &g::Texture,
        cache: &mut Pipelines,
        bits: [i8; 4],
    ) -> Result<Self> {
        let fmt = texture.format();
        let pack = if bits != [0; 4] {
            let scratch = asset::allocate(device, &g::TextureDescriptor {
                label: Some("MME quantization source"),
                format: fmt,
                size: texture.size(),
                sample_count: 1,
                mip_level_count: 1,
                dimension: g::TextureDimension::D2,
                usage: g::TextureUsages::COPY_DST | g::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })?;
            let pipeline = Self::pipeline(device, cache, fmt, bits, true)?;
            let step = Step {
                source: Self::source(
                    device,
                    &pipeline.get_bind_group_layout(0),
                    &level(&scratch, 0),
                ),
                destination: level(texture, 0),
            };
            Some(Pack {
                input: texture.clone(),
                scratch,
                pipeline,
                step,
            })
        } else {
            None
        };
        let pipeline = Self::pipeline(device, cache, fmt, bits, texture.mip_level_count() == 1)?;
        let layout = pipeline.get_bind_group_layout(0);
        let steps = (1..texture.mip_level_count())
            .map(|i| Step {
                source: Self::source(device, &layout, &level(texture, i - 1)),
                destination: level(texture, i),
            })
            .collect();
        Ok(Self {
            pack,
            pipeline,
            steps,
        })
    }
    fn source(
        device: &g::Device,
        layout: &g::BindGroupLayout,
        source: &g::TextureView,
    ) -> g::BindGroup {
        device.create_bind_group(&g::BindGroupDescriptor {
            label: None,
            layout,
            entries: &[g::BindGroupEntry {
                binding: 0,
                resource: g::BindingResource::TextureView(source),
            }],
        })
    }
    pub(super) fn transfer(
        device: &g::Device,
        source: &g::TextureView,
        dst: &g::Texture,
    ) -> Result<Self> {
        let pipeline = Self::pipeline(device, &mut HashMap::new(), dst.format(), [0; 4], true)?;
        let source = Self::source(device, &pipeline.get_bind_group_layout(0), source);
        Ok(Self {
            pack: None,
            pipeline,
            steps: vec![Step {
                source,
                destination: level(dst, 0),
            }],
        })
    }
    fn pipeline(
        device: &g::Device,
        cache: &mut Pipelines,
        fmt: g::TextureFormat,
        bits: [i8; 4],
        transfer: bool,
    ) -> Result<g::RenderPipeline> {
        let key = (fmt, bits, transfer);
        let pipeline = if let Some(p) = cache.get(&key) {
            p.clone()
        } else {
            device.push_error_scope(g::ErrorFilter::Validation);
            let source = device.create_shader_module(g::ShaderModuleDescriptor {
                label: Some("FX mipmaps"),
                source: g::ShaderSource::Wgsl(storage(bits).into()),
            });
            let p = device.create_render_pipeline(&g::RenderPipelineDescriptor {
                label: Some("FX mipmaps"),
                layout: None,
                vertex: g::VertexState {
                    module: &source,
                    entry_point: Some(if transfer { "external_vs" } else { "vs" }),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: Some(g::FragmentState {
                    module: &source,
                    entry_point: Some(if transfer { "convert_input" } else { "ps" }),
                    compilation_options: Default::default(),
                    targets: &[Some(g::ColorTargetState {
                        format: fmt,
                        blend: None,
                        write_mask: g::ColorWrites::ALL,
                    })],
                }),
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                multiview: None,
                cache: None,
            });
            super::playback::check(device, "mipmap")?;
            cache.insert(key, p.clone());
            p
        };
        Ok(pipeline)
    }
    pub(super) fn transfer_from(
        &self,
        device: &g::Device,
        encoder: &mut g::CommandEncoder,
        view: &g::TextureView,
    ) {
        let source = Self::source(device, &self.pipeline.get_bind_group_layout(0), view);
        let step = Step { source, destination: self.steps[0].destination.clone() };
        Self::draw(encoder, &self.pipeline, &step);
    }
    pub fn build(&self, encoder: &mut g::CommandEncoder) {
        if let Some(p) = &self.pack {
            encoder.copy_texture_to_texture(
                p.input.as_image_copy(),
                p.scratch.as_image_copy(),
                p.input.size(),
            );
            Self::draw(encoder, &p.pipeline, &p.step);
        }
        for step in &self.steps {
            Self::draw(encoder, &self.pipeline, step);
        }
    }
    fn draw(encoder: &mut g::CommandEncoder, pipeline: &g::RenderPipeline, step: &Step) {
        let mut pass = encoder.begin_render_pass(&g::RenderPassDescriptor {
            label: Some("FX mip level"),
            color_attachments: &[Some(g::RenderPassColorAttachment {
                view: &step.destination,
                resolve_target: None,
                ops: g::Operations {
                    load: g::LoadOp::Clear(g::Color::TRANSPARENT),
                    store: g::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &step.source, &[]);
        pass.draw(0..3, 0..1);
    }
}
