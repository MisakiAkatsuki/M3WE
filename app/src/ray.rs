//! Experimental self-occlusion for PMX and PMD preview. A small stackless BVH
//! keeps this path available to the same wgpu devices as regular deformation.
//! It is not a screen-space filter and does not require hardware ray queries.
use super::*;
use crate::motion::Scene;

#[derive(Clone)]
pub(super) struct Kernels {
    layout: gpu::BindGroupLayout,
    refit: gpu::ComputePipeline,
    root: gpu::ComputePipeline,
    trace: gpu::ComputePipeline,
}

impl Kernels {
    fn new(device: &gpu::Device) -> Result<Self> {
        device.push_error_scope(gpu::ErrorFilter::Validation);
        let shader = device.create_shader_module(gpu::ShaderModuleDescriptor {
            label: Some("Ray traced self-occlusion"),
            source: gpu::ShaderSource::Wgsl(include_str!("ray.wgsl").into()),
        });
        let slot = |binding, ty| gpu::BindGroupLayoutEntry {
            binding,
            visibility: gpu::ShaderStages::COMPUTE,
            ty: gpu::BindingType::Buffer { ty, has_dynamic_offset: false, min_binding_size: None },
            count: None,
        };
        use gpu::BufferBindingType::{Storage, Uniform};
        let layout = device.create_bind_group_layout(&gpu::BindGroupLayoutDescriptor {
            label: Some("Model ray query"),
            entries: &[
                slot(0, Storage { read_only: true }),
                slot(1, Storage { read_only: true }),
                slot(2, Storage { read_only: false }),
                slot(3, Storage { read_only: false }),
                slot(4, Uniform),
            ],
        });
        let compute = device.create_pipeline_layout(&gpu::PipelineLayoutDescriptor {
            label: Some("Occlusion"), bind_group_layouts: &[&layout], push_constant_ranges: &[],
        });
        let kernel = |entry| device.create_compute_pipeline(&gpu::ComputePipelineDescriptor {
            label: Some(entry), layout: Some(&compute), module: &shader, entry_point: Some(entry),
            compilation_options: Default::default(), cache: None,
        });
        let refit = kernel("refit");
        let root = kernel("root_bounds");
        let trace = kernel("ambient");
        if let Some(e) = pollster::block_on(device.pop_error_scope()) {
            anyhow::bail!("レイトレーシングを開始できません。{e}");
        }
        Ok(Self { layout, refit, root, trace })
    }

    pub(super) fn encode(&self, meshes: &[Mesh], encoder: &mut gpu::CommandEncoder) {
        let mut pass = encoder.begin_compute_pass(&gpu::ComputePassDescriptor {
            label: Some("Refit and trace"), timestamp_writes: None,
        });
        for data in meshes.iter().filter_map(|mesh| mesh.rays.as_ref()) {
            pass.set_bind_group(0, &data.group, &[]);
            pass.set_pipeline(&self.refit);
            let mut groups = data.leaves/64;
            while groups > 0 {
                pass.dispatch_workgroups(groups,1,1);
                groups /= 2;
            }
            pass.set_pipeline(&self.root);
            pass.dispatch_workgroups(1,1,1);
            pass.set_pipeline(&self.trace);
            pass.dispatch_workgroups(data.vertices.div_ceil(64),1,1);
        }
    }
}

struct Triangle {
    ids: [u32; 4],
    center: Vec3,
}

// Group triangles by the largest spread of their rest-pose centers. Construct
// the order once. Movement only affects the bounds, refit on the GPU.
fn partition(faces: &mut [Triangle], capacity: usize) {
    if faces.len() <= 8 { return; }
    let mid = capacity / 2;
    if faces.len() <= mid { return partition(faces,mid); }
    let mut low = faces[0].center;
    let mut high = low;
    for f in faces.iter() {
        low = low.min(f.center);
        high = high.max(f.center);
    }
    let d = high-low;
    let axis = if d.y>d.x && d.y>d.z { 1 } else if d.z>d.x { 2 } else { 0 };
    faces.select_nth_unstable_by(mid, |a,b| a.center[axis].total_cmp(&b.center[axis]));
    let (a,b) = faces.split_at_mut(mid);
    partition(a,mid);
    partition(b,mid);
}

pub(super) struct Tree {
    group: gpu::BindGroup,
    leaves: u32,
    vertices: u32,
    triangles: u32,
}

