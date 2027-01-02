//! Keep ordered MME work in flight even when an effect needs more native
//! command buffers than a GPU queue permits before the first submission.
use wgpu::{CommandEncoder, Device, Queue};

pub(crate) struct PassEncoder<'a> {
    raw: &'a mut CommandEncoder,
    device: &'a Device,
    queue: &'a Queue,
    passes: usize,
}

impl<'a> PassEncoder<'a> {
    pub(crate) fn new(raw: &'a mut CommandEncoder, device: &'a Device, queue: &'a Queue) -> Self {
        Self { raw, device, queue, passes: 0 }
    }

    /// Copies and loop parameter uploads must stay in order with the passes.
    pub(super) fn copies(&mut self) -> &mut CommandEncoder {
        self.raw
    }

    pub(crate) fn next_pass(&mut self) -> &mut CommandEncoder {
        // wgpu-hal 24 Metal creates a queue for 2048 native buffers. A pass
        // can use a pre-pass, the render pass and a separate blit encoder.
        // Also allow for both monitor stages and the enclosing frame.
        // This is a submission cadence, never a limit on draws or scripts.
        const PASSES_PER_SUBMISSION: usize = 2048 / 4 / 2;
        if self.passes == PASSES_PER_SUBMISSION {
            let next = self.device.create_command_encoder(&Default::default());
            let pending = std::mem::replace(self.raw, next);
            self.queue.submit([pending.finish()]);
            self.device.poll(wgpu::Maintain::Poll);
            self.passes = 0;
        }
        self.passes += 1;
        self.raw
    }
}
