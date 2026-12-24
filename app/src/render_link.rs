//! Offscreen image retained on the renderer's device for the AE worker.
use super::*;
use std::sync::OnceLock;

#[derive(Clone)]
pub(crate) struct Image {
    pub device: gpu::Device,
    pub queue: gpu::Queue,
    pub texture: gpu::Texture,
    convert: Arc<OnceLock<gpu::RenderPipeline>>,
}

impl Renderer {
    // One worker may need two source scenes and a sequence compositor. Share
    // the actual device, not just the adapter. Scene and pose state stay local.
    pub(crate) fn link_renderer(&self) -> Result<Self> {
        Self::create_on(None, PreviewDevice::Automatic, None, Some(self))
    }

    pub(crate) fn link_image(&self, texture: gpu::Texture) -> Image {
        Image {
            device: self.device.clone(),
            queue: self.queue.clone(),
            texture,
            convert: self.link_pipeline.clone(),
        }
    }

    pub(crate) fn link_io(&self) -> (&gpu::Device, &gpu::Queue) {
        (&self.device, &self.queue)
    }

    pub(crate) fn link_fill(&self, size: (u32, u32), color: gpu::Color) -> Image {
        let dest = texture(
            &self.device,
            "Link blank",
            gpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
            COLOR,
            1,
            gpu::TextureUsages::COPY_SRC
                | gpu::TextureUsages::TEXTURE_BINDING
                | gpu::TextureUsages::RENDER_ATTACHMENT,
        );
        let view = dest.create_view(&Default::default());
        let mut enc = self.device.create_command_encoder(&Default::default());
        {
            let _clear = enc.begin_render_pass(&gpu::RenderPassDescriptor {
                label: Some("Link blank"),
                color_attachments: &[Some(gpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    ops: gpu::Operations {
                        load: gpu::LoadOp::Clear(color),
                        store: gpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
        }
        self.queue.submit([enc.finish()]);
        self.link_image(dest)
    }

    pub(crate) fn link_plate(&mut self, job: &crate::export::Job, image: Image) -> Result<()> {
        ensure!(
            self.device == image.device,
            "シーケンスの描画デバイスが異なります"
        );
        self.composite_link(job, image.texture);
        Ok(())
    }

    pub(crate) fn link_output(
        &mut self,
        poses: &[Pose],
        camera: &Camera,
        size: (u32, u32),
        scale: u32,
        matte: Option<(usize, bool)>,
        shadow: Option<(f32, ShadowCasters)>,
        map: Option<(u32, u8, f32, f32)>,
    ) -> Result<Image> {
        ensure!(
            matches!(scale, 1 | 2 | 4) && (scale == 1 || self.gpu_reduction),
            "この倍率で GPU 転送を利用できません"
        );
        let mut view = *camera;
        view.aspect = size.0 as f32 / size.1 as f32;
        self.matte = matte.map(|(i, visible)| ([i; 3], visible));
        if let Some((channel, casters)) = shadow {
            self.shadow_channels = Some([channel; 3]);
            self.shadow_casters = casters;
        }
        let submitted = self.submit_pass(
            poses,
            &view,
            (size.0 * scale, size.1 * scale),
            scale,
            true,
            WireView::default(),
            false,
            Destination::Shared,
            &mut graph::Graph::default(),
        );
        self.shadow_channels = None;
        self.shadow_casters = ShadowCasters::All;
        self.matte = None;
        let frame = submitted?;
        if let Some((group, mode, near, far)) = map {
            let (commands, color) = self.map_texture(poses, size.0, size.1, group)?;
            self.queue.submit([commands.finish()]);
            return self
                .link_image(color)
                .transform(mode.into(), None, 0, near, far);
        }
        let output = self.output.as_ref().context("描画先がありません")?;
        let texture = output
            .reduction
            .as_ref()
            .map_or(&output.target.resolved, |pass| &pass.output);
        let image = self.link_image(texture.clone());
        if matte.is_some() {
            image.transform(2, None, 0, 0., 0.)
        } else if shadow.is_some() {
            image.transform(4, None, 0, 0., 0.)
        } else if frame.fix_alpha && output.reduction.is_none() {
            image.transform(0, None, 0, 0., 0.)
        } else {
            Ok(image)
        }
    }
}

fn pipeline(device: &gpu::Device) -> gpu::RenderPipeline {
    let shader = device.create_shader_module(gpu::include_wgsl!("link_output.wgsl"));
    let image = |binding| gpu::BindGroupLayoutEntry {
        binding,
        visibility: gpu::ShaderStages::FRAGMENT,
        ty: gpu::BindingType::Texture {
            sample_type: gpu::TextureSampleType::Float { filterable: false },
            view_dimension: gpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    };
    let bindings = device.create_bind_group_layout(&gpu::BindGroupLayoutDescriptor {
        label: Some("Link conversion"),
        entries: &[
            image(0),
            image(1),
            gpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: gpu::ShaderStages::FRAGMENT,
                ty: gpu::BindingType::Buffer {
                    ty: gpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
        ],
    });
    let layout = device.create_pipeline_layout(&gpu::PipelineLayoutDescriptor {
        label: None,
        bind_group_layouts: &[&bindings],
        push_constant_ranges: &[],
    });
    device.create_render_pipeline(&gpu::RenderPipelineDescriptor {
        label: Some("Link final pixels"),
        layout: Some(&layout),
        vertex: gpu::VertexState {
            module: &shader,
            entry_point: Some("cover"),
            buffers: &[],
            compilation_options: Default::default(),
        },
        fragment: Some(gpu::FragmentState {
            module: &shader,
            entry_point: Some("finish"),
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

impl Image {
    fn output(&self) -> Self {
        let texture = texture(
            &self.device,
            "Link result",
            self.texture.size(),
            COLOR,
            1,
            gpu::TextureUsages::RENDER_ATTACHMENT
                | gpu::TextureUsages::COPY_SRC
                | gpu::TextureUsages::COPY_DST
                | gpu::TextureUsages::TEXTURE_BINDING,
        );
        Self {
            texture,
            ..self.clone()
        }
    }

    pub(super) fn transform(
        &self,
        mode: u32,
        other: Option<&Self>,
        weight: u32,
        near: f32,
        far: f32,
    ) -> Result<Self> {
        let second = other.unwrap_or(self);
        ensure!(
            second.device == self.device && second.texture.size() == self.texture.size(),
            "合成する映像のサイズまたはデバイスが異なります"
        );
        let out = self.output();
        let pipe = self.convert.get_or_init(|| pipeline(&self.device));
        let control = [mode, weight, near.to_bits(), far.to_bits()];
        let uniform = self
            .device
            .create_buffer_init(&gpu::util::BufferInitDescriptor {
                label: None,
                contents: bytemuck::cast_slice(&control),
                usage: gpu::BufferUsages::UNIFORM,
            });
        let a = self.texture.create_view(&Default::default());
        let b = second.texture.create_view(&Default::default());
        let bind = self.device.create_bind_group(&gpu::BindGroupDescriptor {
            label: None,
            layout: &pipe.get_bind_group_layout(0),
            entries: &[
                gpu::BindGroupEntry {
                    binding: 0,
                    resource: gpu::BindingResource::TextureView(&a),
                },
                gpu::BindGroupEntry {
                    binding: 1,
                    resource: gpu::BindingResource::TextureView(&b),
                },
                gpu::BindGroupEntry {
                    binding: 2,
                    resource: uniform.as_entire_binding(),
                },
            ],
        });
        let mut encoder = self.device.create_command_encoder(&Default::default());
        let view = out.texture.create_view(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&gpu::RenderPassDescriptor {
                label: Some("Link pixel conversion"),
                color_attachments: &[Some(gpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    ops: gpu::Operations {
                        load: gpu::LoadOp::Clear(gpu::Color::TRANSPARENT),
                        store: gpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(pipe);
            pass.set_bind_group(0, &bind, &[]);
            pass.draw(0..3, 0..1);
        }
        self.queue.submit([encoder.finish()]);
        Ok(out)
    }

    // A consecutive cut may use exactly the same source scene and target.
    pub(crate) fn snapshot(&self) -> Self {
        let out = self.output();
        let mut encoder = self.device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_texture(
            self.texture.as_image_copy(),
            out.texture.as_image_copy(),
            self.texture.size(),
        );
        self.queue.submit([encoder.finish()]);
        out
    }
    pub(crate) fn dissolve(&self, prior: &Self, weight: f32) -> Result<Self> {
        self.transform(18, Some(prior), (weight * 256.).round() as u32, 0., 0.)
    }
    // The decoded background is an input asset. The rendered foreground
    // never goes back to the host for the premultiplied alpha operation.
    pub(crate) fn over(&self, bgr: &[u8]) -> Result<Self> {
        let bg = self.output();
        let pixels: Vec<u8> = bgr
            .chunks_exact(3)
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect();
        self.queue.write_texture(
            bg.texture.as_image_copy(),
            &pixels,
            gpu::TexelCopyBufferLayout {
                bytes_per_row: Some(bg.texture.width() * 4),
                ..Default::default()
            },
            bg.texture.size(),
        );
        self.transform(19, Some(&bg), 0, 0., 0.)
    }
}
