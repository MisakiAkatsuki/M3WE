//! Data passes use the camera and deformed geometry of the main draw.
//! Allocate nothing for editing, playback or exports without extra maps.
use super::*;

const FORMAT: gpu::TextureFormat = gpu::TextureFormat::Rgba32Float;
pub(super) const ACTOR_IDS: u32 = 6;

#[test]
#[ignore = "requires a GPU adapter"]
fn surface_maps_follow_visible_cuff_interiors() -> Result<()> {
    // A single-sided sheet viewed from the back, with another actor behind it.
    let mut scene = crate::test_scene::scene();
    scene.actors.push(scene.actors[0].clone());
    let sheet = &mut scene.actors[0].model;
    sheet.indices.reverse();
    for v in &mut sheet.vertices {
        v.normal = Vec3::Z;
    }
    for mat in &mut sheet.materials {
        mat.double_sided = false;
    }
    let mut poses = crate::scene::pose(&scene, 0.);
    for p in &mut poses[1].positions {
        p.z += 5.;
    }
    let mut r = Renderer::new()?;
    r.upload(&[&scene.actors[0].model, &scene.actors[1].model])?;
    let camera = Camera { target: Vec3::Y * 7., distance: -20., ..Default::default() };
    let pixel = 64 * 128 + 68;
    let sample = |r: &mut Renderer| -> Result<_> {
        let image = r.draw(&poses, &camera, 128, 128)?;
        let id = r.surface_map(&poses, 128, 128, 1)?[pixel];
        let depth = r.surface_map(&poses, 128, 128, 0)?[pixel][3];
        Ok((image[pixel * 4], id[0], depth))
    };
    r.style.edges = false;
    let background @ (lit, actor, z) = sample(&mut r)?;
    assert!(lit > 0);
    assert_eq!(actor, 2.);
    assert!((z - 25.).abs() < 0.001);
    r.style.edges = true;
    let (ink, actor, z) = sample(&mut r)?;
    assert!(ink < lit);
    assert_eq!(actor, 1.);
    assert!((z - 20.).abs() < 0.001);
    assert!((r.surface_map(&poses, 128, 128, 4)?[pixel][2] + 1.).abs() < 0.001);
    r.surfaces.push((0, SurfaceOptions { edges: false, ..Default::default() }));
    assert_eq!(sample(&mut r)?, background);

    // A global line override must not turn a one-sided detail into an
    // occluder. Some models layer these details over the skin and eyes.
    for mat in &mut scene.actors[0].model.materials {
        mat.edge = false;
    }
    r.upload(&[&scene.actors[0].model, &scene.actors[1].model])?;
    r.surfaces[0].1 = SurfaceOptions { all_edges: true, ..Default::default() };
    assert_eq!(sample(&mut r)?, background);

    // The override still outlines a visible, front-facing surface.
    let front = &mut scene.actors[1].model;
    for mat in &mut front.materials {
        mat.double_sided = false;
        mat.edge = false;
    }
    poses[0].opacity = 0.;
    let front_pose = &mut poses[1];
    for (p, n) in front_pose.positions.iter().zip(&mut front_pose.normals) {
        *n = Vec3::new(p.x.signum(), 0., -0.25).normalize();
    }
    r.upload(&[&scene.actors[0].model, &scene.actors[1].model])?;
    r.surfaces.clear();
    let plain = r.draw(&poses, &camera, 128, 128)?;
    for fixed_width in [false, true] {
        r.surfaces = vec![(1, SurfaceOptions {
            all_edges: true, fixed_width, width: 20., width_px: 4., ..Default::default()
        })];
        let lined = r.draw(&poses, &camera, 128, 128)?;
        assert_eq!(lined[pixel * 4], plain[pixel * 4]);
        assert!(lined.chunks_exact(4).zip(plain.chunks_exact(4))
            .any(|(a,b)| a[0] < b[0] || a[3] > b[3]));
    }
    Ok(())
}