impl Tree {
    fn upload(device: &gpu::Device, kernel: &Kernels, mesh: &Mesh, model: &Model) -> Result<Option<Self>> {
        const { assert!(size_of::<Vertex>() == 7*size_of::<f32>()) };
        let vertices = model.vertices.len();
        let limits = device.limits();
        let groups = limits.max_compute_workgroups_per_dimension as usize;
        let max = limits.max_storage_buffer_binding_size as usize;
        // Bound a single experimental preview step as well as device storage.
        ensure!(vertices.div_ceil(64) <= groups && vertices <= 1_000_000
            && model.indices.len()/3 <= 2_000_000,
            "このモデルはレイトレーシングの試験対象より大きいため、通常の描画に戻します");
        let mut faces = Vec::new();
        let mut start = 0;
        for material in &model.materials {
            let end = (start + material.count as usize).min(model.indices.len());
            if material.diffuse.w >= 0.99 {
                for t in model.indices[start..end].chunks_exact(3) {
                    let point = |i: u32| model.vertices.get(i as usize).map(|v|v.pos);
                    let (Some(a),Some(b),Some(c)) = (point(t[0]),point(t[1]),point(t[2])) else {continue};
                    if (b-a).cross(c-a).length_squared() < 1e-16 { continue; }
                    faces.push(Triangle { ids:[t[0],t[1],t[2],0], center:(a+b+c)/3. });
                }
            }
            start = end;
        }
        if faces.is_empty() || vertices == 0 { return Ok(None); }
        let leaves = faces.len().div_ceil(8).max(64).next_power_of_two();
        ensure!(leaves/64 <= groups && leaves*64 <= max && faces.len()*16 <= max,
            "この描画装置ではモデルのレイトレーシング用の領域を確保できません");
        partition(&mut faces, leaves*8);
        let triangles = faces.into_iter().map(|t|t.ids).collect::<Vec<_>>();
        let indices = device.create_buffer_init(&gpu::util::BufferInitDescriptor {
            label: Some("Sorted caster triangles"),
            contents: bytemuck::cast_slice(&triangles), usage: gpu::BufferUsages::STORAGE,
        });
        let nodes = device.create_buffer(&gpu::BufferDescriptor {
            label: Some("BVH bounds"), size: (leaves*64) as u64,
            usage: gpu::BufferUsages::STORAGE, mapped_at_creation: false,
        });
        let distance = (mesh.edge_unit*0.35).clamp(0.005,4.);
        let params = device.create_buffer_init(&gpu::util::BufferInitDescriptor {
            label: Some("Ray parameters"),
            contents: bytemuck::cast_slice(&[vertices as u32,triangles.len() as u32,leaves as u32,distance.to_bits()]),
            usage: gpu::BufferUsages::UNIFORM,
        });
        let entries = [&mesh.vertex_buffer,&indices,&nodes,&mesh.occlusion,&params];
        let group = device.create_bind_group(&gpu::BindGroupDescriptor {
            label: Some("Model ray query"), layout: &kernel.layout,
            entries: &std::array::from_fn::<_,5,_>(|i|gpu::BindGroupEntry{
                binding: i as u32, resource: entries[i].as_entire_binding(),
            }),
        });
        Ok(Some(Self { group, leaves:leaves as u32, vertices:vertices as u32, triangles:triangles.len() as u32 }))
    }
}

impl Renderer {
    /// Also clears a warm tab's ambient stream on its first frame after the
    /// experiment is switched off. No readback or host-side zero buffer.
    pub(crate) fn reset_rays(&mut self) {
        let mut clear = None;
        for mesh in &mut self.meshes {
            mesh.ray_ready = false;
            if mesh.rays.take().is_some() {
                let encoder = clear.get_or_insert_with(||self.device.create_command_encoder(&Default::default()));
                encoder.clear_buffer(&mesh.occlusion,0,None);
            }
        }
        if let Some(encoder) = clear { self.queue.submit([encoder.finish()]); }
    }

    pub(crate) fn prepare_rays(&mut self, scene: &Scene, mask: &[bool]) -> Result<(u32,u64)> {
        ensure!(mask.len()==scene.actors.len() && mask.len()==self.meshes.len(),
            "モデルを表示してGPU頂点変形を有効にしてください");
        let pipeline = self.skin.as_mut().context("GPU頂点変形を利用できません")?;
        let kernel = match pipeline.rays.as_ref() {
            Some(k) => k,
            None => pipeline.rays.insert(Kernels::new(&self.device)?),
        };
        let mut count = 0;
        let mut faces = 0;
        for ((actor,mesh),&ready) in scene.actors.iter().zip(&mut self.meshes).zip(mask) {
            if mesh.accessory || mesh.skin.is_none() {continue}
            ensure!(ready, "一部のモデルがCPUで変形されているため、通常の描画に戻します");
            if !mesh.ray_ready {
                mesh.rays = Tree::upload(&self.device,kernel,mesh,&actor.model)?;
                mesh.ray_ready = true;
            }
            if let Some(tree) = &mesh.rays {
                count += 1;
                faces += tree.triangles as u64;
            }
        }
        ensure!(count>0,"このシーンにはレイトレーシングに対応する不透明なモデルがありません");
        Ok((count,faces))
    }
}
