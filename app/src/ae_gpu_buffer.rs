//! Per-worker GPU exchange for After Effects. Windows exports unnamed NT
//! handles. Metal maps the private memory inherited from the parent process.
//! Pipe replies signal completion and carry only a fixed-size descriptor.
use super::*;
use crate::render::link::Image;
use wgpu as gpu;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(super) struct Target {
    luid: u64,
    slot: u8,
    #[serde(default)]
    pub input: u64,
}

#[cfg(any(windows, target_os = "macos"))]
use native::SurfaceBuffer;
#[cfg(any(windows, target_os = "macos"))]
#[derive(Default)]
pub(super) struct Slots([Option<SurfaceBuffer>; 3]);

#[cfg(any(windows, target_os = "macos"))]
impl Slots {
    fn get(
        &mut self,
        target: Target,
        device: &gpu::Device,
        queue: &gpu::Queue,
        size: (u32, u32),
    ) -> Result<&mut SurfaceBuffer> {
        let slot = self
            .0
            .get_mut(target.slot as usize)
            .context("共有画像の番号が無効です")?;
        if slot
            .as_ref()
            .is_none_or(|s| !s.matches(device, size, target.luid))
        {
            ensure!(target.input == 0, "調整レイヤーの共有画像が変更されました");
            *slot = Some(SurfaceBuffer::new(device, queue, size, target.luid, target.slot)?);
        }
        Ok(slot.as_mut().unwrap())
    }
    pub(super) fn publish(&mut self, target: Target, image: &Image) -> Result<Vec<u8>> {
        ensure!(
            image.texture.format() == gpu::TextureFormat::Bgra8Unorm,
            "共有できない画像形式です"
        );
        let size = (image.texture.width(), image.texture.height());
        let slot = self.get(target, &image.device, &image.queue, size)?;
        slot.transfer(&image.queue, Some(&image.texture), false)?;
        Ok(slot.descriptor())
    }
    pub(super) fn reserve(
        &mut self,
        target: Target,
        device: &gpu::Device,
        queue: &gpu::Queue,
        size: (u32, u32),
    ) -> Result<Vec<u8>> {
        let slot = self.get(target, device, queue, size)?;
        slot.transfer(queue, None, false)?;
        Ok(slot.descriptor())
    }
    pub(super) fn input(
        &mut self,
        target: Target,
        device: &gpu::Device,
        queue: &gpu::Queue,
        size: (u32, u32),
    ) -> Result<gpu::Texture> {
        let slot = self.get(target, device, queue, size)?;
        ensure!(
            slot.pending(target.input),
            "調整レイヤーの入力バッファーが古くなりました"
        );
        let plate = device.create_texture(&gpu::TextureDescriptor {
            label: Some("AE adjustment input"),
            size: gpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: gpu::TextureDimension::D2,
            format: gpu::TextureFormat::Bgra8Unorm,
            usage: gpu::TextureUsages::COPY_DST
                | gpu::TextureUsages::COPY_SRC
                | gpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        slot.transfer(queue, Some(&plate), true)?;
        Ok(plate)
    }
}

#[cfg(target_os = "macos")]
#[path = "macos/ae_surface.rs"]
mod native;

#[cfg(not(any(windows, target_os = "macos")))]
#[derive(Default)]
pub(super) struct Slots;
#[cfg(not(any(windows, target_os = "macos")))]
impl Slots {
    pub(super) fn publish(&mut self, _: Target, _: &Image) -> Result<Vec<u8>> {
        bail!("この OS では GPU 共有を利用できません")
    }
    pub(super) fn reserve(
        &mut self,
        _: Target,
        _: &gpu::Device,
        _: &gpu::Queue,
        _: (u32, u32),
    ) -> Result<Vec<u8>> {
        bail!("この OS では GPU 共有を利用できません")
    }
    pub(super) fn input(
        &mut self,
        _: Target,
        _: &gpu::Device,
        _: &gpu::Queue,
        _: (u32, u32),
    ) -> Result<gpu::Texture> {
        bail!("この OS では GPU 共有を利用できません")
    }
}

#[cfg(windows)]
mod native {
    use super::*;
    use ash::{khr, vk};
    use gpu::hal::{
        self,
        api::{Dx12, Vulkan},
    };
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(1);
    const VULKAN: u32 = 1;
    const DX12: u32 = 2;

    // Drop the wgpu buffer first. wgpu owns VkBuffer, but the dedicated
    // allocation remains ours. The device must outlive both.
    pub(super) struct SurfaceBuffer {
        buffer: gpu::Buffer,
        handle: OwnedHandle,
        vk: Option<VkStorage>,
        device: gpu::Device,
        extent: (u32, u32),
        luid: u64,
        pitch: u32,
        allocation: u64,
        generation: u64,
        external: bool,
        reserved: bool,
    }
    impl Drop for SurfaceBuffer {
        fn drop(&mut self) {
            self.buffer.destroy();
            // Only on resize/eviction. No idle waits between ordinary frames.
            self.device.poll(gpu::Maintain::Wait);
        }
    }

    struct VkStorage {
        raw: ash::Device,
        memory: vk::DeviceMemory,
        buffer: vk::Buffer,
        family: u32,
        wrapped: bool,
    }
    impl Drop for VkStorage {
        fn drop(&mut self) {
            unsafe {
                if !self.wrapped {
                    self.raw.destroy_buffer(self.buffer, None);
                }
                if self.memory != vk::DeviceMemory::null() {
                    self.raw.free_memory(self.memory, None);
                }
            }
        }
    }
    impl VkStorage {
        // A private worker owns the queue. Record acquire/release barriers
        // in its wgpu command stream instead of submitting on an untracked queue.
        fn barrier(&self, enc: &mut gpu::CommandEncoder, acquire: bool) -> Result<()> {
            let (local, foreign) = (self.family, vk::QUEUE_FAMILY_EXTERNAL);
            let flags = vk::AccessFlags::TRANSFER_READ | vk::AccessFlags::TRANSFER_WRITE;
            let none = vk::AccessFlags::empty();
            let dependency = vk::BufferMemoryBarrier::default()
                .src_queue_family_index(if acquire { foreign } else { local })
                .dst_queue_family_index(if acquire { local } else { foreign })
                .src_access_mask(if acquire { none } else { flags })
                .dst_access_mask(if acquire { flags } else { none })
                .buffer(self.buffer)
                .offset(0)
                .size(vk::WHOLE_SIZE);
            unsafe {
                enc.as_hal_mut::<Vulkan, _, _>(|hal| {
                    let cmd = hal
                        .context("Vulkan のコマンドを取得できません")?
                        .raw_handle();
                    self.raw.cmd_pipeline_barrier(
                        cmd,
                        if acquire {
                            vk::PipelineStageFlags::TOP_OF_PIPE
                        } else {
                            vk::PipelineStageFlags::TRANSFER
                        },
                        if acquire {
                            vk::PipelineStageFlags::TRANSFER
                        } else {
                            vk::PipelineStageFlags::BOTTOM_OF_PIPE
                        },
                        vk::DependencyFlags::empty(),
                        &[],
                        &[dependency],
                        &[],
                    );
                    Ok(())
                })
            }
        }
    }
    impl SurfaceBuffer {
        pub(super) fn matches(&self, device: &gpu::Device, extent: (u32, u32), luid: u64) -> bool {
            self.device == *device && self.extent == extent && self.luid == luid
        }
        pub(super) fn pending(&self, generation: u64) -> bool {
            self.reserved && self.external && self.generation == generation
        }
        pub(super) fn new(
            device: &gpu::Device,
            queue: &gpu::Queue,
            extent: (u32, u32),
            luid: u64,
            _slot: u8,
        ) -> Result<Self> {
            let pitch = (extent.0 * 4).next_multiple_of(gpu::COPY_BYTES_PER_ROW_ALIGNMENT);
            let size = u64::from(pitch) * u64::from(extent.1);
            ensure!(
                size > 0 && size <= device.limits().max_buffer_size && luid != 0,
                "共有サイズが無効です"
            );
            let desc = gpu::BufferDescriptor {
                label: Some("AE GPU frame"),
                size,
                usage: gpu::BufferUsages::COPY_DST | gpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            };
            // Never re-enter wgpu while holding the HAL device lock.
            let vk_alloc =
                unsafe { device.as_hal::<Vulkan, _, _>(|h| h.map(|h| new_vk(h, size, luid))) }
                    .transpose()?;
            let (buffer, handle, allocation, vk) =
                if let Some((mut storage, handle, allocation)) = vk_alloc {
                    // Initialize padding on the GPU too; never expose other VRAM.
                    let mut encoder = device.create_command_encoder(&Default::default());
                    unsafe {
                        encoder.as_hal_mut::<Vulkan, _, _>(|hal| -> Result<()> {
                            storage.raw.cmd_fill_buffer(
                                hal.context("Vulkan の初期化に失敗しました")?.raw_handle(),
                                storage.buffer,
                                0,
                                size,
                                0,
                            );
                            Ok(())
                        })?;
                    }
                    let submitted = queue.submit([encoder.finish()]);
                    device.poll(gpu::Maintain::WaitForSubmissionIndex(submitted));
                    let raw = unsafe { hal::vulkan::Device::buffer_from_raw(storage.buffer) };
                    storage.wrapped = true;
                    let buffer = unsafe { device.create_buffer_from_hal::<Vulkan>(raw, &desc) };
                    (buffer, handle, allocation, Some(storage))
                } else {
                    let (resource, handle, allocation) = unsafe {
                        device.as_hal::<Dx12, _, _>(|h| {
                            h.context("共有できない描画方式です")
                                .and_then(|h| new_dx(h, size, luid))
                        })
                    }?;
                    // Committed shared default-heap allocations are zero initialized.
                    let raw = unsafe { hal::dx12::Device::buffer_from_raw(resource, size) };
                    let buffer = unsafe { device.create_buffer_from_hal::<Dx12>(raw, &desc) };
                    (buffer, handle, allocation, None)
                };
            Ok(Self {
                buffer,
                handle,
                vk,
                device: device.clone(),
                extent,
                luid,
                pitch,
                allocation,
                generation: NEXT.fetch_add(1, Ordering::Relaxed),
                external: false,
                reserved: false,
            })
        }
        pub(super) fn descriptor(&self) -> Vec<u8> {
            let mut data = Vec::with_capacity(48);
            for n in [
                self.handle.as_raw_handle() as u64,
                self.generation,
                self.luid,
                self.allocation,
                self.buffer.size(),
            ] {
                data.extend_from_slice(&n.to_le_bytes());
            }
            data.extend_from_slice(&self.pitch.to_le_bytes());
            data.extend_from_slice(&(if self.vk.is_some() { VULKAN } else { DX12 }).to_le_bytes());
            data
        }

        // No GPU work or pointers can escape a broken pipe. A response is
        // published only after this submission completes. The next request
        // for this slot is sent after AE has completed its CUDA stream.
        pub(super) fn transfer(
            &mut self,
            queue: &gpu::Queue,
            texture: Option<&gpu::Texture>,
            input: bool,
        ) -> Result<()> {
            self.reserved = texture.is_none();
            if self.external && self.reserved {
                return Ok(());
            }
            let mut enc = self.device.create_command_encoder(&Default::default());
            if self.external
                && let Some(vk) = &self.vk
            {
                vk.barrier(&mut enc, true)?;
            }
            if let Some(texture) = texture {
                let mem = gpu::TexelCopyBufferInfo {
                    buffer: &self.buffer,
                    layout: gpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(self.pitch),
                        rows_per_image: None,
                    },
                };
                if input {
                    enc.copy_buffer_to_texture(mem, texture.as_image_copy(), texture.size());
                } else {
                    enc.copy_texture_to_buffer(texture.as_image_copy(), mem, texture.size());
                }
            }
            if !input && let Some(vk) = &self.vk {
                vk.barrier(&mut enc, false)?;
            }
            let submit = queue.submit([enc.finish()]);
            self.external = !input;
            if !input {
                self.device
                    .poll(gpu::Maintain::WaitForSubmissionIndex(submit));
            }
            Ok(())
        }
    }

    fn new_vk(
        h: &hal::vulkan::Device,
        size: u64,
        luid: u64,
    ) -> Result<(VkStorage, OwnedHandle, u64)> {
        ensure!(
            h.enabled_device_extensions()
                .contains(&khr::external_memory_win32::NAME)
                && h.shared_instance().instance_api_version() >= vk::API_VERSION_1_1,
            "Vulkan の外部メモリに対応していません"
        );
        let instance = h.shared_instance().raw_instance();
        let dev = h.raw_device();
        let physical = h.raw_physical_device();
        let kind = vk::ExternalMemoryHandleTypeFlags::OPAQUE_WIN32;
        let usage = vk::BufferUsageFlags::TRANSFER_SRC | vk::BufferUsageFlags::TRANSFER_DST;
        // All calls below use handles borrowed from the same wgpu device.
        unsafe {
            let mut id = vk::PhysicalDeviceIDProperties::default();
            instance.get_physical_device_properties2(
                physical,
                &mut vk::PhysicalDeviceProperties2::default().push_next(&mut id),
            );
            ensure!(
                id.device_luid_valid != 0
                    && id.device_node_mask.count_ones() == 1
                    && u64::from_le_bytes(id.device_luid) == luid,
                "AE と Vulkan の GPU が異なります"
            );
            let mut props = vk::ExternalBufferProperties::default();
            instance.get_physical_device_external_buffer_properties(
                physical,
                &vk::PhysicalDeviceExternalBufferInfo::default()
                    .usage(usage)
                    .handle_type(kind),
                &mut props,
            );
            ensure!(
                props
                    .external_memory_properties
                    .external_memory_features
                    .contains(vk::ExternalMemoryFeatureFlags::EXPORTABLE),
                "Vulkan の共有バッファーを作成できません"
            );
            let mut ext = vk::ExternalMemoryBufferCreateInfo::default().handle_types(kind);
            let desc = vk::BufferCreateInfo::default()
                .size(size)
                .usage(usage)
                .sharing_mode(vk::SharingMode::EXCLUSIVE)
                .push_next(&mut ext);
            let buffer = dev.create_buffer(&desc, None)?;
            let mut storage = VkStorage {
                raw: dev.clone(),
                memory: vk::DeviceMemory::null(),
                buffer,
                family: h.queue_family_index(),
                wrapped: false,
            };
            let req = dev.get_buffer_memory_requirements(buffer);
            let memory = instance.get_physical_device_memory_properties(physical);
            let ty = (0..memory.memory_type_count)
                .filter(|&i| req.memory_type_bits & (1 << i) != 0)
                .find(|&i| {
                    memory.memory_types[i as usize]
                        .property_flags
                        .contains(vk::MemoryPropertyFlags::DEVICE_LOCAL)
                })
                .context("GPU 内のメモリを確保できません")?;
            let mut dedicated = vk::MemoryDedicatedAllocateInfo::default().buffer(buffer);
            let mut export = vk::ExportMemoryAllocateInfo::default().handle_types(kind);
            let allocation = vk::MemoryAllocateInfo::default()
                .allocation_size(req.size)
                .memory_type_index(ty)
                .push_next(&mut dedicated)
                .push_next(&mut export);
            storage.memory = dev.allocate_memory(&allocation, None)?;
            dev.bind_buffer_memory(buffer, storage.memory, 0)?;
            let api = khr::external_memory_win32::Device::new(instance, dev);
            let handle = api.get_memory_win32_handle(
                &vk::MemoryGetWin32HandleInfoKHR::default()
                    .memory(storage.memory)
                    .handle_type(kind),
            )?;
            ensure!(
                handle != 0 && handle != -1,
                "Vulkan の共有ハンドルが無効です"
            );
            Ok((storage, OwnedHandle::from_raw_handle(handle as _), req.size))
        }
    }

    use dxwin::Win32::Graphics::{Direct3D12::*, Dxgi::Common::DXGI_SAMPLE_DESC};
    fn new_dx(
        h: &hal::dx12::Device,
        size: u64,
        luid: u64,
    ) -> Result<(ID3D12Resource, OwnedHandle, u64)> {
        let dev = h.raw_device();
        unsafe {
            let id = dev.GetAdapterLuid();
            ensure!(
                dev.GetNodeCount() == 1
                    && (u64::from(id.LowPart) | ((id.HighPart as u64) << 32)) == luid,
                "AE と Direct3D の GPU が異なります"
            );
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: size,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                ..Default::default()
            };
            let heap = D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_DEFAULT,
                CreationNodeMask: 1,
                VisibleNodeMask: 1,
                ..Default::default()
            };
            let bytes = dev.GetResourceAllocationInfo(0, &[desc]).SizeInBytes;
            ensure!(
                bytes >= size && bytes != u64::MAX,
                "Direct3D の画像サイズが無効です"
            );
            let mut resource: Option<ID3D12Resource> = None;
            dev.CreateCommittedResource(
                &heap,
                D3D12_HEAP_FLAG_SHARED,
                &desc,
                D3D12_RESOURCE_STATE_COMMON,
                None,
                &mut resource,
            )?;
            let resource = resource.context("Direct3D の共有画像を確保できません")?;
            let handle =
                dev.CreateSharedHandle(&resource, None, 0x10000000, dxwin::core::PCWSTR::null())?;
            Ok((resource, OwnedHandle::from_raw_handle(handle.0), bytes))
        }
    }
}