pub(super) struct Pipelines {
    faces: [gpu::RenderPipeline; 2],
    rear: gpu::RenderPipeline,
    extra: gpu::RenderPipeline,
}
#[derive(Clone, Copy, PartialEq)]
enum Layer { Body, Ink, Coverage, Interior }
pub(super) fn pipelines(src: &PipelineSource, format: gpu::TextureFormat, samples: u32) -> Pipelines {
    let d = &src.device;
    let pipeline = |cull_mode, bias, layer| {
        let interior = layer == Layer::Interior;
        let coverage = layer == Layer::Coverage;
        let mut stencil = gpu::StencilState::default();
        if coverage {
            stencil.write_mask = 1;
            stencil.back.pass_op = gpu::StencilOperation::Replace;
        } else if interior {
            stencil.read_mask = 1;
            stencil.back.compare = gpu::CompareFunction::Equal;
        }
        d.create_render_pipeline(&gpu::RenderPipelineDescriptor {
            label: Some("Surface data"),
            layout: Some(&src.cast_layout),
            vertex: gpu::VertexState {
                module: &src.shader,
                entry_point: Some(if interior { "map_interior" } else { "map_vertex" }),
                buffers: &Vertex::LAYOUT,
                compilation_options: Default::default(),
            },
            fragment: Some(gpu::FragmentState {
                module: &src.shader,
                entry_point: Some("map_fragment"),
                targets: &[Some(gpu::ColorTargetState {
                    format,
                    // Keep discrete actor IDs intact and accumulate only the
                    // fractional foreground coverage of antialiased contours.
                    blend: (layer == Layer::Ink).then_some(gpu::BlendState {
                        color: gpu::BlendComponent::REPLACE,
                        alpha: gpu::BlendComponent::OVER,
                    }),
                    write_mask: if coverage { gpu::ColorWrites::empty() } else { gpu::ColorWrites::ALL },
                })],
                compilation_options: Default::default(),
            }),
            primitive: gpu::PrimitiveState {
                front_face: gpu::FrontFace::Cw,
                cull_mode,
                ..Default::default()
            },
            depth_stencil: Some(gpu::DepthStencilState {
                format: if samples > 1 || format == FORMAT { DEPTH } else { gpu::TextureFormat::Depth32Float },
                depth_write_enabled: !coverage,
                // A coplanar back face must not replace the visible front.
                depth_compare: if interior { gpu::CompareFunction::Less } else { gpu::CompareFunction::LessEqual },
                stencil,
                bias,
            }),
            multisample: gpu::MultisampleState { count: samples, ..Default::default() },
            multiview: None,
            cache: None,
        })
    };
    let standard = |face| pipeline(face, gpu::DepthBiasState::default(), Layer::Body);
    let (one, two) = rayon::join(|| standard(Some(gpu::Face::Back)), || standard(None));
    let back = |layer| pipeline(Some(gpu::Face::Front), gpu::DepthBiasState::default(), layer);
    let (rear, extra) = if format == FORMAT {
        (back(Layer::Coverage), back(Layer::Interior))
    } else {
        (back(Layer::Ink), pipeline(Some(gpu::Face::Back), CONTOUR_BIAS, Layer::Ink))
    };
    Pipelines { faces: [one, two], rear, extra }
}
pub(super) struct Pass {
    extent: gpu::Extent3d,
    color: gpu::Texture,
    view: gpu::TextureView,
    depth: gpu::TextureView,
    staging: gpu::Buffer,
    pitch: u32,
    pipelines: Pipelines,
}
impl Pass {
    fn new(src: &PipelineSource, w: u32, h: u32) -> Result<Self> {
        let d = &src.device;
        let extent = gpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        };
        let pitch = (w * 16).next_multiple_of(gpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let size = u64::from(pitch) * u64::from(h);
        ensure!(
            size <= d.limits().max_buffer_size,
            "マップの解像度がGPUの転送上限を超えています"
        );
        let staging = d.create_buffer(&gpu::BufferDescriptor {
            label: Some("Map readback"),
            size,
            usage: gpu::BufferUsages::MAP_READ | gpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let texture = |format, extra| {
            d.create_texture(&gpu::TextureDescriptor {
                label: Some("Surface map"),
                size: extent,
                mip_level_count: 1,
                sample_count: 1,
                dimension: gpu::TextureDimension::D2,
                format,
                usage: gpu::TextureUsages::RENDER_ATTACHMENT | extra,
                view_formats: &[],
            })
        };
        let color = texture(FORMAT, gpu::TextureUsages::COPY_SRC | gpu::TextureUsages::TEXTURE_BINDING);
        let view = color.create_view(&Default::default());
        let depth = texture(DEPTH, gpu::TextureUsages::empty())
            .create_view(&Default::default());
        let pipelines = pipelines(src, FORMAT, 1);
        Ok(Self {
            extent,
            color,
            view,
            depth,
            staging,
            pitch,
            pipelines,
        })
    }
}

impl Renderer {
    pub(super) fn encode_map(
        &self,
        encoder: &mut gpu::CommandEncoder,
        frame: &gpu::BindGroup,
        poses: &[Pose],
        kind: u32,
        view: &gpu::TextureView,
        depth: &gpu::TextureView,
        pipelines: &Pipelines,
    ) -> Result<()> {
        {
            let mut pass = encoder.begin_render_pass(&gpu::RenderPassDescriptor {
                label: Some("Surface map"),
                color_attachments: &[Some(gpu::RenderPassColorAttachment {
                    view: view,
                    resolve_target: None,
                    ops: gpu::Operations {
                        load: gpu::LoadOp::Clear(gpu::Color::TRANSPARENT),
                        store: gpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(gpu::RenderPassDepthStencilAttachment {
                    view: depth,
                    depth_ops: Some(gpu::Operations {
                        load: gpu::LoadOp::Clear(1.),
                        // The composite reads this same depth surface, directly on the GPU.
                        store: if kind==ACTOR_IDS {gpu::StoreOp::Store} else {gpu::StoreOp::Discard},
                    }),
                    stencil_ops: (kind != ACTOR_IDS).then_some(gpu::Operations {
                        load: gpu::LoadOp::Clear(0),
                        store: gpu::StoreOp::Discard,
                    }),
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_bind_group(0, frame, &[]);
            // Derive the material index from the scene order, independent of
            // transparency sorting, hidden parts, or changes in draw order.
            let mut next = 1u32;
            let bases: Vec<_> = self
                .meshes
                .iter()
                .map(|m| {
                    let base = next;
                    next = next.saturating_add(m.parts.iter().map(|p| p.slot as u32 + 1).max().unwrap_or(0));
                    base
                })
                .collect();
            ensure!(next <= 0x1000000, "マテリアルIDの数が上限を超えています");
            // Draw the bodies first, just as in the beauty pass. A thin
            // contour can cross another part or a different foreground model.
            let layers: &[Layer] = if !self.style.edges {
                &[Layer::Body]
            } else if kind == ACTOR_IDS {
                &[Layer::Body, Layer::Ink]
            } else {
                // Intersect visible ink with the original geometry. An expanded
                // stroke alone has no surface data, and a hidden fold has no ink.
                pass.set_stencil_reference(1);
                &[Layer::Body, Layer::Coverage, Layer::Interior]
            };
            for &layer in layers {
                for &i in &self.draw_indices {
                    let mesh = &self.meshes[i];
                    // Additive light volumes do not occlude the stage in the beauty
                    // pass. Treating them as surfaces would hide the actors in Z.
                    if poses[i].opacity <= 0. || mesh.parts.is_empty() || mesh.surface.additive {
                        continue;
                    }
                    mesh.bind_vertices(&mut pass);
                    pass.set_index_buffer(mesh.indices.slice(..), gpu::IndexFormat::Uint32);
                    for part in &mesh.parts {
                        if part.active[0][3] <= 0. {
                            continue;
                        }
                        if layer != Layer::Body && (part.active[3][2] == 0. || part.active[7][3] <= 0.) {
                            continue;
                        }
                        // Forcing lines must not fill model-authored one-sided details
                        // such as skin and eye overlays.
                        if matches!(layer, Layer::Coverage | Layer::Interior) && (!part.edge || part.double_sided) {
                            continue;
                        }
                        let slot = if kind == ACTOR_IDS {
                            i as u32 + 1
                        } else {
                            bases[i] + part.slot as u32
                        };
                        let id = (kind << 24) | slot;
                        let group = match &part.screen {
                            Some(screen)
                                if self.style.screen_mode == 0
                                    || (self.style.screen_mode == 3
                                        && !self.screen.as_ref().is_some_and(|s| s.movie)) =>
                            {
                                &screen.source
                            }
                            _ => &part.material,
                        };
                        pass.set_bind_group(1, group, &[]);
                        if layer == Layer::Body {
                            pass.set_pipeline(&pipelines.faces[part.double_sided as usize]);
                            pass.draw_indexed(part.indices.clone(), 0, id..id + 1);
                        } else if layer == Layer::Interior {
                            pass.set_pipeline(&pipelines.extra);
                            pass.draw_indexed(part.indices.clone(), 0, id..id + 1);
                        } else {
                            // Actor IDs fit in 16 bits. Reserve the low bit for
                            // the rear fill. The shader culls it at full width.
                            let edge = (7 << 24) | (if layer == Layer::Ink { slot << 1 } else { 0 });
                            let count = part.rear_instances(poses[i].opacity, f32::INFINITY);
                            if count > 0 {
                                pass.set_pipeline(&pipelines.rear);
                                pass.draw_indexed(part.indices.clone(), 0, edge..edge + count);
                            }
                            if layer == Layer::Ink && part.needs_contour(poses[i].opacity) {
                                let fill = (8 << 24) | slot;
                                pass.set_pipeline(&pipelines.extra);
                                pass.draw_indexed(part.indices.clone(), 0, fill..fill + 1);
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }
    pub(super) fn map_texture(&mut self, poses: &[Pose], w: u32, h: u32, kind: u32) -> Result<(gpu::CommandEncoder, gpu::Texture)> {
        if self
            .maps
            .as_ref()
            .is_none_or(|m| m.extent.width != w || m.extent.height != h)
        {
            self.maps = Some(Pass::new(&self.pipeline_source, w, h)?);
        }
        let maps = self.maps.as_ref().unwrap();
        let frame = &self
            .output
            .as_ref()
            .context("マップ用のカメラがありません")?
            .target
            .frame_group;
        let mut encoder = self.device.create_command_encoder(&Default::default());
        self.encode_map(
            &mut encoder,
            frame,
            poses,
            kind,
            &maps.view,
            &maps.depth,
            &maps.pipelines,
        )?;
        Ok((encoder, maps.color.clone()))
    }
    pub(crate) fn surface_map(&mut self, poses: &[Pose], w: u32, h: u32, kind: u32) -> Result<Vec<[f32; 4]>> {
        let (mut encoder, color) = self.map_texture(poses, w, h, kind)?;
        let maps = self.maps.as_ref().unwrap();
        encoder.copy_texture_to_buffer(
            color.as_image_copy(),
            gpu::TexelCopyBufferInfo {
                buffer: &maps.staging,
                layout: gpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(maps.pitch),
                    rows_per_image: None,
                },
            },
            maps.extent,
        );
        let submitted = self.queue.submit([encoder.finish()]);
        let slice = maps.staging.slice(..);
        let (send, recv) = mpsc::channel();
        slice.map_async(gpu::MapMode::Read, move |status| {
            let _ = send.send(status);
        });
        self.device.poll(gpu::Maintain::WaitForSubmissionIndex(submitted));
        recv.recv().context("マップを取得できません")??;
        let mut out = Vec::with_capacity(w as usize * h as usize);
        {
            let data = slice.get_mapped_range();
            for row in data.chunks_exact(maps.pitch as usize) {
                out.extend_from_slice(bytemuck::cast_slice(&row[..w as usize * 16]));
            }
        }
        maps.staging.unmap();
        Ok(out)
    }
}
