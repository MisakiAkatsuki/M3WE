//! Viewer inputs are local to an approved, compiled editor instance. Headless
//! renders never read a global cursor or depend on wall-clock scheduling.
use super::*;
use std::time::Instant;
pub const POINTER: u8 = 1;
pub const CLOCK: u8 = 2;
pub const TIMELINE: u8 = 4;

#[derive(Default)]
struct Input {
    mouse: [f32; 2],
    keys: [[f32; 4]; 3],
    paused: Option<(Instant, f32)>,
    last: f32,
    elapsed: f32,
    timeline: Option<f32>,
    delta: f32,
}
impl Input {
    fn tick(&mut self, t: f32, playing: bool, now: Instant) {
        // Repainting the same frame and scrubbing backwards are observable
        // through ELAPSEDTIME when SyncInEditMode is set.
        self.delta = self.timeline.replace(t).map_or(0., |prev| t - prev);
        let next = if playing {
            self.paused = None;
            t
        } else {
            let (then, start) = *self.paused.get_or_insert((now, t));
            start + now.saturating_duration_since(then).as_secs_f32()
        };
        self.elapsed = if playing {
            self.delta
        } else {
            next - self.last
        };
        self.last = next;
    }
    fn pointer(&mut self, pos: [f32; 2], buttons: u8) {
        self.mouse = pos;
        for (state, mask) in self.keys.iter_mut().zip([1, 4, 2]) {
            if buttons & mask == 0 {
                state[2] = 0.;
            } else if state[2] == 0. {
                *state = [pos[0], pos[1], 1., self.last];
            }
        }
    }
}
#[derive(Default)]
pub(super) struct Viewer(std::sync::Mutex<Option<Input>>, Option<f32>);
impl Viewer {
    pub(super) fn output_rate(&mut self, fps: u32) {
        self.1 = Some(1. / fps.max(1) as f32);
    }
    fn populate(&self, data: &mut FrameData) {
        if let Some(dt) = self.1 {
            data[0][3] = dt;
        }
        data[INPUT] = [0., 0., data[0][2], data[0][3]];
        if let Ok(state) = self.0.lock()
            && let Some(input) = state.as_ref()
        {
            data[0][3] = input.delta;
            data[INPUT] = [input.mouse[0], input.mouse[1], input.last, input.elapsed];
            data[INPUT + 1..INPUT + 4].copy_from_slice(&input.keys);
            data[INPUT + 4][0] = f32::from(input.paused.is_some());
        }
    }
}
impl Live {
    pub(crate) fn inputs(&self) -> u8 {
        self.programs().fold(0, |mask, p| {
            mask | p.opt.inputs.load(std::sync::atomic::Ordering::Relaxed)
        })
    }
    pub(crate) fn viewer_tick(&self, frame: f32, playing: bool) {
        if self.inputs() != 0
            && let Ok(mut state) = self.2.0.lock()
        {
            state
                .get_or_insert_default()
                .tick(frame / 30., playing, Instant::now());
        }
    }
    pub(crate) fn viewer_pointer(&self, pos: [f32; 2], buttons: u8) -> bool {
        if self.inputs() & POINTER == 0 || !pos.iter().all(|v| v.is_finite()) {
            return false;
        }
        if let Ok(mut state) = self.2.0.lock() {
            state.get_or_insert_default().pointer(pos, buttons);
            return true;
        }
        false
    }
    pub(super) fn viewer_frame(&self, data: &mut FrameData) {
        self.2.populate(data);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn time_sources_are_independent_across_export_pause_and_seek() {
        let mut data = [[0.; 4]; ROWS];
        let mut v = Viewer::default();
        data[0] = [1024., 768., 1.5, 1. / 30.];
        for rate in [24, 25, 30, 50, 60] {
            v.output_rate(rate);
            v.populate(&mut data);
            assert_eq!(data[0][3], 1. / rate as f32);
            assert_eq!(data[INPUT][2..], data[0][2..]);
        }
        let v = Viewer::default();
        let now = Instant::now();
        for (i, (t, delta)) in [(1.5, 0.), (1.5, 0.), (0.5, -1.), (1., 0.5)]
            .into_iter()
            .enumerate()
        {
            v.0.lock().unwrap().get_or_insert_default().tick(
                t,
                false,
                now + std::time::Duration::from_millis(i as u64 * 125),
            );
            data[0][2] = t;
            v.populate(&mut data);
            assert_eq!(data[0][3], delta);
            if i > 0 {
                assert_eq!(data[INPUT][3], 0.125);
            }
        }
    }
    #[test]
    fn button_coordinates_and_press_time_survive_drag_and_release() {
        let mut input = Input::default();
        let now = Instant::now();
        input.tick(1., false, now);
        input.pointer([0.75, -0.25], 5);
        input.tick(3., false, now + std::time::Duration::from_millis(250));
        assert_eq!(input.elapsed, 0.25);
        input.pointer([0.1, 0.25], 3);
        assert_eq!(
            input.keys,
            [
                [0.75, -0.25, 1., 1.],
                [0.75, -0.25, 0., 1.],
                [0.1, 0.25, 1., 1.25]
            ]
        );
        input.tick(4., true, now);
        assert_eq!(input.last, 4.);
        input.pointer([0., 0.], 0);
        assert_eq!(input.keys[2], [0.1, 0.25, 0., 1.25]);
    }
}
