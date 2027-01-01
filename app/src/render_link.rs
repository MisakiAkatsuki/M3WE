//! Offscreen image retained on the renderer's device for the AE worker.
use super::*;
use std::sync::OnceLock;

#[derive(Default)]
pub(super) struct Conversions {
    display: OnceLock<gpu::RenderPipeline>,
    floating: OnceLock<gpu::RenderPipeline>,
}

#[derive(Clone)]
pub(crate) struct Image {
    pub device: gpu::Device,
    pub queue: gpu::Queue,
    pub texture: gpu::Texture,
    convert: Arc<Conversions>,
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
        let texture = if let Some(scene) = &output.target.float_scene {
            scene.result()
        } else {
            output.reduction.as_ref().map_or(&output.target.resolved, |pass| &pass.output)
        };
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

fn pipeline(device: &gpu::Device, format: gpu::TextureFormat) -> gpu::RenderPipeline {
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
            targets: &[Some(format.into())],
            compilation_options: gpu::PipelineCompilationOptions {
                constants: &std::collections::HashMap::from([
                    ("float_color".to_owned(), f64::from(format == resolve::FLOAT_COLOR)),
                ]),
                ..Default::default()
            },
        }),
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        multiview: None,
        cache: None,
    })
}

impl Image {
    fn output(&self, format: gpu::TextureFormat) -> Self {
        let texture = texture(
            &self.device,
            "Link result",
            self.texture.size(),
            format,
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
        // Only color operations on an FX input need the wider intermediate.
        // Data passes and the image returned to the host stay byte-encoded.
        let wide = self.texture.format() == resolve::FLOAT_COLOR && matches!(mode, 18..=20 | 26..=28);
        let (format, cache) = if wide {
            (resolve::FLOAT_COLOR, &self.convert.floating)
        } else {
            (COLOR, &self.convert.display)
        };
        let out = self.output(format);
        let pipe = cache.get_or_init(|| pipeline(&self.device, format));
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
        let out = self.output(self.texture.format());
        let mut encoder = self.device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_texture(
            self.texture.as_image_copy(),
            out.texture.as_image_copy(),
            self.texture.size(),
        );
        self.queue.submit([encoder.finish()]);
        out
    }
    #[cfg(feature="mme-runtime")]
    pub(crate) fn fx_straight(&self)->Result<Self>{
        self.transform(20,None,0,0.,0.)
    }

    #[cfg(feature="mme-runtime")]
    pub(crate) fn fx_result(
        &self,
        coverage: &Self,
        alpha: bool,
        overlay: bool,
        layout: crate::export::PixelLayout,
    ) -> Result<Self> {
        use crate::export::PixelLayout;
        let mode = match layout {
            PixelLayout::Float => {
                ensure!(self.texture.format() == resolve::FLOAT_COLOR, "Expected a floating-point FX result");
                if alpha { 27 + u32::from(overlay) } else { 26 }
            }
            PixelLayout::Straight if alpha => 24 + u32::from(overlay),
            _ if alpha => 22 + u32::from(overlay),
            _ => 21,
        };
        self.transform(mode, Some(coverage), 0, 0., 0.)
    }

    pub(crate) fn dissolve(&self, prior: &Self, weight: f32) -> Result<Self> {
        self.transform(18, Some(prior), (weight * 256.).round() as u32, 0., 0.)
    }
    // The decoded background is an input asset. The rendered foreground
    // never goes back to the host for the premultiplied alpha operation.
    pub(crate) fn over(&self, bgr: &[u8]) -> Result<Self> {
        let bg = self.output(COLOR);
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

#[cfg(all(test, feature = "mme-runtime"))]
#[test]
#[ignore = "requires a GPU"]
fn fx_range_and_alpha() -> Result<()> {
    use crate::export::PixelLayout;
    use exr::prelude::f16;

    // Same highlight at half coverage, at the faint edge of a dissolve,
    // and below the last representable step in a transparent PNG.
    let gpu = Renderer::new()?;
    let black = gpu.link_fill((3, 1), gpu::Color::TRANSPARENT);
    let src = black.output(resolve::FLOAT_COLOR);
    let data: Vec<u16> = [0.5, 1.0 / 256.0, 1.0 / 1024.0].into_iter()
        .flat_map(|a| [2.0 * a, 0.5 * a, 0.25 * a, a])
        .map(|v| f16::from_f32(v).to_bits()).collect();
    src.queue.write_texture(src.texture.as_image_copy(), bytemuck::cast_slice(&data),
        Default::default(), src.texture.size());
    let read = |image: &Image| -> Result<Vec<u8>> {
        let n = if image.texture.format() == COLOR { 12 } else { 24 };
        let buf = Output::staging_buffer(&image.device, n);
        let mut enc = image.device.create_command_encoder(&Default::default());
        enc.copy_texture_to_buffer(image.texture.as_image_copy(),
            gpu::TexelCopyBufferInfo { buffer: &buf, layout: Default::default() },
            image.texture.size());
        let done = image.queue.submit([enc.finish()]);
        let (tx, rx) = mpsc::channel();
        buf.slice(..).map_async(gpu::MapMode::Read, move |r| { let _ = tx.send(r); });
        image.device.poll(gpu::Maintain::WaitForSubmissionIndex(done));
        rx.recv()??;
        let result = buf.slice(..).get_mapped_range().to_vec();
        buf.unmap();
        Ok(result)
    };
    let linear = src.fx_straight()?;
    let png = read(&linear.fx_result(&src, true, false, PixelLayout::Straight)?)?;
    assert_eq!(&png[..3], &png[4..7]);
    assert_eq!([png[0], png[2], png[3], png[7]], [64, 255, 128, 1]);
    assert_eq!(&png[8..], &[0; 4]);
    let exr = read(&linear.fx_result(&src, true, false, PixelLayout::Float)?)?;
    let colors: Vec<_> = exr.chunks_exact(2)
        .map(|p| f16::from_le_bytes([p[0], p[1]]).to_f32()).collect();
    assert_eq!(&colors[8..], &[2., 0.5, 0.25, 1. / 1024.]);
    let mixed = src.over(&[255; 9])?.dissolve(&black, 0.5)?;
    let values = read(&mixed)?;
    // ((2 * 0.5) + (1 - 0.5)) * 0.5 = 0.75, not 0.5.
    assert_eq!(f16::from_le_bytes([values[0], values[1]]).to_f32(), 0.75);
    Ok(())
}
