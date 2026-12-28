//! Inline DXR on the very same D3D12 device and queue used by the viewer.
//! The regular renderer remains the owner of deformation, materials and color.
use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ReflectionTarget {
    #[default]
    Floor,
    Stage,
    All,
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DxrStyle {
    pub reflections: bool,
    pub strength: f32,
    pub target: ReflectionTarget,
    /// Angular radius of the emitter, as a tangent. Zero keeps a hard edge.
    pub spread: f32,
    pub samples: u8,
}
impl Default for DxrStyle {
    fn default() -> Self {
        Self {
            reflections: false,
            strength: 0.4,
            target: ReflectionTarget::Floor,
            spread: 0.015,
            samples: 4,
        }
    }
}
impl DxrStyle {
    pub fn enabled(self) -> bool {
        self.reflections && self.strength > 0.
    }
}

pub(super) struct State {
    pub supported: bool,
    live: bool,
    #[cfg(m3we_dxr)]
    gpu: Option<native::Hardware>,
}
impl State {
    pub fn new(device: &gpu::Device, live: bool) -> Self {
        #[cfg(m3we_dxr)]
        let supported = native::supported(device);
        #[cfg(not(m3we_dxr))]
        let supported = {
            let _ = device;
            false
        };
        Self {
            supported,
            live,
            #[cfg(m3we_dxr)]
            gpu: None,
        }
    }
    pub fn clear(&mut self) {
        #[cfg(m3we_dxr)]
        {
            self.gpu = None;
        }
    }
    pub fn trace(&mut self, request: Request<'_>) -> Result<Option<gpu::TextureView>> {
        #[cfg(m3we_dxr)]
        {
            ensure!(
                self.supported,
                "このGPUでは DirectX 12 のレイトレーシングを利用できません"
            );
            let interactive=self.live && !request.readback;
            self.gpu
                .get_or_insert_with(Default::default)
                .trace(request, interactive)
        }
        #[cfg(not(m3we_dxr))]
        {
            let _ = (request, self.live);
            Ok(None)
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ScreenSource {
    None,
    Camera,
    Movie,
}

#[cfg_attr(not(m3we_dxr), allow(dead_code))]
pub(super) struct Request<'a> {
    pub source: &'a PipelineSource,
    pub queue: &'a gpu::Queue,
    pub encoder: &'a mut gpu::CommandEncoder,
    pub meshes: &'a [Mesh],
    pub poses: &'a [Pose],
    pub frame: &'a Frame,
    pub frame_group: &'a gpu::BindGroup,
    pub extent: gpu::Extent3d,
    pub style: DxrStyle,
    pub flags: u32,
    pub casters: ShadowCasters,
    pub upload_pose: bool,
    pub readback: bool,
    pub screen: ScreenSource,
}

#[cfg(m3we_dxr)]
mod native {
    use super::*;
    use dxwin::{Win32::Graphics::Direct3D12::ID3D12Resource, core::Interface};
    use std::{
        ffi::c_void,
        ptr::{NonNull, null_mut},
    };

    #[repr(C)]
    #[derive(Clone, Copy, PartialEq)]
    struct Geometry {
        vertices: u32,
        count: u32,
        indices: u32,
        elements: u32,
    }
    #[repr(C)]
    struct Constants {
        inv: [[f32; 4]; 4],
        eye: [f32; 4],
        forward: [f32; 4],
        resolution: [u32; 4],
        scene: [u32; 4],
        mirror: [f32; 4],
        filter_settings: [f32; 4],
    }
    #[repr(C)]
    #[derive(Clone, Copy, Pod, Zeroable)]
    struct Material {
        offsets: [u32; 4],
        diffuse: [f32; 4],
        ambient: [f32; 4],
        tint: [f32; 4],
        add: [f32; 4],
        specular: [f32; 4],
        maps: [u32; 4],
        toon_tint: [f32; 4],
        toon_add: [f32; 4],
        sphere_tint: [f32; 4],
        sphere_add: [f32; 4],
    }
    const _: () = assert!(
        size_of::<Geometry>() == 16
            && size_of::<Constants>() == 160
            && size_of::<Material>() == 176
            && size_of::<Vertex>() == 28
            && size_of::<SurfaceVertex>() == 24
            && crate::rig::LIGHTS == 8
    );

    unsafe extern "C" {
        fn m3we_dxr_supported(device: *mut c_void) -> i32;
        fn m3we_dxr_open(
            device: *mut c_void,
            queue: *mut c_void,
            dxil: *const u8,
            bytes: usize,
            in_size: u64,
            out_size: u64,
            context: *mut *mut c_void,
            input: *mut *mut c_void,
            output: *mut *mut c_void,
        ) -> i32;
        fn m3we_dxr_run(
            ctx: *mut c_void,
            parts: *const Geometry,
            count: u32,
            params: *const Constants,
            rebuild: u32,
        ) -> i32;
        fn m3we_dxr_close(ctx: *mut c_void);
    }
    pub(super) fn supported(device: &gpu::Device) -> bool {
        // SAFETY: the feature query only borrows the live device for this callback.
        unsafe {
            device.as_hal::<gpu::hal::api::Dx12, _, _>(|native| {
                native.is_some_and(|d| m3we_dxr_supported(d.raw_device().as_raw()) != 0)
            })
        }
    }

    struct NativeContext(NonNull<c_void>);
    // SAFETY: D3D12 objects are free-threaded. Mutation of a command list is
    // serialized through &mut Renderer and its allocator fence in dxr.cpp.
    unsafe impl Send for NativeContext {}
    unsafe impl Sync for NativeContext {}
    impl Drop for NativeContext {
        fn drop(&mut self) {
            // SAFETY: we own this pointer. Destruction waits on the last DXR submission.
            unsafe { m3we_dxr_close(self.0.as_ptr()) };
        }
    }

    // The first instance of each draw selects the matching binding in
    // stage.wgsl. One source image can serve several different purposes.
    #[derive(Clone, Copy, PartialEq, Eq, Hash)]
    #[repr(u32)]
    enum Plane {
        Paint = 0,
        Ramp = 1,
        Sphere = 2,
    }

    #[derive(Default)]
    struct Tiles<'a> {
        slots: std::collections::HashMap<(&'a gpu::TextureView, Plane), u32>,
        draws: Vec<(gpu::BindGroup, Plane)>,
    }

    impl<'a> Tiles<'a> {
        fn slot(&mut self, view: &'a gpu::TextureView, group: &gpu::BindGroup, plane: Plane) -> u32 {
            *self.slots.entry((view, plane)).or_insert_with(|| {
                self.draws.push((group.clone(), plane));
                self.draws.len() as u32
            })
        }
    }

    struct Buffers {
        native: NativeContext,
        input: gpu::Buffer,
        output: gpu::Buffer,
        parts: Vec<Geometry>,
        sources: Vec<gpu::Buffer>,
        atlas_key: Option<(u64, u32, u32)>,
        materials: Vec<(gpu::BindGroup, Plane)>,
        screen_tile: Option<gpu::Texture>,
    }

    impl Buffers {
        fn open(device: &gpu::Device, bytes: u64, pixels: u64) -> Result<Self> {
            let mut ctx = null_mut();
            let mut input = null_mut();
            let mut output = null_mut();
            let shader = include_bytes!(concat!(env!("OUT_DIR"), "/dxr.dxil"));
            // SAFETY: open AddRefs the device and queue supplied by the same HAL
            // callback. Handle import must happen *after* releasing the HAL lock.
            let hr = unsafe {
                device.as_hal::<gpu::hal::api::Dx12, _, _>(|native| {
                    native.map_or(-1, |d| {
                        m3we_dxr_open(
                            d.raw_device().as_raw(),
                            d.raw_queue().as_raw(),
                            shader.as_ptr(),
                            shader.len(),
                            bytes,
                            pixels,
                            &mut ctx,
                            &mut input,
                            &mut output,
                        )
                    })
                })
            };
            ensure!(hr >= 0, "DXR の初期化に失敗しました (0x{hr:08X})");
            let native = NativeContext(NonNull::new(ctx).context("DXR を開始できません")?);
            // SAFETY: open returns one owned COM reference per committed buffer.
            // The creating device zero-initializes both resources. Only transfer
            // operations are exposed to wgpu, whose submissions bracket DXR.
            let import = |ptr, size, usage, label| unsafe {
                let handle = ID3D12Resource::from_raw(ptr);
                let raw = gpu::hal::dx12::Device::buffer_from_raw(handle, size);
                device.create_buffer_from_hal::<gpu::hal::api::Dx12>(
                    raw,
                    &gpu::BufferDescriptor {
                        label: Some(label),
                        size,
                        usage,
                        mapped_at_creation: false,
                    },
                )
            };
            let input = import(input, bytes, gpu::BufferUsages::COPY_DST, "DXR posed scene");
            let output = import(
                output,
                pixels,
                gpu::BufferUsages::COPY_SRC,
                "DXR per-pixel result",
            );
            Ok(Self {
                native,
                input,
                output,
                parts: vec![],
                sources: vec![],
                atlas_key: None,
                materials: vec![],
                screen_tile: None,
            })
        }
        fn run(&mut self, parts: &[Geometry], params: &Constants, build: bool) -> Result<()> {
            // SAFETY: dispatch only borrows the Rust parameter blocks synchronously.
            // The renderer exclusively owns both native streams until queue submission.
            let hr = unsafe {
                m3we_dxr_run(
                    self.native.0.as_ptr(),
                    parts.as_ptr(),
                    parts.len() as u32,
                    params,
                    build as u32,
                )
            };
            ensure!(hr >= 0, "DXR の描画に失敗しました (0x{hr:08X})");
            Ok(())
        }
    }

    #[derive(Default)]
    pub(super) struct Hardware {
        buffers: Option<Buffers>,
        image: Option<(gpu::Texture, gpu::TextureView)>,
        atlas: Option<gpu::RenderPipeline>,
    }

    fn new_pipeline(src: &PipelineSource) -> gpu::RenderPipeline {
        src.device
            .create_render_pipeline(&gpu::RenderPipelineDescriptor {
                label: Some("DXR material tiles"),
                layout: Some(&src.cast_layout),
                vertex: gpu::VertexState {
                    module: &src.shader,
                    entry_point: Some("atlas_vertex"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(gpu::FragmentState {
                    module: &src.shader,
                    entry_point: Some("atlas_fragment"),
                    compilation_options: Default::default(),
                    targets: &[Some(gpu::ColorTargetState {
                        format: gpu::TextureFormat::Rgba8Unorm,
                        blend: None,
                        write_mask: gpu::ColorWrites::ALL,
                    })],
                }),
                multiview: None,
                cache: None,
            })
    }
    fn pack_atlas(
        src: &PipelineSource,
        encoder: &mut gpu::CommandEncoder,
        pipeline: &gpu::RenderPipeline,
        group: &gpu::BindGroup,
        tiles: &[(gpu::BindGroup, Plane)],
        target: &mut Buffers,
        (offset, side, tile): (u64, u32, u32),
        screen_only: bool,
    ) {
        let edge = if screen_only { tile } else { side };
        let size = gpu::Extent3d {
            width: edge,
            height: edge,
            depth_or_array_layers: 1,
        };
        let make_image = || texture(
            &src.device,
            "DXR material atlas",
            size,
            gpu::TextureFormat::Rgba8Unorm,
            1,
            gpu::TextureUsages::COPY_SRC | gpu::TextureUsages::RENDER_ATTACHMENT,
        );
        let image = if screen_only {
            if target.screen_tile.as_ref().is_none_or(|t| t.size() != size) {
                target.screen_tile = Some(make_image());
            }
            target.screen_tile.as_ref().unwrap().clone()
        } else {
            make_image()
        };
        let view = image.create_view(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&gpu::RenderPassDescriptor {
                label: Some("DXR material atlas"),
                color_attachments: &[Some(gpu::RenderPassColorAttachment {
                    view: &view,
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
            pass.set_bind_group(0, group, &[]);
            let cols = side / tile;
            for (i, (m, plane)) in tiles.iter().enumerate() {
                let n = i as u32;
                pass.set_viewport(
                    ((n % cols) * tile) as f32,
                    ((n / cols) * tile) as f32,
                    tile as f32,
                    tile as f32,
                    0.,
                    1.,
                );
                pass.set_bind_group(1, m, &[]);
                let plane = *plane as u32;
                pass.draw(0..3, plane..plane + 1);
            }
        }
        encoder.copy_texture_to_buffer(
            image.as_image_copy(),
            gpu::TexelCopyBufferInfo {
                buffer: &target.input,
                layout: gpu::TexelCopyBufferLayout {
                    offset,
                    bytes_per_row: Some(4 * side),
                    rows_per_image: Some(side),
                },
            },
            size,
        );
    }

    // Keep GPU ray data bounded on large exports. Supersampling the beauty image
    // should not cause an allocation proportional to the square of the AA scale.
    fn output_extent(size: gpu::Extent3d, live: bool, limit: u64) -> gpu::Extent3d {
        let cap = (limit / 16).min(4096 * 2160);
        // Small editor views can use a ray for every visible pixel. As the
        // viewport grows, keep roughly 720p worth of rays until the previous
        // half-resolution path provides more detail. Respect row alignment.
        if live {
            let area = f64::from(size.width) * f64::from(size.height);
            let scale = ((1280. * 720.) / area.max(1.)).sqrt().clamp(0.5, 1.);
            let width = (f64::from(size.width) * scale).ceil().max(1.) as u32;
            let height = (f64::from(size.height) * scale).ceil().max(1.) as u32;
            if u64::from(width.next_multiple_of(16)) * u64::from(height) <= cap {
                return gpu::Extent3d { width, height, ..size };
            }
        }
        let mut factor = if live { 2 } else { 1 };
        loop {
            let w = size.width.div_ceil(factor);
            let h = size.height.div_ceil(factor);
            if w.next_multiple_of(16) as u64 * h as u64 <= cap {
                return gpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                };
            }
            factor += 1;
        }
    }
    fn visible(mesh: &Mesh, pose: &Pose) -> bool {
        pose.opacity > 0. && !mesh.surface.additive && !mesh.vertices.is_empty()
    }
    // X accessories can use a translucent, entirely self-lit sheet as
    // projected light. It belongs in the raster blend over the receiver,
    // not in the acceleration structure as a second mirror above the floor.
    fn projected_light(part: &Part) -> bool {
        let a = &part.active;
        if a[3][0] <= 0.5 || part.cast_shadow || a[0][3] >= 0.999
            // A sphere-mapped object (e.g. translucent ice) can be as bright as
            // a light. Keep its geometry even when its sphere map is toggled off.
            || part.screen.is_some() || part.original[1][3] > 0.
            // MMD can now shade highlights on translucent projected lights in the raster pass.
            || (a[0][3] >= 0.99 && a[2][3] > 0. && a[2][..3].iter().any(|&s| s > 0.))
        {
            return false;
        }
        let emission = &a[1][..3];
        emission.iter().any(|&v| v > 0.)
            && emission.iter().zip(&a[0][..3]).all(|(e, d)| e >= d)
    }
    fn drawn(part: &Part) -> bool {
        part.active[0][3] > 0. && part.indices.len() >= 3 && !projected_light(part)
    }
    impl Hardware {
        pub(super) fn trace(
            &mut self,
            req: Request<'_>,
            live: bool,
        ) -> Result<Option<gpu::TextureView>> {
            let Request {
                source,
                queue,
                encoder,
                meshes,
                poses,
                frame,
                frame_group,
                extent,
                style,
                flags: effects,
                casters,
                upload_pose,
                readback:_,
                screen: screen_source,
            } = req;
            let device = &source.device;
            let limit = device.limits().max_buffer_size.min(u32::MAX as u64);
            let count = meshes
                .iter()
                .zip(poses)
                .filter(|(m, p)| visible(m, p))
                .map(|(m, _)| m.parts.iter().filter(|p| drawn(p)).count())
                .sum::<usize>();
            if count == 0 {
                self.buffers = None;
                return Ok(None);
            }
            ensure!(count <= 65536, "DXR で扱える材質は 65,536 個までです");
            let mut cursor = (256 + count as u64 * size_of::<Material>() as u64).next_multiple_of(256);
            let mut geometry = Vec::with_capacity(count);
            let mut materials = Vec::with_capacity(count);
            // A material may share its paint with many other parts or models.
            // Reserve zero for white so untextured parts cost no atlas space.
            let mut tiles = Tiles::default();
            let reflections = effects & 1 != 0;
            // The camera/movie feed changes every frame. Give it the
            // first tile, independent of an optional screen.bmp on disk.
            let live_screen = screen_source != ScreenSource::None;
            let feed = if reflections && live_screen {
                meshes.iter().zip(poses).filter(|(m, p)| visible(m, p))
                    .flat_map(|(m, _)| &m.parts)
                    .find(|part| drawn(part) && part.screen.is_some() && part.active[8][1] < 0.5)
                    .and_then(|part| match screen_source {
                        ScreenSource::Camera => Some(&part.screen.as_ref()?.inner),
                        ScreenSource::Movie => Some(&part.material),
                        ScreenSource::None => None,
                    })
            } else {
                None
            };
            if let Some(group) = feed {
                tiles.draws.push((group.clone(), Plane::Paint));
            }
            let mut streams = Vec::with_capacity(meshes.len() * 3);
            let mut reflective = false;
            for (actor, (mesh, pose)) in meshes.iter().zip(poses).enumerate() {
                if !visible(mesh, pose) || !mesh.parts.iter().any(drawn) {
                    continue;
                }
                let vertices = cursor;
                let uv = vertices + mesh.vertex_buffer.size();
                let indices = uv + mesh.surface_buffer.size();
                cursor = indices + mesh.indices.size();
                ensure!(
                    cursor <= limit,
                    "DXR に必要な頂点データがGPUの上限を超えています"
                );
                streams.extend([
                    mesh.vertex_buffer.clone(),
                    mesh.surface_buffer.clone(),
                    mesh.indices.clone(),
                ]);
                for part in mesh.parts.iter().filter(|part| drawn(part)) {
                    let a = &part.active;
                    let screen = live_screen && part.screen.is_some() && a[8][1] < 0.5;
                    let paint = part.paint.as_ref().filter(|p| {
                        !screen && a[8][1] < 0.5 && (reflections || p.has_alpha)
                    });
                    let tile = if screen && feed.is_some() {
                        1
                    } else {
                        paint.map_or(0, |image| {
                            let group = part.screen.as_ref().map_or(&part.material, |s| &s.source);
                            tiles.slot(&image.view, group, Plane::Paint)
                        })
                    };
                    let toon = a[8][3] > 0.5;
                    let is_x = a[3][0] > 0.5 && !toon;
                    let ramp = if reflections && toon && a[8][0] > 0.5 {
                        tiles.slot(&part.ramp_view, &part.material, Plane::Ramp)
                    } else {
                        0
                    };
                    let sphere = if reflections && a[1][3] > 0. {
                        tiles.slot(&part.sphere_view, &part.material, Plane::Sphere)
                    } else {
                        0
                    };
                    let stage = mesh.accessory || a[3][0] < 0.;
                    let mirror = stage || style.target == ReflectionTarget::All;
                    reflective |= mirror;
                    let casts = pose.cast && part.screen.is_none() && casters.includes(actor, mesh);
                    // The resolve also sees the same one-based actor ID in
                    // Material.accessory.y. Reject rays from other actors,
                    // even at a contact where the view depths coincide.
                    let flags = ((a[3][1] as u32) << 16)
                        | mirror as u32
                        | (((a[8][1] < 0.5) as u32) << 1)
                        | ((part.double_sided as u32) << 2)
                        | (((casts && part.cast_shadow) as u32) << 3)
                        | (((a[3][3] > 0.5 && a[1][3] >= 0.) as u32) << 4)
                        | (((casts && part.cast_ground && mesh.ground_shadow) as u32) << 5)
                        | ((paint.is_some_and(|p| p.has_alpha) as u32) << 6)
                        | ((is_x as u32) << 8)
                        | ((toon as u32) << 9)
                        | (((sphere != 0 && a[1][3] > 2.5) as u32) << 10);
                    let offset = indices as u32 + 4 * part.indices.start;
                    geometry.push(Geometry {
                        vertices: vertices as u32,
                        count: mesh.vertices.len() as u32,
                        indices: offset,
                        elements: part.indices.len() as u32 / 3 * 3,
                    });
                    // The posed stream uses one visibility value per model.
                    // Pass it once instead of interpolating identical values
                    // at every candidate triangle of every secondary ray.
                    let mut diffuse = a[0];
                    diffuse[3] *= pose.opacity.clamp(0., 1.);
                    let mut ambient = a[1];
                    ambient[3] = tile as f32;
                    materials.push(Material {
                        offsets: [vertices as u32, offset, uv as u32, flags],
                        diffuse,
                        ambient,
                        tint: a[4],
                        add: a[9],
                        specular: a[2],
                        maps: [ramp, sphere, a[1][3] as u32, 0],
                        toon_tint: a[6],
                        toon_add: a[11],
                        sphere_tint: a[5],
                        sphere_add: a[10],
                    });

                }
            }
            if !reflective && effects & 2 == 0 {
                self.buffers = None;
                return Ok(None);
            }
            let offset = cursor.next_multiple_of(256);
            let groups = tiles.draws;
            let cols = (groups.len().max(1) as f64).sqrt().ceil() as u32;
            let (side, tile) = [512u32, 256, 128, 64, 32, 16, 8]
                .into_iter()
                .map(|tile| ((cols * tile).next_multiple_of(64), tile))
                .find(|&(s, _)| {
                    s <= 4096
                        && s <= device.limits().max_texture_dimension_2d
                        && offset + 4 * s as u64 * s as u64 <= limit
                })
                .context("DXR の材質データがGPUの上限を超えています")?;
            let bytes = offset + 4 * side as u64 * side as u64;
            let size = output_extent(extent, live, limit);
            let row = (16 * size.width).next_multiple_of(256);
            let pixels = row as u64 * size.height as u64;
            if self
                .buffers
                .as_ref()
                .is_none_or(|b| b.input.size() < bytes || b.output.size() < pixels)
            {
                self.buffers = None;
                let grow = |v: u64| v.next_multiple_of(4 << 20).min(limit & !255);
                self.buffers = Some(Buffers::open(device, grow(bytes), grow(pixels))?);
            }
            let b = self.buffers.as_mut().unwrap();
            if self.image.as_ref().is_none_or(|(t, _)| t.size() != size) {
                let tex = texture(
                    device,
                    "DXR visibility",
                    size,
                    gpu::TextureFormat::Rgba32Uint,
                    1,
                    gpu::TextureUsages::COPY_DST | gpu::TextureUsages::TEXTURE_BINDING,
                );
                let view = tex.create_view(&Default::default());
                self.image = Some((tex, view));
            }
            let (target, view) = self.image.as_ref().unwrap();
            let mut lights = [[0f32; 4]; 16];
            lights[0] = frame.light_ray;
            lights[0][3] = 1.;
            lights[1..8].copy_from_slice(&frame.sources);
            lights[8] = frame.light_color;
            lights[9..].copy_from_slice(&frame.colors);
            queue.write_buffer(&b.input, 0, bytemuck::cast_slice(&lights));
            queue.write_buffer(&b.input, 256, bytemuck::cast_slice(&materials));
            let rebuild = upload_pose || b.parts != geometry || b.sources != streams;
            if rebuild {
                let mut dst = geometry[0].vertices as u64;
                for buffer in &streams {
                    encoder.copy_buffer_to_buffer(buffer, 0, &b.input, dst, buffer.size());
                    dst += buffer.size();
                }
            }
            let key = (offset, side, tile);
            let bake = b.atlas_key != Some(key) || groups != b.materials;
            if bake && !groups.is_empty() || feed.is_some() {
                let pipeline = self.atlas.get_or_insert_with(|| new_pipeline(source));
                pack_atlas(
                    source,
                    encoder,
                    pipeline,
                    frame_group,
                    if bake { &groups } else { &groups[..1] },
                    b,
                    key,
                    !bake,
                );
            }
            let forward = Vec3::from_slice(&frame.right).cross(Vec3::from_slice(&frame.up));
            let params = Constants {
                inv: Mat4::from_cols_array_2d(&frame.world_to_clip)
                    .as_dmat4()
                    .inverse()
                    .as_mat4()
                    .to_cols_array_2d(),
                eye: frame.eye,
                // Perspective clip w equals view depth. Orthographic
                // projections keep w=1 at every receiver.
                forward: forward.extend(
                    frame.world_to_clip[..3].iter().map(|c| c[3] * c[3]).sum::<f32>().round()
                ).to_array(),
                resolution: [size.width, size.height, row, side],
                scene: [offset as u32, tile, effects, frame.light_count[0] + 1],
                mirror: [
                    style.strength.clamp(0., 1.),
                    if style.target == ReflectionTarget::Floor {
                        0.65
                    } else {
                        -1.
                    },
                    300.,
                    0.008,
                ],
                filter_settings: [
                    style.spread.clamp(0., 0.1),
                    if style.spread <= 0. {
                        1.
                    } else if live {
                        2.
                    } else {
                        style.samples.clamp(2, 16) as f32
                    },
                    // For interactive targets, integrate the
                    // two opposite corners of each pixel there. At export
                    // scale 2 or higher the final resolve already does this.
                    if live {
                        2.
                    } else if size.height as f32 <= frame.output_pixels[1] * 1.5 {
                        4.
                    } else {
                        1.
                    },
                    frame.shadow_params[2],
                ],
            };
            // Skinning and texture reads finish on this queue before DXR; the next
            // submit copies the result straight into the raster shader's texture.
            let uploads =
                std::mem::replace(encoder, device.create_command_encoder(&Default::default()));
            queue.submit([uploads.finish()]);
            b.run(&geometry, &params, rebuild)?;
            if rebuild {
                b.parts = geometry;
                b.sources = streams;
            }
            if bake {
                b.materials = groups;
                b.atlas_key = Some(key);
            }
            encoder.copy_buffer_to_texture(
                gpu::TexelCopyBufferInfo {
                    buffer: &b.output,
                    layout: gpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(row),
                        rows_per_image: Some(size.height),
                    },
                },
                target.as_image_copy(),
                size,
            );
            Ok(Some(view.clone()))
        }
    }
}
