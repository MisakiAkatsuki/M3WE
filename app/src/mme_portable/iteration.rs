//! Runtime loops for constant and animated effect parameters. The same compiled
//! draw is reused for every iteration. Index updates are ordered on the GPU
//! between passes, not queued as repeated writes before an entire frame.
use super::*;
use wgpu::util::DeviceExt;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scalar {
    row: usize,
    col: usize,
    test: Option<(bool, f32)>,
}
impl Scalar {
    /// A seek variable follows the producing layer even if a consumer
    /// registered a different set of controls before the shared texture.
    pub fn rebind(&mut self, src: &Options, dst: &Options) -> Result<()> {
        if src.layer != dst.layer && self.row >= ROWS {
            let index = (self.row - ROWS) / 4;
            let mut c = src
                .controls
                .lock()
                .map_err(|_| anyhow::anyhow!("FX control data"))?
                .get(index)
                .cloned()
                .context("共有画像の時刻を参照できません")?;
            if c.origin.is_none() {
                c.origin = Some(src.layer);
            }
            self.row = c.register(dst)? + (self.row - ROWS) % 4;
        }
        Ok(())
    }
    // Only expressions emitted by our semantic binder are accepted here.
    pub fn binding(rhs: &str) -> Option<Self> {
        let expr = rhs.trim().trim_start_matches('(').trim_end_matches(')');
        let (row, suffix) = expr.strip_prefix("mmeData[")?.split_once("].")?;
        let row = row.parse::<usize>().ok()?;
        let suffix = suffix.trim();
        let col = "xyzw".find(suffix.chars().next()?)?;
        let predicate = suffix.get(1..)?.trim();
        let test = if predicate.is_empty() {
            None
        } else if let Some(n) = predicate.strip_prefix("==") {
            Some((true, n.parse().ok()?))
        } else if let Some(n) = predicate.strip_prefix("!=") {
            Some((false, n.parse().ok()?))
        } else {
            return None;
        };
        Some(Self { row, col, test })
    }
    pub fn value(self, data: &FrameData) -> f32 {
        let n = data[self.row][self.col];
        self.test
            .map_or(n, |(equal, target)| f32::from((n == target) == equal))
    }
}

