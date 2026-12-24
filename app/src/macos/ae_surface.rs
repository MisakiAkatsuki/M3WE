//! A Metal shared buffer for one AE image. Only the active, padded rows are
//! mapped. The sender and receiver take turns using the slot, with completion
//! signalled by the protocol request/reply boundary.
use super::*;
use foreign_types::ForeignType;
use gpu::hal::api::Metal;
use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};

unsafe extern "C" {
    fn m3we_worker_frame(device: *mut c_void, slot: u32, bytes: usize) -> *mut c_void;
}

static NEXT: AtomicU64 = AtomicU64::new(1);
const METAL: u32 = 3;

pub(super) struct SurfaceBuffer {
    device: gpu::Device,
    buffer: gpu::Buffer,
    extent: (u32, u32),
    registry: u64,
    slot: u8,
    pitch: u32,
    allocation: u64,
    generation: u64,
    reserved: bool,
}

impl SurfaceBuffer {
    pub(super) fn matches(&self, device: &gpu::Device, extent: (u32, u32), luid: u64) -> bool {
        self.device == *device && self.extent == extent && self.registry == luid
    }
    pub(super) fn pending(&self, generation: u64) -> bool {
        self.reserved && self.generation == generation
    }
    pub(super) fn new(
        device: &gpu::Device,
        _queue: &gpu::Queue,
        extent: (u32, u32),
        registry: u64,
        slot: u8,
    ) -> Result<Self> {
        let pitch = u64::from(extent.0 * 4).next_multiple_of(gpu::COPY_BYTES_PER_ROW_ALIGNMENT.into());
        let size = pitch * u64::from(extent.1);
        ensure!(size > 0 && size <= device.limits().max_buffer_size && registry != 0,
                "Metal 共有サイズが無効です");
        // SAFETY: the mapper retains a buffer from this exact MTLDevice. Its
        // final release unmaps the shared pages, even across worker shutdown.
        let shared = unsafe {
            device.as_hal::<Metal, _, _>(|hal| {
                let device = hal?.raw_device().lock();
                if device.registry_id() != registry || !device.has_unified_memory() {
                    return None;
                }
                let ptr = m3we_worker_frame(device.as_ptr().cast(), slot.into(), size as usize);
                if ptr.is_null() { return None; }
                Some(metal::Buffer::from_ptr(ptr.cast()))
            })
        }.context("同じ Metal デバイスで共有メモリを利用できません")?;
        let allocation = shared.length();
        let desc = gpu::BufferDescriptor {
            label: Some("AE Metal frame"),
            size,
            usage: gpu::BufferUsages::COPY_SRC | gpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        };
        // SAFETY: same GPU, a retained buffer of at least size bytes, no CPU
        // access and neither process encodes work while its peer owns the slot.
        let buffer = unsafe {
            let raw = gpu::hal::metal::Device::buffer_from_raw(shared, size);
            device.create_buffer_from_hal::<Metal>(raw, &desc)
        };
        Ok(Self {
            device: device.clone(), buffer, extent, registry, slot,
            pitch: pitch as u32, allocation,
            generation: NEXT.fetch_add(1, Ordering::Relaxed),
            reserved: false,
        })
    }
    pub(super) fn descriptor(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(48);
        for n in [u64::from(self.slot) + 1, self.generation, self.registry,
                  self.allocation, self.buffer.size()] {
            bytes.extend_from_slice(&n.to_le_bytes());
        }
        bytes.extend_from_slice(&self.pitch.to_le_bytes());
        bytes.extend_from_slice(&METAL.to_le_bytes());
        bytes
    }
    pub(super) fn transfer(
        &mut self,
        queue: &gpu::Queue,
        texture: Option<&gpu::Texture>,
        input: bool,
    ) -> Result<()> {
        let mut encoder = self.device.create_command_encoder(&Default::default());
        if let Some(texture) = texture {
            let mem = gpu::TexelCopyBufferInfo {
                buffer: &self.buffer,
                layout: gpu::TexelCopyBufferLayout {
                    offset: 0, bytes_per_row: Some(self.pitch), rows_per_image: None,
                },
            };
            if input {
                encoder.copy_buffer_to_texture(mem, texture.as_image_copy(), texture.size());
            } else {
                encoder.copy_texture_to_buffer(texture.as_image_copy(), mem, texture.size());
            }
        } else {
            // Mark the buffer initialized before AE packs its adjustment input.
            encoder.clear_buffer(&self.buffer, 0, None);
        }
        let submitted = queue.submit([encoder.finish()]);
        if !input {
            self.device.poll(gpu::Maintain::WaitForSubmissionIndex(submitted));
        }
        self.reserved = texture.is_none();
        Ok(())
    }
}
