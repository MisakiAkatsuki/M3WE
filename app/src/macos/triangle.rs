//! Single-sample Metal pipelines read the existing mesh arrays. The same
//! buffers receive CPU uploads and compute skinning before the draw.
use super::*;

pub(super) struct Layout {
    pub geometry: gpu::BindGroupLayout,
    pub stage: gpu::PipelineLayout,
}
impl Layout {
    pub fn new(
        device: &gpu::Device,
        frame: &gpu::BindGroupLayout,
        material: &gpu::BindGroupLayout,
        shadow: &gpu::BindGroupLayout,
    ) -> Self {
        let geometry = device.create_bind_group_layout(&gpu::BindGroupLayoutDescriptor {
            label: Some("Triangle gradients"),
            entries: &[0, 1, 2].map(|binding| gpu::BindGroupLayoutEntry {
                binding,
                visibility: gpu::ShaderStages::FRAGMENT,
                ty: gpu::BindingType::Buffer {
                    ty: gpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }),
        });
        let stage = device.create_pipeline_layout(&gpu::PipelineLayoutDescriptor {
            label: Some("Single-sample stage"),
            bind_group_layouts: &[frame, material, shadow, &geometry],
            push_constant_ranges: &[],
        });
        Self { geometry, stage }
    }
}

pub(super) fn bind(
    device: &gpu::Device,
    layout: &gpu::BindGroupLayout,
    indices: &gpu::Buffer,
    vertices: &gpu::Buffer,
    surface: &gpu::Buffer,
) -> Result<Option<gpu::BindGroup>> {
    const _: () = assert!(size_of::<Vertex>() == 7 * 4 && size_of::<SurfaceVertex>() == 6 * 4);
    if indices.size() == 0 || surface.size() == 0 {
        return Ok(None);
    }
    let arrays = [indices, vertices, surface];
    ensure!(
        arrays
            .iter()
            .all(|b| b.size() <= u64::from(device.limits().max_storage_buffer_binding_size)),
        "Metal のシェーダーで読み込めるバッファサイズを超えました"
    );
    Ok(Some(device.create_bind_group(&gpu::BindGroupDescriptor {
        label: Some("Triangle arrays"),
        layout,
        entries: &[0, 1, 2].map(|binding| gpu::BindGroupEntry {
            binding,
            resource: arrays[binding as usize].as_entire_binding(),
        }),
    })))
}
