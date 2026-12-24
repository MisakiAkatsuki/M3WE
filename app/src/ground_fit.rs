//! Fit the floor texture to the current deformed mesh without a vertex readback.
//! The membership bitset only changes when a material starts or stops casting.
use super::*;

#[derive(Clone)]
pub(super) struct Kernels {
    project: gpu::ComputePipeline,
    finish: gpu::ComputePipeline,
}

impl Kernels {
    pub(super) fn new(device: &gpu::Device) -> Option<Self> {
        let limits = device.limits();
        if limits.max_compute_workgroup_storage_size < 128 * 32
            || limits.max_compute_workgroup_size_x < 128
        {
            return None;
        }
        device.push_error_scope(gpu::ErrorFilter::Validation);
        let module = device.create_shader_module(gpu::ShaderModuleDescriptor {
            label: Some("Contact shadow bounds"),
            source: gpu::ShaderSource::Wgsl(include_str!("ground_fit.wgsl").into()),
        });
        let kernel = |entry| device.create_compute_pipeline(&gpu::ComputePipelineDescriptor {
            label: Some(entry),
            layout: None,
            module: &module,
            entry_point: Some(entry),
            compilation_options: Default::default(),
            cache: None,
        });
        let project = kernel("project");
        let finish = kernel("finish");
        if let Some(error) = pollster::block_on(device.pop_error_scope()) {
            eprintln!("接地影の範囲をCPUで計算します。{error}");
            return None;
        }
        Some(Self { project, finish })
    }
}

pub(super) struct Bounds {
    mask: gpu::Buffer,
    light: gpu::Buffer,
    count: u32,
    project: gpu::BindGroup,
    finish: gpu::BindGroup,
    materials: Vec<bool>,
    bits: Vec<u32>,
}

impl Bounds {
    pub(super) fn new(
        device: &gpu::Device,
        kernels: &Kernels,
        vertices: &gpu::Buffer,
        params: &gpu::Buffer,
    ) -> Self {
        const { assert!(size_of::<Vertex>() == 7 * size_of::<f32>()) };
        let n = vertices.size() / size_of::<Vertex>() as u64;
        let count = n.div_ceil(128).clamp(1, 128) as u32;
        let words = n.div_ceil(32);
        let buffer = |name, size, usage| device.create_buffer(&gpu::BufferDescriptor {
            label: Some(name),
            size,
            usage,
            mapped_at_creation: false,
        });
        use gpu::BufferUsages as Use;
        let mask = buffer("Ground caster vertices", words * 4, Use::STORAGE | Use::COPY_DST);
        let light = buffer("Ground projection inputs", 16, Use::UNIFORM | Use::COPY_DST);
        let partials = buffer("Ground extents", u64::from(count) * 32, Use::STORAGE);
        let group = |kernel: &gpu::ComputePipeline, entries: &[(u32, &gpu::Buffer)]| {
            device.create_bind_group(&gpu::BindGroupDescriptor {
                label: Some("Ground bounds"),
                layout: &kernel.get_bind_group_layout(0),
                entries: &entries.iter().map(|&(binding, b)| gpu::BindGroupEntry {
                    binding,
                    resource: b.as_entire_binding(),
                }).collect::<Vec<_>>(),
            })
        };
        Self {
            project: group(&kernels.project, &[(0, vertices), (1, &mask), (2, &light), (3, &partials)]),
            finish: group(&kernels.finish, &[(2, &light), (3, &partials), (4, params)]),
            mask,
            light,
            count,
            materials: Vec::new(),
            bits: vec![0; words as usize],
        }
    }

    pub(super) fn encode(
        &mut self,
        queue: &gpu::Queue,
        encoder: &mut gpu::CommandEncoder,
        kernels: &Kernels,
        parts: &[Part],
        ray: [f32; 4],
        unit: f32,
    ) -> bool {
        if self.materials.iter().copied().ne(parts.iter().map(ModernGround::casts)) {
            self.materials.clear();
            self.bits.fill(0);
            for part in parts {
                let casts = ModernGround::casts(part);
                self.materials.push(casts);
                if casts {
                    for &index in &part.ground_vertices {
                        self.bits[index as usize / 32] |= 1 << (index % 32);
                    }
                }
            }
            queue.write_buffer(&self.mask, 0, bytemuck::cast_slice(&self.bits));
        }
        if !self.materials.contains(&true) {
            return false;
        }
        let down = (-ray[1]).max(0.1);
        let light = [ray[0] / down, ray[2] / down, -0.025 * unit, 0.009 * FLOOR_MAP_SIZE as f32];
        queue.write_buffer(&self.light, 0, bytemuck::cast_slice(&light));
        let mut pass = encoder.begin_compute_pass(&gpu::ComputePassDescriptor {
            label: Some("Contact shadow bounds"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&kernels.project);
        pass.set_bind_group(0, &self.project, &[]);
        pass.dispatch_workgroups(self.count, 1, 1);
        pass.set_pipeline(&kernels.finish);
        pass.set_bind_group(0, &self.finish, &[]);
        pass.dispatch_workgroups(1, 1, 1);
        true
    }
}