#[derive(Clone, Copy)]
pub struct Layout {
    pub rows: usize,
    pub indices: usize,
}
impl Default for Layout {
    fn default() -> Self {
        Self {
            rows: ROWS,
            indices: 0,
        }
    }
}
impl Layout {
    pub fn len(self) -> usize {
        self.rows + self.indices.div_ceil(4)
    }
    pub fn buffer(self, device: &wgpu::Device) -> Result<wgpu::Buffer> {
        let size = (self.len() as u64)
            .checked_mul(16)
            .context("FX の定数サイズを表現できません")?;
        let limit = u64::from(device.limits().max_uniform_buffer_binding_size);
        ensure!(
            size <= limit,
            "FX の定数に {size} バイト必要です。この GPU で使える定数バッファは {limit} バイトです"
        );
        asset::gpu_buffer(
            device,
            &wgpu::BufferDescriptor {
                label: Some("MME frame constants"),
                size,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            },
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Repeat {
    Start(Scalar),
    Bound(usize),
    Invalid,
    End,
}
impl Repeat {
    pub fn count(n: f32) -> Self {
        if !n.is_finite() || n >= usize::MAX as f32 {
            Self::Invalid
        } else {
            Self::Bound(n.max(0.) as usize)
        }
    }
    // A material technique observes the constants of the selected subset.
    pub fn resolve(self, data: &FrameData) -> Self {
        if let Self::Start(s) = self {
            Self::count(s.value(data))
        } else {
            self
        }
    }
}
#[derive(Default)]
pub struct Cursor {
    stop: Option<Arc<std::sync::atomic::AtomicBool>>,
    stack: Vec<(usize, usize, usize)>,
    next: usize,
}
impl Cursor {
    pub fn watching(cancel: &Cancellation) -> Self {
        Self {
            stop: cancel.0.upgrade(),
            ..Self::default()
        }
    }
    pub fn active(&self) -> bool {
        !self.stack.is_empty()
    }
    pub fn next(
        &mut self,
        len: usize,
        data: &FrameData,
        control: impl Fn(usize) -> Option<Repeat>,
    ) -> Result<Option<usize>> {
        while self.next < len {
            if self
                .stop
                .as_ref()
                .is_some_and(|s| s.load(std::sync::atomic::Ordering::Relaxed))
            {
                bail!("中止しました / Stopped");
            }
            let i = self.next;
            self.next += 1;
            let skip = self.stack.last().is_some_and(|s| s.2 == 0);
            match control(i).map(|r| r.resolve(data)) {
                Some(Repeat::Start(_)) => unreachable!(),
                Some(Repeat::Invalid) if skip => self.stack.push((i + 1, 0, 0)),
                Some(Repeat::Invalid) => bail!("LoopByCount の値を回数として表現できません"),
                Some(Repeat::Bound(count)) => {
                    let n = if skip { 0 } else { count };
                    self.stack.push((i + 1, 0, n));
                }
                Some(Repeat::End) => {
                    let last = self.stack.last_mut().context("LoopByCount が必要です")?;
                    last.1 += 1;
                    if last.1 < last.2 && last.0 != i {
                        self.next = last.0;
                    } else {
                        self.stack.pop();
                    }
                }
                None if !skip => return Ok(Some(i)),
                None => {}
            }
        }
        ensure!(self.stack.is_empty(), "LoopEnd が必要です");
        Ok(None)
    }
    // Record the current indices in the command stream in draw order.
    // The number of iterations never sizes a table or a shader array.
    pub fn write(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::Buffer,
        layout: Layout,
    ) {
        let n = layout.indices.min(self.stack.len());
        if n == 0 {
            return;
        }
        let values: Vec<f32> = self.stack[..n]
            .iter()
            .map(|&(_, index, _)| index as f32)
            .collect();
        let source = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("MME LoopGetIndex"),
            contents: bytemuck::cast_slice(&values),
            usage: wgpu::BufferUsages::COPY_SRC,
        });
        encoder.copy_buffer_to_buffer(&source, 0, output, layout.rows as u64 * 16, source.size());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn skipped_inner_loop_and_animated_count() {
        let start = |s| Some(Repeat::Start(Scalar::binding(s).unwrap()));
        let commands = [
            start("mmeData[66].x"),
            None,
            start("(mmeData[69].w!=0)"),
            None,
            Some(Repeat::End),
            Some(Repeat::End),
            None,
        ];
        let mut frame = [[0.; 4]; ROWS];
        for (x, b, expected) in [
            (0., 1., vec![6]),
            (2., 0., vec![1, 1, 6]),
            (2.9, 1., vec![1, 3, 1, 3, 6]),
        ] {
            frame[66][0] = x;
            frame[69][3] = b;
            let mut cursor = Cursor::default();
            let mut actual = Vec::new();
            while let Some(i) = cursor
                .next(commands.len(), &frame, |i| commands[i])
                .unwrap()
            {
                actual.push(i);
            }
            assert_eq!(actual, expected);
        }
        frame[66][0] = 65.;
        frame[69][3] = 0.;
        let mut cursor = Cursor::default();
        for index in 0..65 {
            assert_eq!(
                cursor
                    .next(commands.len(), &frame, |i| commands[i])
                    .unwrap(),
                Some(1)
            );
            assert_eq!(cursor.stack[0].1, index);
        }
        assert_eq!(
            cursor
                .next(commands.len(), &frame, |i| commands[i])
                .unwrap(),
            Some(6)
        );
    }

    #[test]
    fn a_stop_request_interrupts_a_running_loop_but_does_not_own_the_job() -> Result<()> {
        use std::sync::atomic::{AtomicBool, Ordering};
        let flag = Arc::new(AtomicBool::new(false));
        let cancel = Cancellation::new(&flag);
        let commands = [Some(Repeat::Bound(100_000_000)), None, Some(Repeat::End)];
        let mut cursor = Cursor::watching(&cancel);
        assert_eq!(cursor.next(commands.len(), &[], |i| commands[i])?, Some(1));
        flag.store(true, Ordering::Relaxed);
        assert!(cursor.next(commands.len(), &[], |i| commands[i]).is_err());
        drop(cursor);
        drop(flag);
        assert!(cancel.0.upgrade().is_none());
        cancel.check()
    }

    #[test]
    fn nested_work_is_driven_by_script_counts() -> Result<()> {
        let mut ops = vec![Some(Repeat::Bound(1)); 40];
        ops[39] = Some(Repeat::Bound(65537));
        ops.push(None);
        ops.extend([Some(Repeat::End); 40]);
        let mut cursor = Cursor::default();
        let mut draws = 0;
        while cursor.next(ops.len(), &[], |i| ops[i])?.is_some() {
            assert_eq!(cursor.stack[39].1, draws);
            draws += 1;
        }
        assert_eq!(draws, 65537);
        Ok(())
    }
}
