//! Rigid bodies are advanced on their own fixed clock. An interactive redraw
//! never changes the post-solve state retained for subsequent integer frames.
use crate::{
    model::{Body, JointLimit, Model},
    motion::{Actor, Scene},
    scene::{self, Joint, Pose, Skeleton},
};
use anyhow::{Context, Result, ensure};
use glam::{EulerRot, Quat as Q, Vec3 as V};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::{collections::VecDeque, sync::Arc};

#[path = "rigid_gpu.rs"]
pub(crate) mod rigid_gpu;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Mode {
    Off,
    Playback,
    #[default]
    Always,
    Trace,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct GravityKey {
    pub frame: u32,
    pub acceleration: f32,
    pub direction: V,
    pub noise: bool,
    pub noise_strength: f32,
}
/// A wind value is independent of gravity and is stored in world coordinates.
/// 100% adds a lateral acceleration of one standard gravity.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct WindKey {
    pub frame: u32,
    pub direction: V,
    pub strength: f32,
}
impl Default for WindKey {
    fn default() -> Self {
        Self { frame: 0, direction: V::X, strength: 0. }
    }
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Forces {
    pub wind: WindKey,
    // On disk these stay at job.physics.forces.keys for existing projects.
    // The editor owns one live track in Scene. Only solver snapshots copy it.
    keys: Vec<WindKey>,
    hold_first: bool,
    pub variation: f32,
    pub spread: f32,
    // Scene actor IDs stay stable across sorting, renaming and model replacement.
    pub wind_excluded: std::collections::BTreeSet<String>,
    pub gravity_excluded: std::collections::BTreeSet<String>,
}
impl WindKey {
    pub fn at(keys: &[Self], frame: f32, base: Self) -> Self {
        if let Some((a, b, t)) = scene::between(keys, frame, |k| k.frame) {
            Self {
                frame: frame as u32,
                direction: a.direction.lerp(b.direction, t),
                strength: a.strength + (b.strength - a.strength) * t,
            }
        } else { Self { frame: frame as u32, ..base } }
    }
    pub fn put(self, keys: &mut Vec<Self>) {
        match keys.binary_search_by_key(&self.frame, |k| k.frame) {
            Ok(i) => keys[i] = self,
            Err(i) => keys.insert(i, self),
        }
    }
}
impl Forces {
    pub(crate) fn store_track(&mut self, track: &[WindKey]) {
        self.keys.clear();
        self.keys.extend_from_slice(track);
        self.hold_first = !track.is_empty();
    }
    pub(crate) fn take_track(&mut self) -> Vec<WindKey> {
        let mut keys = std::mem::take(&mut self.keys);
        keys.sort_by_key(|k| k.frame);
        keys.dedup_by_key(|k| k.frame);
        // The panel-only version interpolated from an implicit key at 0 F.
        if !std::mem::take(&mut self.hold_first) && keys.first().is_some_and(|k| k.frame > 0) {
            keys.insert(0, WindKey { frame: 0, ..self.wind });
        }
        keys
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Options {
    pub mode: Mode,
    pub modern: bool,
    pub play_with_physics_keys: bool,
    pub seed: i32,
    pub hz: u32,
    pub floor: bool,
    pub acceleration: f32,
    pub direction: V,
    pub noise: bool,
    pub noise_strength: f32,
    pub gravity: Vec<GravityKey>,
    pub forces: Forces,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            mode: Mode::Always,
            modern: false,
            play_with_physics_keys: false,
            seed: 1,
            hz: 60,
            floor: true,
            acceleration: 9.8,
            direction: V::NEG_Y,
            noise: false,
            noise_strength: 1.,
            gravity: vec![],
            forces: Forces::default(),
        }
    }
}
impl Options {
    pub fn runs(&self, playing: bool, output: bool) -> bool {
        matches!(self.mode, Mode::Trace | Mode::Always)
            || (self.mode == Mode::Playback && (playing || output))
            || (self.play_with_physics_keys && playing && !output)
    }
    pub fn sanitized(&self) -> Self {
        let mut o = self.clone();
        if !matches!(o.hz, 30 | 60 | 120) {
            o.hz = 60
        }
        if !o.direction.length_squared().is_finite() || o.direction.length_squared() < 1e-12 {
            o.direction = V::NEG_Y
        }
        o.noise_strength = finite(o.noise_strength, 1.).clamp(0., 1000.);
        o.acceleration = finite(o.acceleration, 9.8).clamp(0., 1000.);
        o.gravity.sort_by_key(|k| k.frame);
        o.forces.wind.frame = 0;
        o.forces.variation = finite(o.forces.variation, 0.).clamp(0., 100.);
        o.forces.spread = finite(o.forces.spread, 0.).clamp(0., 90.);
        o.forces.keys.sort_by_key(|k| k.frame);
        for key in std::iter::once(&mut o.forces.wind).chain(&mut o.forces.keys) {
            if !key.direction.length_squared().is_finite() { key.direction = V::X; }
            key.strength = finite(key.strength, 0.).clamp(0., 100.);
        }
        for key in &mut o.gravity {
            if !key.direction.length_squared().is_finite() {
                key.direction = V::NEG_Y
            }
            key.noise_strength = finite(key.noise_strength, 1.).clamp(0., 1000.);
            key.acceleration = finite(key.acceleration, 9.8).clamp(0., 1000.);
        }
        o
    }
    pub fn sample(&self, frame: f32) -> GravityKey {
        let hi = self.gravity.partition_point(|k| k.frame as f32 <= frame);
        let a = if hi == 0 {
            GravityKey {
                frame: 0,
                acceleration: self.acceleration,
                direction: self.direction,
                noise: self.noise,
                noise_strength: self.noise_strength,
            }
        } else {
            self.gravity[hi - 1]
        };
        let Some(b) = self.gravity.get(hi) else {
            return a;
        };
        let t = ((frame - a.frame as f32) / b.frame.saturating_sub(a.frame).max(1) as f32)
            .clamp(0., 1.);
        GravityKey {
            frame: frame as u32,
            acceleration: a.acceleration + (b.acceleration - a.acceleration) * t,
            direction: a.direction.lerp(b.direction, t),
            noise: a.noise,
            noise_strength: a.noise_strength + (b.noise_strength - a.noise_strength) * t,
        }
    }
    pub(crate) fn actor_force(&self, tick: u32, id: Option<&str>) -> V {
        self.actor_force_with_wind(tick, id, &[])
    }
    pub(crate) fn actor_force_with_wind(&self, tick: u32, id: Option<&str>, track: &[WindKey]) -> V {
        let f = &self.forces;
        let keys = if track.is_empty() { &f.keys[..] } else { track };
        let mut force = if id.is_some_and(|s| f.gravity_excluded.contains(s)) {
            V::NEG_Y * 98.
        } else {
            self.force(tick)
        };
        if (f.wind.strength != 0. || !keys.is_empty()) && !id.is_some_and(|s| f.wind_excluded.contains(s)) {
            let wind = WindKey::at(keys, tick as f32 / (self.hz / 30) as f32, f.wind);
            let mut dir = wind.direction.normalize_or_zero();
            let mut strength = wind.strength;
            if strength > 0. && (f.variation > 0. || f.spread > 0.) {
                // Continuous in scene time, independent of seeking, solver rate and actor order.
                let noise = smooth_noise(self.seed ^ 0x3170b35, tick as f64 * 2. / self.hz as f64);
                strength = (strength * (1. + noise.x * f.variation * 0.01)).clamp(0., 100.);
                if f.spread > 0. {
                    let bend = V::new(noise.y, noise.z, noise.x).clamp_length_max(1.);
                    dir = Q::from_scaled_axis(dir.cross(bend) * f.spread.to_radians()) * dir;
                }
            }
            force += dir * (0.98 * strength);
        }
        force
    }
    fn force(&self, tick: u32) -> V {
        let g = self.sample(tick as f32 / (self.hz / 30) as f32);
        // Opposite gravity keys can interpolate through a nearly zero vector.
        let mut force = if g.direction.length_squared() < 1e-12 {
            V::ZERO
        } else {
            g.direction.normalize_or_zero() * g.acceleration
        };
        if g.noise && g.noise_strength > 0. {
            force += smooth_noise(self.seed, tick as f64 * 4. / self.hz as f64) * g.noise_strength;
        }
        force * 10.
    }
}

fn smooth_noise(seed: i32, phase: f64) -> V {
    let t = phase.fract() as f32;
    let jitter = |i: u32| {
        let s = (seed as u32).wrapping_mul(0x9e3779b9).wrapping_add(i);
        let scalar = |v: u32| {
            let mut n = v ^ s;
            n = (n ^ (n >> 16)).wrapping_mul(0x7feb352d);
            n = (n ^ (n >> 15)).wrapping_mul(0x846ca68b);
            ((n ^ (n >> 16)) >> 8) as f32 * (2. / 16777215.) - 1.
        };
        V::new(scalar(0x179b853d), scalar(0x99cb167b), scalar(0xcac331a3))
    };
    jitter(phase as u32).lerp(jitter(phase as u32 + 1), t * t * (3. - 2. * t))
}
fn finite(v: f32, fallback: f32) -> f32 {
    if v.is_finite() { v } else { fallback }
}
fn decay_per_tick(drag: f32, hz: u32) -> f32 {
    (1. - drag.clamp(0., 1.)).powf(1. / hz as f32)
}
fn spin(q: Q) -> V {
    if q.w < 0. { -q } else { q }.to_scaled_axis()
}
fn turn(q: Q, v: V) -> Q {
    if v.length_squared() < 1e-14 {
        return q;
    }
    (Q::from_scaled_axis(v) * q).normalize()
}
fn capped(v: V, max: f32) -> V {
    let len = v.length_squared();
    if len > max * max {
        v * (max / len.sqrt())
    } else {
        v
    }
}
const AXES: [V; 3] = [V::X, V::Y, V::Z];
#[derive(Clone, Copy, Default, Debug)]
struct Transfer {
    start: u32,
    end: u32,
    captured: f32,
    local: Joint,
}
#[derive(Clone, Copy, Default, Debug)]
struct Dynamic {
    world: Joint,
    velocity: V,
    omega: V,
    disabled: bool,
    transfer: Option<Transfer>,
}
#[derive(Clone, Copy, Default, Debug)]
struct Particle {
    state: Dynamic,
    bind: Q,
    offset: V,
    inv_mass: f32,
    inertia: V,
    reach: f32,
    radius: f32,
    size: V,
    shape: u8,
    segment: V,
    linear_decay: f32,
    angular_decay: f32,
    incoming: V,
    incoming_spin: V,
    previous: Joint,
}

impl Particle {
    fn new(body: &Body, m: &Model, o: &Options) -> Self {
        let size = body.size.abs().min(V::splat(1e4));
        let r = size.x.max(0.001);
        let h = size.y * 0.5;
        let dynamic = matches!(body.mode, 1 | 2) && body.mass > 0.;
        let inv = if dynamic {
            1. / body.mass.max(0.001)
        } else {
            0.
        };
        let reach = match body.shape {
            1 => size.length(),
            2 => r + h,
            _ => r,
        }
        .max(0.001);
        let specific = match body.shape {
            2 if o.modern => {
                let cylinder = 3. * h / (3. * h + 2. * r);
                let radial = (0.25 * r * r + h * h / 3.) * cylinder
                    + (1. - cylinder) * (0.4 * r * r + h * h + 0.75 * h * r);
                V::new(radial, r * r * (0.4 + 0.1 * cylinder), radial)
            }
            1 | 2 => {
                let half = if body.shape == 2 {
                    V::new(r, r + h, r)
                } else {
                    size
                };
                let v = half * half;
                V::new(v.y + v.z, v.x + v.z, v.x + v.y) / 3.
            }
            _ => V::splat(0.4 * r * r),
        };
        let offset = body.position - body.bone.map_or(V::ZERO, |i| m.bones[i].pos);
        Self {
            bind: scene::rotate(body.rotation),
            offset,
            inv_mass: inv,
            inertia: V::splat(inv) / specific.max(V::splat(0.0001)),
            size,
            shape: body.shape,
            reach,
            radius: r,
            linear_decay: decay_per_tick(body.linear_drag, o.hz),
            angular_decay: decay_per_tick(body.angular_drag, o.hz),
            ..Default::default()
        }
    }
    fn pose(&self, body: &Body, rig: &[Joint]) -> Joint {
        let t = body.bone.map_or(Joint::default(), |i| rig[i]);
        Joint {
            p: t.p + t.q * self.offset,
            q: t.q * self.bind,
        }
    }
    fn mass(&self) -> f32 {
        if self.state.disabled {
            0.
        } else {
            self.inv_mass
        }
    }
    fn angular(&self, v: V) -> V {
        if self.mass() == 0. {
            return V::ZERO;
        }
        let q = self.state.world.q;
        q * (self.inertia * (q.conjugate() * v))
    }
    fn impulse(&mut self, v: V) {
        if self.mass() == 0. {
            return;
        }
        self.state.world.q = turn(self.state.world.q, capped(v, 0.5));
    }
    fn arm_response(&self, arm: V, n: V) -> (V, f32) {
        let cross = arm.cross(n);
        let response = self.angular(cross);
        (response, self.mass() + response.dot(cross))
    }
    fn extent(&self, axis: V) -> f32 {
        if self.shape == 1 {
            self.size.dot((self.state.world.q.conjugate() * axis).abs())
        } else {
            self.radius + self.segment.dot(axis).abs()
        }
    }
}
#[derive(Clone, Copy, Default, Debug)]
struct Constraint {
    index: usize,
    free: bool,
    arm_a: V,
    arm_b: V,
    frame_a: Q,
    frame_b: Q,
    axial_a: V,
    axial_b: V,
    linear_lambda: V,
    angular_lambda: V,
}
impl Constraint {
    fn bind(index: usize, j: &JointLimit, m: &Model, body: &[Particle]) -> Option<Self> {
        if !j.supported() || j.a == j.b || j.a >= body.len() || j.b >= body.len() {
            return None;
        }
        let q = if j.kind == 2 {
            Q::IDENTITY
        } else {
            scene::rotate(j.rotation)
        };
        let attach = |i: usize| {
            let inv = body[i].bind.conjugate();
            let frame = inv * q;
            let axial = V::from_array(AXES.map(|unit| {
                let n = frame * unit;
                (n * n).dot(body[i].inertia)
            }));
            (inv * (j.position - m.bodies[i].position), frame, axial)
        };
        let (arm_a, frame_a, axial_a) = attach(j.a);
        let (arm_b, frame_b, axial_b) = attach(j.b);
        // Bone-aligned bodies keep the positional solve. Their anchors are
        // explicitly reattached to the skeleton at the end of each frame.
        let free = j.kind != 2 && m.bodies[j.a].mode != 2 && m.bodies[j.b].mode != 2;
        Some(Self {
            index,
            free,
            arm_a,
            arm_b,
            frame_a,
            frame_b,
            axial_a,
            axial_b,
            ..Default::default()
        })
    }
    // For ordinary six-axis joints, solve the velocities of the two bodies
    // before moving either pivot. Work in displacements per tick throughout.
    fn solve_motion(&mut self, j: &JointLimit, a: &mut Particle, b: &mut Particle, dt: f32) {
        let (ma, mb) = (a.mass(), b.mass());
        if ma + mb == 0. {
            return;
        }
        let dt2 = if j.kind == 0 { dt * dt } else { 0. };
        let (pa, pb) = (a.state.world, b.state.world);
        let (qa, qb) = (pa.q * self.frame_a, pb.q * self.frame_b);
        let mut va = a.incoming * dt;
        let mut vb = b.incoming * dt;
        let mut wa = a.incoming_spin * dt;
        let mut wb = b.incoming_spin * dt;

        // The X and Z rotations belong to opposite joint frames. At the
        // singularity use the parent frame instead of normalizing a zero axis.
        let (x, y, z) = (qb.conjugate() * qa).normalize().to_euler(EulerRot::XYZ);
        let angles = V::new(x, y, z);
        let (first, last) = (qb * V::X, qa * V::Z);
        let mid = last.cross(first);
        let axes = if mid.length_squared() > 1e-8 {
            let n = mid.normalize();
            [n.cross(last), n, first.cross(n)]
        } else {
            AXES.map(|e| qa * e)
        };
        for (i, axis) in axes.into_iter().enumerate() {
            let ta = a.angular(axis);
            let tb = b.angular(axis);
            let impulse = motion_impulse(
                angles[i], j.angle_min[i], j.angle_max[i], (wa - wb).dot(axis),
                j.angular_spring[i] * dt2, (ta + tb).dot(axis), &mut self.angular_lambda[i],
            );
            wa -= ta * impulse;
            wb += tb * impulse;
        }
        let ra = pa.q * self.arm_a;
        let rb = pb.q * self.arm_b;
        let offset = pb.p + rb - pa.p - ra;
        for (i, unit) in AXES.into_iter().enumerate() {
            let n = qa * unit;
            let ca = ra.cross(n);
            let cb = rb.cross(n);
            let ta = a.angular(ca);
            let tb = b.angular(cb);
            let speed = (vb - va).dot(n) + wb.dot(cb) - wa.dot(ca);
            let impulse = motion_impulse(
                offset.dot(n), j.lower[i], j.upper[i], speed, j.linear_spring[i] * dt2,
                ma + mb + ta.dot(ca) + tb.dot(cb), &mut self.linear_lambda[i],
            );
            va += n * (ma * impulse);
            vb -= n * (mb * impulse);
            wa += ta * impulse;
            wb -= tb * impulse;
        }
        if ma > 0. {
            a.incoming = va / dt;
            a.incoming_spin = capped(wa, std::f32::consts::FRAC_PI_4) / dt;
        }
        if mb > 0. {
            b.incoming = vb / dt;
            b.incoming_spin = capped(wb, std::f32::consts::FRAC_PI_4) / dt;
        }
    }
    fn solve(
        &mut self,
        j: &JointLimit,
        a: &mut Particle,
        b: &mut Particle,
        dt2: f32,
        modern: bool,
    ) {
        let mass = a.mass() + b.mass();
        if mass <= 0. {
            return;
        }
        let point = j.kind == 2;
        let stiffness = if j.kind == 0 { dt2 } else { 0. };
        if modern {
            for i in 0..3 {
                let ra = a.state.world.q * self.arm_a;
                let rb = b.state.world.q * self.arm_b;
                let n = if point {
                    AXES[i]
                } else {
                    a.state.world.q * (self.frame_a * AXES[i])
                };
                let value = (b.state.world.p + rb - a.state.world.p - ra).dot(n);
                let (lower, upper) = if point {
                    (0., 0.)
                } else {
                    (j.lower[i], j.upper[i])
                };
                let spring = j.linear_spring[i] * stiffness;
                if inactive_axis(value, lower, upper, spring) {
                    continue;
                }
                let (ta, ia) = a.arm_response(ra, n);
                let (tb, ib) = b.arm_response(rb, n);
                let amount = xpbd(
                    value,
                    lower,
                    upper,
                    spring,
                    ia + ib,
                    &mut self.linear_lambda[i],
                );
                displace(a, b, n, ta, tb, amount);
            }
            if point {
                return;
            }
            for i in 0..3 {
                let basis = a.state.world.q * self.frame_a;
                let angle = spin((b.state.world.q * self.frame_b).conjugate() * basis)[i];
                let spring = j.angular_spring[i] * stiffness;
                if inactive_axis(angle, j.angle_min[i], j.angle_max[i], spring) {
                    continue;
                }
                let axis = basis * AXES[i];
                let ta = a.angular(axis);
                let tb = b.angular(axis);
                let amount = xpbd(
                    angle,
                    j.angle_min[i],
                    j.angle_max[i],
                    spring,
                    (ta + tb).dot(axis),
                    &mut self.angular_lambda[i],
                );
                a.impulse(-ta * amount);
                b.impulse(tb * amount);
            }
        } else {
            let ra = a.state.world.q * self.arm_a;
            let rb = b.state.world.q * self.arm_b;
            let mut error = b.state.world.p + rb - a.state.world.p - ra;
            if !point && (j.lower != V::ZERO || j.upper != V::ZERO) {
                let q = a.state.world.q * self.frame_a;
                error = q * residual(
                    q.conjugate() * error,
                    j.lower,
                    j.upper,
                    j.linear_spring * (mass * stiffness),
                );
            }
            let len = error.length();
            if len > 1e-6 {
                let n = error / len;
                let (ta, ia) = a.arm_response(ra, n);
                let (tb, ib) = b.arm_response(rb, n);
                let amount = len / (ia + ib);
                a.state.world.p += n * (amount * a.mass());
                b.state.world.p -= n * (amount * b.mass());
                a.impulse(capped(ta * amount, 0.35));
                b.impulse(capped(-tb * amount, 0.35));
            }
            if point {
                return;
            }
            let basis = a.state.world.q * self.frame_a;
            let relative = (b.state.world.q * self.frame_b).conjugate() * basis;
            let (x, y, z) = relative.normalize().to_euler(EulerRot::XYZ);
            let value = V::new(x, y, z);
            let ia = if a.mass() > 0. { self.axial_a } else { V::ZERO };
            let ib = if b.mass() > 0. { self.axial_b } else { V::ZERO };
            let error = residual(
                value,
                j.angle_min,
                j.angle_max,
                j.angular_spring * (ia + ib) * stiffness,
            );
            if error.length_squared() < 1e-12 {
                return;
            }
            let goal = value - error;
            let correction = basis
                * spin(relative.conjugate() * Q::from_euler(EulerRot::XYZ, goal.x, goal.y, goal.z));
            let wa = correction.dot(a.angular(correction));
            let wb = correction.dot(b.angular(correction));
            if wa + wb > 0. {
                a.state.world.q = turn(a.state.world.q, correction * (wa / (wa + wb)));
                b.state.world.q = turn(b.state.world.q, -correction * (wb / (wa + wb)));
            }
        }
    }
}
// A locked or overextended axis recovers part of the error each tick.
// Inside its range a spring contributes once, regardless of iteration count.
// Clamp its impulse to avoid reversing a stiff joint through equilibrium.
fn motion_impulse(
    value: f32, lo: f32, hi: f32, speed: f32, spring: f32, inv: f32, sum: &mut f32,
) -> f32 {
    if inv <= 0. {
        return 0.;
    }
    const RECOVERY: f32 = 0.475;
    let previous = *sum;
    if lo == hi {
        return (speed + (value - lo) * RECOVERY) / inv;
    }
    *sum = if lo < hi && value < lo {
        (previous + (speed + (value - lo) * RECOVERY) / inv).min(0.)
    } else if lo < hi && value > hi {
        (previous + (speed + (value - hi) * RECOVERY) / inv).max(0.)
    } else {
        let force = value * spring.clamp(0., inv.recip());
        let next = value + speed - (force - previous) * inv;
        if lo < hi && (next < lo || next > hi) {
            force + (next - next.clamp(lo, hi)) / inv
        } else {
            force
        }
    };
    *sum - previous
}
fn residual(value: V, lo: V, hi: V, k: V) -> V {
    let mut target = value / (V::ONE + k.max(V::ZERO) / 5.);
    for i in 0..3 {
        if lo[i] <= hi[i] {
            target[i] = target[i].clamp(lo[i], hi[i]);
        }
    }
    value - target
}
// Within a free interval without an active spring, xpbd returns zero and
// keeps lambda unchanged for every inverse mass. Skip the inertia transforms.
fn inactive_axis(value: f32, lo: f32, hi: f32, spring: f32) -> bool {
    (spring <= 0. || lo == hi) && (lo > hi || (lo <= value && value <= hi))
}
fn xpbd(v: f32, lo: f32, hi: f32, k: f32, inv: f32, lambda: &mut f32) -> f32 {
    if inv <= 0. {
        return 0.;
    }
    let mut delta = 0.;
    if k > 0. && lo != hi {
        delta = (k * v - *lambda) / (1. + k * inv);
        *lambda += delta;
    }
    if lo <= hi {
        let goal = v - inv * delta;
        if goal < lo {
            return (v - lo) / inv;
        }
        if goal > hi {
            return (v - hi) / inv;
        }
    }
    delta
}
fn displace(a: &mut Particle, b: &mut Particle, n: V, ta: V, tb: V, amount: f32) {
    a.state.world.p += n * (amount * a.mass());
    b.state.world.p -= n * (amount * b.mass());
    a.impulse(ta * amount);
    b.impulse(-tb * amount);
}

fn pair<T>(v: &mut [T], a: usize, b: usize) -> (&mut T, &mut T) {
    if a < b {
        let (l, r) = v.split_at_mut(b);
        (&mut l[a], &mut r[0])
    } else {
        let (l, r) = v.split_at_mut(a);
        (&mut r[0], &mut l[b])
    }
}

// Return the minimum translation to separate A from B, pointing toward A.
fn separate(a: &Particle, b: &Particle) -> V {
    let offset = a.state.world.p - b.state.world.p;
    if a.shape == 1 && b.shape == 1 {
        let mut result = V::ZERO;
        let mut shortest = f32::INFINITY;
        let mut test = |axis: V| {
            let length = axis.length_squared();
            if length < 1e-10 {
                return true;
            }
            let n = axis / length.sqrt();
            let d = offset.dot(n);
            let penetration = a.extent(n) + b.extent(n) - d.abs();
            if penetration <= 0. {
                return false;
            }
            if penetration < shortest {
                shortest = penetration;
                result = n * penetration.copysign(d);
            }
            true
        };
        let aa = AXES.map(|v| a.state.world.q * v);
        let bb = AXES.map(|v| b.state.world.q * v);
        for axis in aa.into_iter().chain(bb) {
            if !test(axis) {
                return V::ZERO;
            }
        }
        for x in aa {
            for y in bb {
                if !test(x.cross(y)) {
                    return V::ZERO;
                }
            }
        }
        return result;
    }
    if a.shape == 1 {
        return -capsule_box(b, a);
    }
    if b.shape == 1 {
        return capsule_box(a, b);
    }
    let (x, y) = nearest_segments(offset, a.segment, b.segment);
    let delta = offset + a.segment * x - b.segment * y;
    let length = delta.length();
    if length >= a.radius + b.radius {
        return V::ZERO;
    }
    let n = if length > 1e-6 {
        delta / length
    } else {
        offset.normalize_or(V::Y)
    };
    n * (a.radius + b.radius - length)
}
// Capsule half-axes are parameterized on [-1, 1]. Use the same closest
// points for penetration, torque and restitution, even for skew segments.
fn nearest_segments(offset: V, u: V, v: V) -> (f32, f32) {
    let uu = u.length_squared();
    let vv = v.length_squared();
    let uv = u.dot(v);
    let du = offset.dot(u);
    let dv = offset.dot(v);
    let det = uu * vv - uv * uv;
    let mut x = if det > 1e-12 {
        ((uv * dv - du * vv) / det).clamp(-1., 1.)
    } else {
        0.
    };
    let y = if vv > 1e-12 {
        ((dv + x * uv) / vv).clamp(-1., 1.)
    } else {
        0.
    };
    if uu > 1e-12 {
        x = ((uv * y - du) / uu).clamp(-1., 1.)
    }
    (x, y)
}
fn capsule_box(a: &Particle, b: &Particle) -> V {
    let q = b.state.world.q;
    let center = q.conjugate() * (a.state.world.p - b.state.world.p);
    let axis = q.conjugate() * a.segment;
    let size = b.size;
    if (center.abs() - size - axis.abs())
        .max(V::ZERO)
        .length_squared()
        >= a.radius * a.radius
    {
        return V::ZERO;
    }
    let mut lo = -1.;
    let mut hi = 1.;
    let mut nearest = V::ZERO;
    for _ in 0..20 {
        let t = (lo + hi) * 0.5;
        let p = center + axis * t;
        nearest = p - p.clamp(-size, size);
        let slope = axis.dot(nearest);
        if slope.abs() < 1e-9 {
            break;
        }
        if slope > 0. { hi = t } else { lo = t }
    }
    let d = nearest.length();
    if d >= a.radius {
        return V::ZERO;
    }
    if d > 1e-6 {
        return q * (nearest * ((a.radius - d) / d));
    }
    let mut shortest = f32::INFINITY;
    let mut result = V::ZERO;
    for test in AXES.into_iter().chain(AXES.map(|n| axis.cross(n))) {
        if let Some(n) = test.try_normalize() {
            let at = center.dot(n);
            let depth = size.dot(n.abs()) + axis.dot(n).abs() + a.radius - at.abs();
            if depth < shortest {
                shortest = depth;
                result = n * depth.max(0.).copysign(at);
            }
        }
    }
    q * result
}
fn contact_arm(a: &Particle, n: V, other: V) -> V {
    let delta = other - a.state.world.p;
    if a.shape == 1 {
        let q = a.state.world.q;
        let normal = q.conjugate() * n;
        let mut local = (q.conjugate() * delta).clamp(-a.size, a.size);
        for i in 0..3 {
            if normal[i].abs() > 1e-4 {
                local[i] = a.size[i].copysign(normal[i]);
            }
        }
        return q * local;
    }
    let along = a.segment.dot(n);
    let scale = if along.abs() > 1e-4 {
        along.signum()
    } else {
        (a.segment.dot(delta) / a.segment.length_squared().max(1e-9)).clamp(-1., 1.)
    };
    n * a.radius + a.segment * scale
}
fn contact_arms(a: &Particle, b: &Particle, n: V) -> (V, V) {
    if a.shape == 1 || b.shape == 1 {
        return (
            contact_arm(a, -n, b.state.world.p),
            contact_arm(b, n, a.state.world.p),
        );
    }
    let (s, t) = nearest_segments(a.state.world.p - b.state.world.p, a.segment, b.segment);
    (a.segment * s - n * a.radius, b.segment * t + n * b.radius)
}
#[derive(Clone, Copy, Debug)]
struct Contact {
    a: usize,
    b: usize,
    n: V,
    turns: bool,
}
fn resolve(a: &mut Particle, b: &mut Particle, n: V, turns: bool, ma: &Body, mb: &Body) {
    let (ra, rb) = if turns {
        contact_arms(a, b, n)
    } else {
        (V::ZERO, V::ZERO)
    };
    let v = a.incoming + a.incoming_spin.cross(ra) - b.incoming - b.incoming_spin.cross(rb);
    let approaching = -v.dot(n);
    if approaching <= 1e-6 {
        return;
    }
    let bounce = (ma.restitution * mb.restitution).clamp(0., 1.);
    let eff = |axis: V| a.arm_response(ra, axis).1 + b.arm_response(rb, axis).1;
    // Projection already modified the outgoing velocity. Apply just the
    // remaining change to reach the requested bounce instead of adding a
    // second bounce on top of that projection.
    let projected = |body: &Particle, arm: V| {
        if body.mass() > 0. {
            body.state.velocity + body.state.omega.cross(arm)
        } else {
            body.incoming + body.incoming_spin.cross(arm)
        }
    };
    let velocity = projected(a, ra) - projected(b, rb);
    let outward = velocity.dot(n);
    let inv = eff(n).max(1e-8);
    let j = approaching * (1. + bounce) / inv;
    let mut impulse = ((approaching * bounce - outward) / inv) * n;
    let tangent = velocity - n * outward;
    if let Some(t) = tangent.try_normalize() {
        let grip = (ma.friction * mb.friction).clamp(0., 10.);
        impulse -= t * (grip * j).min(tangent.length() / eff(t).max(1e-8));
    }
    for (body, arm, delta) in [(a, ra, impulse), (b, rb, -impulse)] {
        if body.mass() > 0. {
            body.state.velocity = capped(body.state.velocity + delta * body.mass(), 150.);
            body.state.omega = capped(body.state.omega + body.angular(arm.cross(delta)), 36.);
        }
    }
}
#[derive(Clone, Copy, Debug, Default)]
struct ImpulseSum {
    stop: bool,
    active: bool,
    linear: V,
    torque: V,
    local_linear: V,
    local_torque: V,
}

impl ImpulseSum {
    fn collect(a: &Actor, weights: &[f32], sums: &mut [Self]) {
        // The safety caps apply to the total impulse, not the individual
        // entries. Opposite local and global offsets must be able to cancel.
        sums.fill(ImpulseSum::default());
        for &(morph, entry) in &a.model.impulses {
            let weight = weights[morph];
            if weight == 0. || !weight.is_finite() {
                continue;
            }
            let Some(sum) = sums.get_mut(entry.rigid) else {
                continue;
            };
            sum.active = true;
            if entry.linear == V::ZERO && entry.angular == V::ZERO {
                sum.stop = true;
            } else if entry.local {
                sum.local_linear += entry.linear * weight;
                sum.local_torque += entry.angular * weight;
            } else {
                sum.linear += entry.linear * weight;
                sum.torque += entry.angular * weight;
            }
        }
    }
}

#[derive(Clone, Debug, Default)]
struct Solver {
    particles: Vec<Particle>,
    constraints: Vec<Constraint>,
    drivers: Vec<Option<usize>>,
    order: Vec<usize>,
    sweep: Vec<SweepEntry>,
    contacts: Vec<Contact>,
    fractional: Vec<Dynamic>,
    impulse_sums: Vec<ImpulseSum>,
    impulse_frame: Option<u32>,
    #[cfg(test)]
    stages: Option<[std::time::Duration; 2]>,
}

// Keep the values that reject most pairs in the sorted array. Both group
// masks are immutable until the physics model changes.
#[derive(Clone, Copy, Debug)]
struct SweepEntry {
    index: usize,
    left: f32,
    group: u16,
    mask: u16,
}

/// A live clock contains body state, not the displayed skeleton. Walk back
/// from every possible input to that state, once per edited model. A child
/// of a simulated bone can still be posed freely if it feeds nothing back.
pub(crate) fn visual_bones<'a>(
    scene: &Scene, changes: impl Iterator<Item = (usize, &'a str)>,
) -> bool {
    use std::collections::{HashMap, HashSet};
    let mut groups = HashMap::new();
    for (actor, name) in changes {
        let (names, _) = groups.entry(actor).or_insert_with(|| (HashSet::new(), Vec::new()));
        names.insert(name);
    }
    if groups.is_empty() {
        return true;
    }
    if !scene.actors.iter().any(|a| !a.model.bodies.is_empty()) {
        return false; // No live clock to preserve.
    }
    // A checkpoint may predate a change of external parent. Even a model
    // without its own bodies can drive another model on part of the timeline.
    for links in scene.actors.iter().flat_map(|a| &a.motion.switches)
        .filter_map(|key| key.parents.as_ref())
    {
        for (actor, bone) in links.values().filter_map(|link| link.parent) {
            if let Some((_, roots)) = groups.get_mut(&actor) {
                roots.push(bone);
            }
        }
    }
    groups.into_iter().all(|(actor, (mut names, mut pending))| {
        let Some(actor) = scene.actors.get(actor) else { return false };
        let m = &actor.model;
        pending.extend(m.bodies.iter().filter_map(|body| body.bone));
        // All IK chains share a work budget, including the post-physics pass.
        for ik in &m.iks {
            pending.extend([ik.target, ik.effector]);
            pending.extend(ik.links.iter().copied());
        }
        let mut seen = vec![false; m.bones.len()];
        while let Some(i) = pending.pop() {
            let Some(bone) = m.bones.get(i) else { return false };
            if std::mem::replace(&mut seen[i], true) {
                continue;
            }
            if names.contains(bone.name.as_str()) {
                return false;
            }
            pending.extend(bone.parent);
            pending.extend(bone.grant);
        }
        // Check all aliases above before accepting any matching channel.
        for bone in &m.bones {
            names.remove(bone.name.as_str());
            if names.is_empty() {
                return true;
            }
        }
        false
    })
}

fn sorted_bones(m: &Model) -> Vec<usize> {
    let mut visited = vec![false; m.bones.len()];
    let mut order = Vec::with_capacity(visited.len());
    let mut chain = vec![];
    for i in 0..visited.len() {
        let mut node = Some(i);
        while let Some(j) = node.filter(|&j| j < visited.len() && !visited[j]) {
            visited[j] = true;
            chain.push(j);
            node = m.bones[j].parent;
        }
        order.extend(chain.drain(..).rev());
    }
    order
}
fn blend(a: Joint, b: Joint, t: f32) -> Joint {
    Joint {
        p: a.p.lerp(b.p, t),
        q: a.q.slerp(b.q, t),
    }
}

impl crate::motion::Motion {
    pub(crate) fn physics_track(&self, name: &str, f: f32) -> Option<(&[crate::motion::BoneKey], &[u32])> {
        if let Some(t) = self.overlays.bones.get(name) {
            return Some(match t.section(f) {
                Some(s) => (&s.keys, &s.flags),
                None => (&t.base, &t.flags),
            });
        }
        Some((self.bones.get(name)?, self.physics_off.get(name)?))
    }
}

fn off(a: &Actor, bone: usize, frame: f32) -> bool {
    let name = &a.model.bones[bone].name;
    let Some((keys,flags)) = a.motion.physics_track(name, frame) else { return false };
    let i = keys.partition_point(|k| k.frame as f32 <= frame);
    i > 0 && flags.contains(&keys[i - 1].frame)
}

impl Solver {
    fn new(a: &Actor, o: &Options, rig: &[Joint], frame: f32) -> Self {
        let m = &a.model;
        if m.bodies.is_empty() {
            return Self::default();
        }
        let mut drivers = vec![None; m.bones.len()];
        let mut particles = Vec::with_capacity(m.bodies.len());
        let mut allowed = [0u16; 16];
        let mut dynamic = [0u16; 16];
        for (i, b) in m.bodies.iter().enumerate() {
            let mut particle = Particle::new(b, m, o);
            let start = particle.pose(b, rig);
            particle.state.world = start;
            particle.previous = start;
            if let Some(bone) = b.bone.filter(|_| particle.inv_mass > 0.) {
                drivers[bone] = Some(i);
                particle.state.disabled = off(a, bone, frame);
            }
            if b.group < 16 {
                for j in 0..16 {
                    if b.mask & (1 << j) != 0 {
                        allowed[j] |= 1 << b.group;
                        if particle.inv_mass > 0. {
                            dynamic[j] |= 1 << b.group;
                        }
                    }
                }
            }
            particles.push(particle);
        }
        let sweep = m
            .bodies
            .iter()
            .enumerate()
            .filter_map(|(i, b)| {
                let groups = if particles[i].inv_mass > 0. {
                    &allowed
                } else {
                    &dynamic
                };
                (b.group < 16 && groups[b.group as usize] & b.mask != 0).then(|| SweepEntry {
                    index: i, left: 0., group: 1 << b.group, mask: b.mask,
                })
            })
            .collect();
        let constraints = m
            .joints
            .iter()
            .enumerate()
            .filter_map(|(i, j)| Constraint::bind(i, j, m, &particles))
            .collect();
        Self {
            constraints,
            particles,
            drivers,
            order: sorted_bones(m),
            sweep,
            contacts: vec![],
            fractional: vec![],
            impulse_frame: None,
            #[cfg(test)]
            stages: None,
            impulse_sums: if m.impulses.is_empty() {
                vec![]
            } else {
                vec![ImpulseSum::default(); m.bodies.len()]
            },
        }
    }

    fn collide(&mut self, m: &Model, modern: bool) {
        for p in &mut self.particles {
            if p.shape == 2 {
                p.segment = p.state.world.q * V::Y * (0.5 * p.size.y);
            }
        }
        for entry in &mut self.sweep {
            let p = &self.particles[entry.index];
            entry.left = p.state.world.p.x - p.reach;
        }
        self.sweep.sort_unstable_by(|a, b| {
            a.left.total_cmp(&b.left).then_with(|| a.index.cmp(&b.index))
        });
        let mut budget = 8192usize.max(self.particles.len() * 48);
        for (k, first) in self.sweep.iter().enumerate() {
            let i = first.index;
            let mut right = self.particles[i].state.world.p.x + self.particles[i].reach;
            for second in &self.sweep[k + 1..] {
                if budget == 0 {
                    return;
                }
                budget -= 1;
                if second.left > right {
                    break;
                }
                if first.mask & second.group == 0 || second.mask & first.group == 0 {
                    continue;
                }
                let j = second.index;
                let (a, b) = (&self.particles[i], &self.particles[j]);
                if a.mass() + b.mass() <= 0. {
                    continue;
                }
                let r = a.reach + b.reach;
                if a.state.world.p.distance_squared(b.state.world.p) > r * r {
                    continue;
                }
                let delta = separate(a, b);
                let d = delta.length();
                if d <= 1e-7 {
                    continue;
                }
                let n = delta / d;
                let turns = modern
                    || m.bodies[i].mode == 2
                    || m.bodies[j].mode == 2
                    || (a.mass() > 0. && a.shape == 2 && b.shape != 1)
                    || (b.mass() > 0. && b.shape == 2 && a.shape != 1);
                if !self
                    .contacts
                    .iter()
                    .any(|c| (c.a == i && c.b == j) || (c.b == i && c.a == j))
                {
                    self.contacts.push(Contact {
                        a: i,
                        b: j,
                        n,
                        turns,
                    });
                }
                let (a, b) = pair(&mut self.particles, i, j);
                if turns {
                    let (arm_a, arm_b) = contact_arms(a, b, n);
                    let (ta, ia) = a.arm_response(arm_a, n);
                    let (tb, ib) = b.arm_response(arm_b, n);
                    displace(a, b, n, ta, tb, d / (ia + ib).max(1e-8));
                    for body in [&mut *a, b] {
                        if body.shape == 2 {
                            body.segment = body.state.world.q * V::Y * (0.5 * body.size.y);
                        }
                    }
                } else {
                    let push = delta / (a.mass() + b.mass());
                    a.state.world.p += push * a.mass();
                    b.state.world.p -= push * b.mass();
                }
                // A contact may move the first particle into another pair
                // in this sweep. Its right edge must follow the displacement.
                right = a.state.world.p.x + a.reach;
            }
        }
    }

    fn remember_impulses(&mut self, a: &Actor, frame: u32, weights: &[f32]) {
        self.impulse_frame = Some(frame);
        ImpulseSum::collect(a, weights, &mut self.impulse_sums);
    }

    fn impulses(&mut self, a: &Actor, frame: u32) {
        if self.impulse_sums.is_empty() {
            return;
        }
        // The preceding displayed frame may have had a temporary expression
        // override. Re-sample the motion only on a gap or checkpoint restore.
        if self.impulse_frame != Some(frame) {
            self.remember_impulses(a, frame, &scene::morph_weights(a, frame as f32));
        }
        for (p, sum) in self.particles.iter_mut().zip(&self.impulse_sums) {
            if !sum.active || p.mass() == 0. {
                continue;
            }
            if sum.stop {
                p.state.velocity = V::ZERO;
                p.state.omega = V::ZERO;
            }
            // Local offsets share the body's orientation, including the bind rotation.
            let linear = sum.linear + p.state.world.q * sum.local_linear;
            let torque = sum.torque + p.state.world.q * sum.local_torque;
            let vel = p.state.velocity + linear * p.mass();
            let spin = p.state.omega + torque * (p.mass() / (0.4 * p.reach * p.reach).max(0.0001));
            if vel.length_squared().is_finite() {
                p.state.velocity = capped(vel, 150.)
            }
            if spin.length_squared().is_finite() {
                p.state.omega = capped(spin, 36.)
            }
        }
    }

    fn advance(&mut self, a: &Actor, rig: &[Joint], o: &Options, first: u32, span: f32) {
        // Authored anchors are evaluated once per 30 fps interval. Interpolate
        // the collider (including its bone offset), not an intermediate chain
        // of nonlinear FK / IK rotations at each solver tick.
        for i in 0..(span + 1e-6).floor() as u32 {
            self.step(a, rig, o, first + i + 1, (span - i as f32).recip().min(1.));
        }
    }
    fn step(&mut self, a: &Actor, rig: &[Joint], o: &Options, tick: u32, fraction: f32) {
        if self.particles.is_empty() {
            return;
        }
        let m = &a.model;
        let hz = o.hz as f32;
        let dt = 1. / hz;
        let gravity = o.actor_force(tick, m.actor_guid.as_deref());
        let ticks = o.hz / 30;
        if (tick - 1) % ticks == 0 {
            self.impulses(a, (tick - 1) / ticks)
        }
        for (body, def) in self.particles.iter_mut().zip(&m.bodies) {
            body.previous = body.state.world;
            if body.mass() == 0. {
                let end = body.pose(def, rig);
                let goal = if fraction < 1. {
                    blend(body.previous, end, fraction)
                } else {
                    end
                };
                body.state.world = goal;
                body.incoming = (goal.p - body.previous.p) * hz;
                body.incoming_spin = spin(goal.q * body.previous.q.conjugate()) * hz;
            } else {
                let s = &mut body.state;
                s.velocity = (s.velocity + gravity * dt) * body.linear_decay;
                s.omega *= body.angular_decay;
                body.incoming = s.velocity;
                body.incoming_spin = s.omega;
            }
        }
        self.contacts.clear();
        for c in &mut self.constraints {
            c.linear_lambda = V::ZERO;
            c.angular_lambda = V::ZERO;
        }
        let has_motion = !o.modern && self.constraints.iter().any(|c| c.free);
        if has_motion {
            // Iterate in model order so motion travels from root to tip.
            for _ in 0..10 {
                for c in self.constraints.iter_mut().filter(|c| c.free) {
                    let j = &m.joints[c.index];
                    let (a, b) = pair(&mut self.particles, j.a, j.b);
                    c.solve_motion(j, a, b, dt);
                }
            }
        }
        for body in &mut self.particles {
            if body.mass() > 0. {
                let p = &mut body.state.world;
                p.p += body.incoming * dt;
                p.q = turn(p.q, body.incoming_spin * dt);
            }
        }
        let passes = if o.modern { 8 } else { 5 };
        for pass in 0..passes {
            #[cfg(test)]
            let before = self.stages.map(|_| std::time::Instant::now());
            let n = self.constraints.len();
            for j in 0..n {
                let c = &mut self.constraints[if pass % 2 == 0 { j } else { n - 1 - j }];
                if c.free && !o.modern {
                    continue;
                }
                let def = &m.joints[c.index];
                let (a, b) = pair(&mut self.particles, def.a, def.b);
                c.solve(def, a, b, dt * dt, o.modern);
            }
            #[cfg(test)]
            let middle = self.stages.map(|_| std::time::Instant::now());
            self.collide(m, o.modern);
            #[cfg(test)]
            if let (Some(times), Some(t0), Some(t1)) = (&mut self.stages, before, middle) {
                times[0] += t1 - t0;
                times[1] += t1.elapsed();
            }
            if o.floor {
                for p in &mut self.particles {
                    if p.mass() > 0. {
                        p.state.world.p.y = p.state.world.p.y.max(p.extent(V::Y));
                    }
                }
            }
        }
        for (body, def) in self.particles.iter_mut().zip(&m.bodies) {
            if body.mass() == 0. {
                continue;
            }
            let p = body.state.world;
            if !p.p.is_finite() || !p.q.is_finite() {
                body.state = Dynamic {
                    world: body.pose(def, rig),
                    ..Default::default()
                };
                continue;
            }
            let mut v = capped((p.p - body.previous.p) * hz, 150.);
            if o.floor && p.p.y <= body.extent(V::Y) + 1e-6 {
                let grip = (1. - def.friction * 24. * dt).clamp(0., 1.);
                v.x *= grip;
                v.z *= grip;
                v.y = (-body.incoming.y * def.restitution.clamp(0., 1.)).max(0.);
            }
            body.state.velocity = v;
            body.state.omega = capped(spin(p.q * body.previous.q.conjugate()) * hz, 36.);
        }
        for c in &self.contacts {
            let (a, b) = pair(&mut self.particles, c.a, c.b);
            resolve(a, b, c.n, c.turns, &m.bodies[c.a], &m.bodies[c.b]);
        }
        if tick % ticks == 0 {
            for (body, def) in self.particles.iter_mut().zip(&m.bodies) {
                if let Some(i) = def.bone.filter(|_| body.inv_mass > 0.) {
                    let disabled = off(a, i, (tick / ticks) as f32);
                    if body.state.disabled != disabled {
                        body.state = Dynamic {
                            world: body.pose(def, rig),
                            disabled,
                            ..Default::default()
                        };
                    }
                }
            }
        }
    }

    fn evaluate(
        &mut self,
        a: &Actor,
        rig: &mut Skeleton,
        frame: f32,
        blend_keys: bool,
        commit: bool,
    ) {
        if self.particles.is_empty() {
            return;
        }
        if !self.impulse_sums.is_empty() && frame.fract() == 0.
            && let Some(weights) = &rig.resolved_weights
        {
            self.remember_impulses(a, frame as u32, weights);
        }
        for &i in &self.order {
            let bone = &a.model.bones[i];
            rig.refresh(i, &a.model);
            let keyed = rig[i];
            let Some(id) = self.drivers[i] else { continue };
            let particle = &mut self.particles[id];
            if particle.state.disabled {
                continue;
            }
            let q = (particle.state.world.q * particle.bind.conjugate()).normalize();
            let pin = a.model.bodies[id].mode == 2;
            let p = if pin {
                keyed.p
            } else {
                particle.state.world.p - q * particle.offset
            };
            let mut simulated = Joint { p, q };
            if blend_keys
                && let Some((keys, flags)) = a.motion.physics_track(&bone.name, frame)
            {
                let next = keys.partition_point(|k| k.frame as f32 <= frame);
                if next > 0
                    && next < keys.len()
                    && flags.contains(&keys[next].frame)
                    && !flags.contains(&keys[next - 1].frame)
                {
                    let start = keys[next - 1].frame;
                    let end = keys[next].frame;
                    let (key_offset, key_rotation) = scene::bone(keys, frame);
                    let basis = rig.key_space_rotation(i, &a.model);
                    let parent_inv = basis.conjugate();
                    // Preserve current grant / morph terms. Only the motion
                    // channel should blend back to its authored OFF key.
                    let anchor = particle
                        .state
                        .transfer
                        .filter(|s| s.start == start && s.end == end);
                    if let Some(anchor) = anchor.filter(|s| frame > s.captured) {
                        let target = Joint {
                            p: keys[next].pos,
                            q: keys[next].rot,
                        };
                        let fraction =
                            (frame - anchor.captured) / (end as f32 - anchor.captured).max(1.);
                        let at = blend(anchor.local, target, fraction);
                        simulated.p = keyed.p + basis * (at.p - key_offset);
                        simulated.q =
                            (basis * at.q * key_rotation.conjugate() * parent_inv * keyed.q)
                                .normalize();
                    } else if commit {
                        particle.state.transfer = Some(Transfer {
                            start,
                            end,
                            captured: frame,
                            local: Joint {
                                p: key_offset + parent_inv * (simulated.p - keyed.p),
                                q: (parent_inv
                                    * simulated.q
                                    * keyed.q.conjugate()
                                    * basis
                                    * key_rotation)
                                    .normalize(),
                            },
                        });
                    }
                    if commit && anchor.is_some_and(|s| frame > s.captured) {
                        particle.state.world = Joint {
                            p: simulated.p + simulated.q * particle.offset,
                            q: simulated.q * particle.bind,
                        };
                        particle.state.velocity = V::ZERO;
                        particle.state.omega = V::ZERO;
                    }
                } else if commit {
                    particle.state.transfer = None
                }
            }
            if pin && commit {
                particle.state.world.p = simulated.p + simulated.q * particle.offset;
            }
            rig.pin(i, simulated);
        }
    }
}
pub(crate) const MAX_BAKED: usize = 28 * 1024 * 1024;
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Track {
    actor: usize,
    index: usize,
    name: String,
    bind: V,
    parent: Option<usize>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Frozen {
    #[serde(default)]
    gpu: bool,
    start: u32,
    end: u32,
    tracks: Vec<Track>,
    samples: Vec<Joint>,
}

// A global freeze skips directly to the first live frame after the span.
// Per-model ranges may overlap. Pin covered models and advance the others
// on the regular clock.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(untagged)]
enum Clips {
    Global(Frozen),
    Models(Vec<Frozen>),
}
impl<'de> Deserialize<'de> for Clips {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        // An untagged derive would materialize every float in a temporary
        // representation before it could choose between a list and a map.
        struct Reader;
        impl<'de> serde::de::Visitor<'de> for Reader {
            type Value = Clips;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("physics clip or list of model clips")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                a: A,
            ) -> std::result::Result<Clips, A::Error> {
                Frozen::deserialize(serde::de::value::MapAccessDeserializer::new(a))
                    .map(Clips::Global)
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                a: A,
            ) -> std::result::Result<Clips, A::Error> {
                Vec::<Frozen>::deserialize(serde::de::value::SeqAccessDeserializer::new(a))
                    .map(Clips::Models)
            }
        }
        d.deserialize_any(Reader)
    }
}
fn active_clip(models: &[Frozen], actor: usize, frame: f32) -> Option<&Frozen> {
    let i = models
        .binary_search_by_key(&actor, |b| b.tracks[0].actor)
        .ok()?;
    let b = &models[i];
    (frame >= b.start as f32 && frame <= b.end as f32).then_some(b)
}
impl Frozen {
    // Continue from the final authored pose even when the next query seeks
    // straight past a pinned span. Velocities are in scene units per second.
    fn resume(&self, actor: usize, solver: &mut Solver) {
        let stride = self.tracks.len();
        let end = self.samples.len() - stride;
        for (i, track) in self
            .tracks
            .iter()
            .enumerate()
            .filter(|(_, t)| t.actor == actor)
        {
            let Some(index) = solver.drivers[track.index] else {
                continue;
            };
            let p = &mut solver.particles[index];
            if p.state.disabled {
                continue;
            }
            let at = |j: Joint| Joint {
                p: j.p + j.q * p.offset,
                q: (j.q * p.bind).normalize(),
            };
            let current = at(self.samples[end + i]);
            p.state.world = current;
            if end >= stride {
                let previous = at(self.samples[end - stride + i]);
                p.state.velocity = capped((current.p - previous.p) * 30., 150.);
                p.state.omega = capped(spin(current.q * previous.q.conjugate()) * 30., 36.);
            }
        }
    }
    fn matches(&self, s: &Scene) -> bool {
        self.end >= self.start
            && self.end <= s.end
            && !self.tracks.is_empty()
            && self.samples.len()
                == self
                    .tracks
                    .len()
                    .saturating_mul((self.end as usize - self.start as usize) + 1)
            && self.tracks.iter().all(|t| {
                s.actors
                    .get(t.actor)
                    .and_then(|a| a.model.bones.get(t.index))
                    .is_some_and(|b| b.name == t.name && b.parent == t.parent && b.pos == t.bind)
            })
    }
    fn sample(&self, actor: usize, m: &Model, frame: f32, rig: &mut Skeleton) {
        let first = self.tracks.partition_point(|t| t.actor < actor);
        let last = self.tracks.partition_point(|t| t.actor <= actor);
        if first == last {
            return;
        }
        let f = frame - self.start as f32;
        let stride = self.tracks.len();
        let lo = f as usize * stride;
        let hi = (lo + stride).min(self.samples.len() - stride);
        let mut lane = vec![None; rig.len()];
        for k in first..last {
            lane[self.tracks[k].index] = Some(if f.fract() == 0. {
                self.samples[lo + k]
            } else {
                blend(self.samples[lo + k], self.samples[hi + k], f.fract())
            });
        }
        let order;
        let hierarchy = if m.hierarchy.len() == m.bones.len() {
            &m.hierarchy
        } else {
            order = sorted_bones(m);
            &order
        };
        for &i in hierarchy {
            if let Some(t) = lane[i] {
                rig.pin(i, t)
            } else {
                rig.refresh(i, m)
            }
        }
    }
}
#[derive(Clone, Debug)]
struct Checkpoint {
    tick: u32,
    states: Vec<Dynamic>,
}

/// A completed second or the last tick of a speculative playback. A seek
/// can share it with the next worker without losing the immediate Play path.
#[derive(Clone)]
pub(crate) struct PlaybackStep {
    version: u64,
    source: Options,
    actors: usize,
    frame: u32,
    point: Arc<Checkpoint>,
}

impl PlaybackStep {
    pub(crate) fn frame(&self) -> u32 {
        self.frame
    }

    fn new(live: &Live, point: Checkpoint) -> Self {
        Self {
            version: live.version,
            source: live.source.clone(),
            actors: live.actors.len(),
            frame: point.tick / (live.options.hz / 30),
            point: Arc::new(point),
        }
    }

    pub(crate) fn usable(&self, version: u64, options: &Options, actors: usize, frame: u32) -> bool {
        self.version == version && self.source == *options && self.actors == actors && self.frame < frame
    }

    pub(crate) fn retain_view_edit(mut self, from: u64, to: u64) -> Self {
        if self.version == from {
            self.version = to;
        }
        self
    }
}

#[derive(Debug, Default)]
struct Live {
    blend_keys: bool,
    version: u64,
    // The clock stays invalid until the pending actor has actually run.
    // Coalesce consecutive pointer events without doing work on mouse move.
    pending_actor: Option<(u64, usize)>,
    resumed: bool,
    source: Options,
    options: Options,
    actors: Vec<Solver>,
    simulated: Vec<usize>,
    tick: u32,
    history: VecDeque<Checkpoint>,
    recent: VecDeque<Checkpoint>,
    slots: usize,
}

const HISTORY_SLOTS: usize = 256;
const RECENT_SLOTS: usize = 3 * 30;
// Keep every fifth outgoing viewport state if the shared 16 MiB budget
// has room. Whole seconds and the most recent three seconds have priority.
const REWIND_STRIDE: u32 = 5;
const REWIND_BYTES: usize = 4 << 20;
pub(crate) const MAX_VIEW_GAP: u32 = 150;

// A live clock can start well after frame zero. Bind speculation to both
// that origin and the furthest completed state, even after a rewind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PlaybackBase {
    Cold,
    Live { origin: u32, at: u32 },
}

impl PlaybackBase {
    pub(crate) fn frame(self) -> u32 {
        match self {
            Self::Cold => 0,
            Self::Live { at, .. } => at,
        }
    }
}

impl Live {
    // A speculative clock needs at most one second of dense rewind data.
    // The normal live history budget and the 4 MiB preparation limit both
    // apply. Meshes and solver instances are never stored in these rows.
    fn preparation_limit(&self) -> usize {
        let Some(origin) = self.history.front() else { return 0 };
        let bytes = std::mem::size_of_val(origin.states.as_slice());
        (4usize << 20).checked_div(bytes).unwrap_or(0)
            .min(30).min(self.slots.saturating_sub(self.history.len()))
    }

    fn compatible_with(&self, other: &Self) -> bool {
        self.version == other.version && self.source == other.source
            && self.actors.len() == other.actors.len()
    }

    // Only speculative caches have a chronological recent queue. In a
    // normal viewport the order also depends on user visits.
    fn prepared_before(&self, end: u32) -> Option<&Checkpoint> {
        self.history.iter().rev().find(|p| p.tick < end)
            .into_iter().chain(self.recent.iter().rev().find(|p| p.tick < end))
            .max_by_key(|p| p.tick)
    }

    fn can_share_steps(&self, after: u32) -> bool {
        // A 150F range beginning between seconds may cross five whole
        // seconds and end with one additional partial state.
        self.history.front().is_some_and(|origin| {
            let bytes = std::mem::size_of_val(origin.states.as_slice());
            let count = MAX_VIEW_GAP / 30 + u32::from(!after.is_multiple_of(30));
            bytes.saturating_mul(count as usize) <= 4 << 20
        })
    }

    fn can_resume(&self, frame: f32, close: impl Fn(u32) -> bool) -> bool {
        let rate = self.options.hz / 30;
        self.simulated.is_empty()
            || close(self.tick / rate)
            || self.history.iter().rev().find(|c| c.tick / rate <= frame as u32)
                .is_some_and(|c| close(c.tick / rate))
    }

    fn start(
        s: &Scene,
        version: u64,
        source: &Options,
        frozen: Option<&Frozen>,
        models: &[Frozen],
        blend_keys: bool,
        restart: Option<u32>,
        camera_actors: Option<&[usize]>,
    ) -> Self {
        let mut options = source.sanitized();
        if !s.wind.is_empty() { options.forces.store_track(&s.wind); }
        let origin = frozen.map_or(0, |b| b.end).max(restart.unwrap_or(0));
        let tick = origin * (options.hz / 30);
        let mut actors = vec![Solver::default(); s.actors.len()];
        let simulated: Vec<_> = s.actors.iter().enumerate().filter_map(|(i, a)| {
            if camera_actors.is_some_and(|ids| ids.binary_search(&i).is_err()) {
                return None;
            }
            a.model.bodies.iter()
                .any(|b| matches!(b.mode, 1 | 2) && b.mass > 0. && b.bone.is_some())
                .then_some(i)
        }).collect();
        let targets = (simulated.len() < actors.len()).then_some(simulated.as_slice());
        scene::walk_solvers(s, origin as f32, targets, &mut actors, None, |i, a, rig, state, _| {
            let clip = active_clip(models, i, origin as f32);
            if let Some(c) = clip {
                c.sample(i, &a.model, origin as f32, rig);
            }
            if targets.is_none() || simulated.binary_search(&i).is_ok() {
                let mut solver = Solver::new(a, &options, rig, origin as f32);
                if let Some(cache) = frozen.or(clip).filter(|c| c.end == origin) {
                    cache.resume(i, &mut solver)
                }
                if clip.is_none() {
                    solver.evaluate(a, rig, origin as f32, blend_keys, true);
                }
                *state = solver;
            }
        });
        let count = actors.iter().map(|a| a.particles.len()).sum::<usize>();
        let slots = (16 * 1024 * 1024 / (count.max(1) * size_of::<Dynamic>()))
            .clamp(2, HISTORY_SLOTS + RECENT_SLOTS);
        let mut live = Self {
            blend_keys,
            version,
            resumed: frozen.is_some(),
            source: source.clone(),
            options,
            actors,
            simulated,
            tick,
            slots,
            ..Self::default()
        };
        live.remember();
        live
    }
    fn snapshot(&self, reuse: Option<Checkpoint>, batch: Option<(&[Vec<Dynamic>], usize)>) -> Checkpoint {
        let mut states = reuse.map_or_else(
            || Vec::with_capacity(self.actors.iter().map(|a| a.particles.len()).sum()),
            |c| c.states,
        );
        states.clear();
        if let Some((lanes, row)) = batch {
            // Batch results are actor-major. Restore the same actor/body
            // ordering as an ordinary frame, including empty solvers.
            for (solver, lane) in self.actors.iter().zip(lanes) {
                let n = solver.particles.len();
                states.extend_from_slice(&lane[row * n..(row + 1) * n]);
            }
        } else {
            states.extend(self.actors.iter().flat_map(|a| a.particles.iter().map(|p| p.state)));
        }
        Checkpoint { tick: self.tick, states }
    }
    fn remember(&mut self) {
        self.checkpoint(false, None);
    }
    fn checkpoint(&mut self, recent: bool, batch: Option<(&[Vec<Dynamic>], usize)>) {
        if recent {
            let limit = (self.slots - self.history.len()).min(RECENT_SLOTS);
            if limit == 0 || self.recent.iter().any(|c| c.tick == self.tick) {
                return;
            }
            let reuse = self.reserve_recent();
            self.recent.push_back(self.snapshot(reuse, batch));
            return;
        }
        if self.history.back().is_some_and(|s| s.tick >= self.tick) {
            return;
        }
        let reuse = self.reserve_history();
        self.history.push_back(self.snapshot(reuse, batch));
    }

    fn reserve_recent(&mut self) -> Option<Checkpoint> {
        // The tail stays dense, in visit order. Let a checkpoint cross
        // into the sparse prefix by leaving it in place, without copying.
        let len = self.recent.len();
        if let Some(i) = len.checked_sub(RECENT_SLOTS) {
            let point = &self.recent[i];
            let stride = REWIND_STRIDE * (self.options.hz / 30);
            if !point.tick.is_multiple_of(stride) {
                return self.recent.remove(i);
            }
            if (i + 1).saturating_mul(std::mem::size_of_val(point.states.as_slice())) > REWIND_BYTES {
                return self.recent.pop_front();
            }
        }
        if len + self.history.len() >= self.slots { self.recent.pop_front() } else { None }
    }

    fn reserve_history(&mut self) -> Option<Checkpoint> {
        // Give the one-second checkpoints priority. They determine which
        // long jumps can resume without resetting the simulation origin.
        if self.history.len() >= self.slots.min(HISTORY_SLOTS) {
            self.history.remove(1)
        } else if self.history.len() + self.recent.len() >= self.slots {
            self.recent.pop_front()
        } else {
            None
        }
    }

    fn append_step(&mut self, frame: u32, step: PlaybackStep) {
        if !step.usable(self.version, &self.source, self.actors.len(), frame)
            || step.point.tick <= self.tick
            || self.history.back().is_some_and(|c| c.tick >= step.point.tick)
        {
            return;
        }
        if step.point.tick % self.options.hz != 0 {
            // An endpoint between seconds is a clock, not a history slot.
            Self::restore(&mut self.actors, &step.point);
            self.tick = step.point.tick;
        } else {
            drop(self.reserve_history());
            self.history.push_back(Arc::unwrap_or_clone(step.point));
        }
    }

    fn resume_latest(&mut self) {
        if let Some(last) = self.history.back().filter(|c| c.tick > self.tick) {
            Self::restore(&mut self.actors, last);
            self.tick = last.tick;
        }
    }

    fn batch_bytes(m: &Model) -> usize {
        size_of::<Skeleton>() + m.bones.len() * (2 * size_of::<Joint>() + 1)
            + m.morphs.len() * size_of::<f32>() + m.bodies.len() * size_of::<Dynamic>()
    }

    // A pending pose temporarily replaces an entire motion lane. Even frame
    // zero can change. Only the edited actor needs replay if it neither uses
    // nor supplies an external parent. Keep the other solvers at this frame.
    fn replay_actor(&mut self, scene: &Scene, actor: usize, frame: u32, version: u64) {
        let stride = self.options.hz / 30;
        if self.tick != frame * stride || self.actors.len() != scene.actors.len()
            || self.history.front().is_none_or(|p| p.tick != 0)
            || self.simulated.len() < 2 || self.simulated.binary_search(&actor).is_err()
        {
            return;
        }
        for (i, a) in scene.actors.iter().enumerate() {
            if a.motion.switches.iter().filter_map(|k| k.parents.as_ref()).any(|links| {
                (i == actor && !links.is_empty())
                    || links.values().any(|link| link.parent.is_some_and(|(id, _)| id == actor))
            }) {
                return;
            }
        }
        let a = &scene.actors[actor];
        let Some(pool) = scene::frame_pool() else { return };
        let batch = (8 << 20) / Self::batch_bytes(&a.model).max(1);
        if batch < 4 { return; }

        // Replace just this actor's slice in each existing checkpoint. A
        // rewind can leave newer states; they cannot survive this change.
        let offset: usize = self.actors[..actor].iter().map(|s| s.particles.len()).sum();
        let end = offset + self.actors[actor].particles.len();
        self.history.retain(|p| p.tick <= self.tick);
        self.recent.retain(|p| p.tick <= self.tick);
        let mut rows = Vec::with_capacity(frame as usize + 1);
        rows.resize_with(frame as usize + 1, || None);
        for point in self.history.iter_mut().chain(&mut self.recent) {
            let row = &mut rows[(point.tick / stride) as usize];
            if row.is_some() { return; }
            *row = Some(&mut point.states[offset..end]);
        }
        let mut save = |at: u32, solver: &Solver| {
            if let Some(row) = rows[at as usize].take() {
                for (slot, body) in row.iter_mut().zip(&solver.particles) {
                    *slot = body.state;
                }
            }
        };
        let mut initial = scene::skeleton(a, 0., Vec::new());
        let mut solver = Solver::new(a, &self.options, &initial, 0.);
        solver.evaluate(a, &mut initial, 0., self.blend_keys, true);
        save(0, &solver);
        for start in (1..=frame).step_by(batch) {
            let last = frame.min(start + batch as u32 - 1);
            let poses: Vec<_> = pool.install(|| (start..=last).into_par_iter()
                .map(|at| scene::skeleton(a, at as f32, Vec::new())).collect());
            for (at, mut rig) in (start..=last).zip(poses) {
                solver.advance(a, &rig, &self.options, (at - 1) * stride, stride as f32);
                solver.evaluate(a, &mut rig, at as f32, self.blend_keys, true);
                save(at, &solver);
            }
        }
        self.actors[actor] = solver;
        self.version = version;
    }

    // A seek does not display the intervening poses. Run each independent
    // solver in chronological order without waiting for the other actors
    // at every frame. Leave the destination to the full display path.
    fn advance_independent(&mut self, s: &Scene, end: u32, viewport: bool) {
        let Some(pool) = scene::frame_pool() else { return };
        let options = &self.options;
        let stride = options.hz / 30;
        let rate = stride as f32;
        // Bound the extra storage for local/world joints, morphs and
        // snapshots. Large models can always use the ordinary single step.
        let bytes = self.simulated.iter().map(|&i| Self::batch_bytes(&s.actors[i].model)).sum::<usize>();
        let limit = ((8 << 20) / bytes.max(1)).min(16) as u32;
        if limit < 4 {
            return;
        }
        let blend = self.blend_keys;
        let hz = options.hz;
        while self.tick + 4 * stride <= end {
            let first = self.tick;
            let count = ((end - first) / stride).min(limit);
            let tick = |n: u32| first + (n + 1) * stride;
            let at = |n| tick(n) as f32 / rate;
            // Inspect every intervening frame. A parent can appear and
            // disappear between two otherwise independent poses.
            if (0..count).any(|n| self.simulated.iter().any(|&i| {
                crate::parenting::links(&s.actors[i], at(n)).is_some_and(|p| !p.is_empty())
            })) {
                break;
            }
            let save = |n| viewport || tick(n) % hz == 0;
            let rows = (0..count).filter(|&n| save(n)).count();
            let options = &self.options;
            let lanes: Vec<Vec<Dynamic>> = pool.install(|| {
                // Finish the parallel pose inputs before dispatching any
                // sequential solver. A worker helping another model with
                // its IK should not have to finish that model's entire run.
                let poses: Vec<Vec<_>> = self.actors.par_iter().enumerate().map(|(i, solver)| {
                    if solver.particles.is_empty() {
                        return Vec::new();
                    }
                    (0..count).into_par_iter()
                        .map(|n| scene::skeleton(&s.actors[i], at(n), Vec::new())).collect()
                }).collect();
                self.actors.par_iter_mut().zip_eq(poses).enumerate().map(|(i, (solver, poses))| {
                    let a = &s.actors[i];
                    let mut lane = Vec::with_capacity(rows * solver.particles.len());
                    // evaluate commits mode-2 anchors and impulse state.
                    for (n, mut rig) in (0..count).zip(poses) {
                        solver.advance(a, &rig, options, tick(n) - stride, rate);
                        solver.evaluate(a, &mut rig, at(n), blend, true);
                        if save(n) {
                            lane.extend(solver.particles.iter().map(|p| p.state));
                        }
                    }
                    lane
                }).collect()
            });
            let mut row = 0;
            for n in 0..count {
                self.tick = tick(n);
                if save(n) {
                    self.checkpoint(self.tick % hz != 0, Some((&lanes, row)));
                    row += 1;
                }
            }
        }
    }

    fn restore(actors: &mut [Solver], snapshot: &Checkpoint) {
        for solver in &mut *actors {
            solver.impulse_frame = None;
        }
        for (body, v) in actors.iter_mut().flat_map(|a| a.particles.iter_mut()).zip(&snapshot.states) {
            body.state = *v;
        }
    }

    fn recent_before(recent: &VecDeque<Checkpoint>, mut after: u32, tick: u32) -> Option<&Checkpoint> {
        // A reverse drag can leave the queue out of time order. For a
        // normal forward step only an exact hit could beat the live clock.
        let mut best = None;
        for point in recent.iter().rev() {
            if point.tick > after && point.tick <= tick {
                best = Some(point);
                after = point.tick;
                if after == tick { break; }
            }
        }
        best
    }

    fn rigs(
        &mut self,
        s: &Scene,
        frame: f32,
        models: &[Frozen],
        mut overlay: Option<&mut [Vec<Joint>]>,
        baking: bool,
        camera_actors: Option<&[usize]>,
        viewport: bool,
    ) -> Vec<Skeleton> {
        let rate = (self.options.hz / 30) as f32;
        let tick = frame.floor() as u32 * (self.options.hz / 30);
        // Restore a known integer state before sampling a fractional pose.
        // Never use the short-term cache for a bake or output pass.
        let whole = self.history.iter().rev().find(|c| c.tick <= tick);
        let mut after = whole.map_or(0, |p| p.tick);
        if self.tick < tick {
            after = after.max(self.tick);
        }
        let recent = if viewport && self.tick != tick && after < tick {
            Self::recent_before(&self.recent, after, tick)
        } else {
            None
        };
        if let Some(snapshot) = recent.or(whole)
            && (tick < self.tick || snapshot.tick > self.tick)
        {
            Self::restore(&mut self.actors, snapshot);
            self.tick = snapshot.tick;
        }
        // At integer ticks the solver already samples the requested pose. Keep
        // the input rig for rendering, avoiding a second set of IK iterations.
        let mut sampled = Vec::new();
        // A model with only bone-following collision shapes has no dynamics
        // to integrate, regardless of how far the playhead moved.
        if self.simulated.is_empty() {
            self.tick = tick;
        }
        // Intermediate frames need only simulated rigs and their external
        // parents. Do not solve unrelated stage / prop animation on the way
        // to a display frame. The final sample always includes every actor.
        let partial_scene = self.simulated.len() < self.actors.len();
        let stride = self.options.hz / 30;
        if tick >= self.tick + 5 * stride && !baking && models.is_empty() && camera_actors.is_none() {
            self.advance_independent(s, tick - stride, viewport);
        }
        while self.tick < tick {
            let first = self.tick;
            self.tick += self.options.hz / 30;
            let at = self.tick as f32 / rate;
            let keep = self.tick == tick && at == frame;
            let targets = (partial_scene && (!keep || baking))
                .then_some(self.simulated.as_slice()).or(camera_actors);
            let display = if keep { overlay.as_deref_mut() } else { None };
            let current = scene::walk_solvers(s, at, targets, &mut self.actors, display,
                |i, a, rig, solver, row| {
                    if let Some(c) = active_clip(models, i, at) {
                        c.sample(i, &a.model, at, rig);
                        if c.end as f32 == at && !solver.particles.is_empty() {
                            c.resume(i, solver);
                        }
                        return;
                    }
                    if !solver.particles.is_empty() {
                        solver.advance(a, rig, &self.options, first, rate);
                        solver.evaluate(a, rig, at, self.blend_keys, true);
                        if let Some(row) = row {
                            row.extend(solver.particles.iter().map(|p| p.state.world));
                        }
                    }
                },
            );
            if keep {
                sampled = current
            }
            if !baking && camera_actors.is_none() {
                if self.tick % self.options.hz == 0 {
                    self.remember();
                } else if viewport {
                    self.checkpoint(true, None);
                }
            }
        }
        if !sampled.is_empty() {
            return sampled;
        }
        let targets = (partial_scene && baking).then_some(self.simulated.as_slice()).or(camera_actors);
        scene::walk_solvers(s, frame, targets, &mut self.actors, overlay,
            |i, a, rig, solver, row| {
                if let Some(c) = active_clip(models, i, frame) {
                    c.sample(i, &a.model, frame, rig);
                    return;
                }
                // Intermediate display samples can collide independently, but
                // must never alter the next integer frame or its checkpoint.
                let partial = !solver.particles.is_empty() && frame.fract() * rate >= 1.;
                if partial {
                    solver.fractional.clear();
                    solver
                        .fractional
                        .extend(solver.particles.iter().map(|p| p.state));
                    solver.advance(a, rig, &self.options, self.tick, frame.fract() * rate);
                }
                solver.evaluate(a, rig, frame, self.blend_keys, false);
                // Capture half-frame motion before restoring the fixed clock.
                if let Some(row) = row {
                    row.extend(solver.particles.iter().map(|p| p.state.world));
                }
                if partial {
                    for (p, original) in solver.particles.iter_mut().zip(&solver.fractional) {
                        p.state = *original;
                    }
                }
            },
        )
    }
}

// Only authored frozen poses belong to the project. Solver history is local
// to the tab and can be discarded on edits, app restarts and worker copies.
#[derive(Debug, Default)]
pub struct Cache {
    baked: Option<Arc<Clips>>,
    live: Option<Box<Live>>,
    // Viewer-only solver origin. Never serialize or copy this into exports.
    restart: Option<(u32, u64)>,
    // A trace step is measured from the last displayed pose, not from an
    // export, a guide sample, the transport cursor or a solver substep.
    last_view: Option<f32>,
    pub(crate) playback_meshes: scene::PlaybackMeshes,
    pub(crate) overlay: Option<Vec<Vec<Joint>>>,
    pub(crate) pose_timing: Option<crate::playback_report::PoseTiming>,
}
impl Clone for Cache {
    fn clone(&self) -> Self {
        Self {
            baked: self.baked.clone(),
            ..Self::default()
        }
    }
}
impl PartialEq for Cache {
    fn eq(&self, other: &Self) -> bool {
        self.baked == other.baked
    }
}
impl Serialize for Cache {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        self.baked.as_deref().serialize(s)
    }
}
impl<'de> Deserialize<'de> for Cache {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        Ok(Self {
            baked: Option::<Clips>::deserialize(d)?.map(Arc::new),
            ..Self::default()
        })
    }
}
impl Cache {
    // Only a cold playback clock can be replaced by a speculative warm-up.
    // Existing checkpoints, user resets and authored bakes always win.
    pub(crate) fn cold_playback(&self, version: u64, options: &Options) -> bool {
        options.mode == Mode::Playback && self.restart.is_none() && self.baked.is_none()
            && self.live.as_ref().is_none_or(|l| l.version != version || l.source != *options)
    }

    pub(crate) fn playback_base(
        &self, s: &Scene, version: u64, options: &Options, frame: u32,
    ) -> Option<PlaybackBase> {
        if options.mode != Mode::Playback || self.baked.is_some() {
            return None;
        }
        let base = if self.cold_playback(version, options) {
            PlaybackBase::Cold
        } else {
            let live = self.live.as_ref()?;
            if live.version != version || live.source != *options || live.resumed
                || live.actors.len() != s.actors.len() || live.simulated.is_empty()
            {
                return None;
            }
            let stride = live.options.hz / 30;
            let origin = live.history.front()?.tick / stride;
            if self.restart.is_some_and(|r| r != (origin, version)) {
                return None;
            }
            let at = live.tick.max(live.history.back()?.tick) / stride;
            if !live.can_share_steps(at) {
                return None;
            }
            PlaybackBase::Live { origin, at }
        };
        // Stay inside the viewport's gap limit even when the first
        // displayed pose is fractional. Leave distant restarts alone.
        let gap = frame.checked_sub(base.frame())?;
        (30..=MAX_VIEW_GAP).contains(&gap).then_some(base)
    }

    pub(crate) fn playback_seed(&self, base: PlaybackBase) -> Option<PlaybackStep> {
        let live = self.live.as_ref()?;
        let at = base.frame() * (live.options.hz / 30);
        if at == 0 || !live.can_share_steps(base.frame()) {
            return None;
        }
        let latest = live.history.back()?;
        let snapshot = if latest.tick == at {
            latest.clone()
        } else if live.tick == at {
            live.snapshot(None, None)
        } else {
            return None;
        };
        Some(PlaybackStep::new(live, snapshot))
    }

    pub(crate) fn playback_step(&self) -> Option<PlaybackStep> {
        let live = self.live.as_ref()?;
        if live.tick == 0 || live.tick % (live.options.hz / 30) != 0 || !live.can_share_steps(0) {
            return None;
        }
        // Intermediate chunks need only the current body states. They
        // must not displace the history used for rewinding the viewport.
        let point = live.history.back().filter(|p| p.tick == live.tick)
            .cloned().unwrap_or_else(|| live.snapshot(None, None));
        Some(PlaybackStep::new(live, point))
    }

    /// Copy only the bounded body states, never a mesh, solver or project.
    /// Keep the previous cache available to Play while the new job runs.
    pub(crate) fn playback_prefix(&self, after: u32, frame: u32) -> Vec<PlaybackStep> {
        let Some(live) = &self.live else { return Vec::new() };
        if !live.can_share_steps(after) {
            return Vec::new();
        }
        let begin = after * (live.options.hz / 30);
        let end = frame * (live.options.hz / 30);
        let mut prefix: Vec<_> = live.history.iter()
            .filter(|p| p.tick > begin && p.tick < end)
            .map(|p| PlaybackStep::new(live, p.clone())).collect();
        if begin < live.tick && live.tick < end && live.tick % live.options.hz != 0 {
            prefix.push(PlaybackStep::new(live, live.snapshot(None, None)));
        } else if live.tick >= end && let Some(p) = live.prepared_before(end)
            && p.tick > begin && p.tick % live.options.hz != 0
        {
            prefix.push(PlaybackStep::new(live, p.clone()));
        }
        prefix
    }

    pub(crate) fn prepare_playback_chunk(
        &mut self, s: &Scene, at: u32, end: u32, version: u64, o: &Options,
    ) {
        // Save only the last few chunks, using the viewport's normal
        // snapshots. Skip the first chunk until the body count is known.
        if let Some(live) = &self.live
            && end.saturating_sub(self.prepared_frame() + 1) <= live.preparation_limit() as u32
        {
            self.prepare_viewport(s, at as f32, version, o, true);
        }
        self.rigs(s, at as f32, version, o, true, false);
    }

    pub(crate) fn inherit_prepared_tail(&mut self, previous: Self) {
        let (Some(live), Some(mut earlier)) = (&mut self.live, previous.live) else { return };
        if !live.compatible_with(&earlier) {
            return;
        }
        // An extension may calculate only one new frame. Move the older
        // samples, retaining neither duplicates nor points past the cursor.
        let limit = live.preparation_limit();
        let before = live.recent.front().map_or(live.tick + 1, |p| p.tick);
        while live.recent.len() < limit && let Some(p) = earlier.recent.pop_back() {
            if p.tick < before {
                live.recent.push_front(p);
            }
        }
    }

    pub(crate) fn prepared_frame(&self) -> u32 {
        self.live.as_ref().map_or(0, |live| live.tick / (live.options.hz / 30))
    }

    pub(crate) fn accept_prepared_playback(
        &mut self, s: &Scene, version: u64, options: &Options, frame: u32,
        prepared: Option<Self>, steps: impl Iterator<Item = PlaybackStep>,
    ) {
        if !self.cold_playback(version, options) {
            return;
        }
        let mut started = prepared.and_then(|cache| cache.live).filter(|live| {
            live.version == version && live.source == *options && live.actors.len() == s.actors.len()
        });
        // The cursor may have moved back from the prepared position. Keep
        // the first displayed pose on the ordinary path, including its IK.
        if let Some(live) = &mut started {
            let target = frame * (live.options.hz / 30);
            if live.tick >= target {
                live.history.retain(|c| c.tick < target);
                live.recent.retain(|c| c.tick < target);
                let Some(point) = live.history.back().into_iter().chain(live.recent.back())
                    .max_by_key(|p| p.tick) else { return };
                Live::restore(&mut live.actors, point);
                live.tick = point.tick;
            }
        }
        for step in steps {
            if step.version != version || step.source != *options || step.actors != s.actors.len() {
                return;
            }
            let live = started.get_or_insert_with(|| {
                let blend = s.actors.iter().any(|a| !a.motion.physics_off.is_empty());
                Box::new(Live::start(s, version, options, None, &[], blend, None, None))
            });
            live.append_step(frame, step);
        }
        if let Some(mut live) = started {
            live.resume_latest();
            self.live = Some(live);
        }
    }

    /// Keep the editor's origin, earlier checkpoints, recent poses and
    /// renderer buffers. Only the finished part of the forward gap is new.
    pub(crate) fn continue_playback(
        &mut self, base: PlaybackBase, frame: u32, prepared: Option<Self>,
        steps: impl Iterator<Item = PlaybackStep>,
    ) {
        let Some(live) = self.live.as_mut() else { return };
        let PlaybackBase::Live { origin, at } = base else { return };
        let stride = live.options.hz / 30;
        if live.history.front().is_none_or(|p| p.tick != origin * stride)
            || live.history.back().is_none_or(|p| p.tick.max(live.tick) != at * stride)
        {
            return;
        }
        if let Some(cache) = prepared && cache.live.as_ref().is_some_and(|other| live.compatible_with(other)) {
            for step in cache.playback_prefix(at, frame) {
                live.append_step(frame, step);
            }
            let limit = (live.slots - live.history.len()).min(RECENT_SLOTS);
            if limit > 0 && let Some(worker) = cache.live {
                for p in worker.recent {
                    if p.tick > at * stride && p.tick < frame * stride {
                        drop(live.reserve_recent());
                        live.recent.push_back(p);
                    }
                }
            }
        }
        for step in steps {
            live.append_step(frame, step);
        }
        live.resume_latest();
    }

    /// A motion guide is a read-only sample of authored keys and explicit
    /// bakes. Never advance the live solver or copy a mesh into a ghost.
    pub(crate) fn guide(&self, s: &Scene, actor: usize, frame: u32) -> Skeleton {
        if actor >= s.actors.len() {
            return Skeleton::default();
        }
        let at = frame as f32;
        let mut rigs = scene::walk_subset(s, at, Some(&[actor]), |i, a, rig| {
            let clip = match self.baked.as_deref() {
                Some(Clips::Global(b)) if frame >= b.start && frame <= b.end => Some(b),
                Some(Clips::Models(clips)) => active_clip(clips, i, at),
                _ => None,
            };
            if let Some(c) = clip.filter(|b| b.matches(s)) {
                c.sample(i, &a.model, at, rig);
            }
        });
        std::mem::take(&mut rigs[actor])
    }
    /// Keep matching tracks exactly as authored. If a model changed its
    /// skeleton, only release its own driven bones. Other actors may still
    /// need old world poses even when the original bake was scene-wide.
    pub(crate) fn replacement(&self, actor: usize, model: &Model) -> (Self, bool) {
        let incompatible = |t: &Track| {
            t.actor == actor
                && model
                    .bones
                    .get(t.index)
                    .is_none_or(|b| b.name != t.name || b.parent != t.parent || b.pos != t.bind)
        };
        let models = match self.baked.as_deref() {
            Some(Clips::Global(b)) if b.tracks.iter().any(incompatible) => {
                let mut models = Vec::new();
                let stride = b.tracks.len();
                let mut offset = 0;
                for tracks in b.tracks.chunk_by(|a, b| a.actor == b.actor) {
                    if tracks[0].actor != actor {
                        let samples = b
                            .samples
                            .chunks_exact(stride)
                            .flat_map(|row| row[offset..offset + tracks.len()].iter().copied())
                            .collect();
                        models.push(Frozen {
                            gpu: b.gpu,
                            start: b.start,
                            end: b.end,
                            tracks: tracks.to_vec(),
                            samples,
                        });
                    }
                    offset += tracks.len();
                }
                models
            }
            Some(Clips::Models(list)) if list.iter().flat_map(|b| &b.tracks).any(incompatible) => {
                list.iter()
                    .filter(|b| b.tracks[0].actor != actor)
                    .cloned()
                    .collect()
            }
            _ => return (self.clone(), false),
        };
        (
            Self {
                baked: (!models.is_empty()).then(|| Arc::new(Clips::Models(models))),
                ..Self::default()
            },
            true,
        )
    }
    pub(crate) fn detach_actor(&mut self, index: usize) {
        // Reuse the compatible-track path for both scene-wide M3WE bakes
        // and per-model bakes, then compact the surviving IDs.
        let (mut next, _) = self.replacement(index, &Model::default());
        if let Some(clips) = next.baked.as_mut() {
            let items = match Arc::make_mut(clips) {
                Clips::Global(one) => std::slice::from_mut(one),
                Clips::Models(rows) => rows.as_mut_slice(),
            };
            for clip in items {
                for t in &mut clip.tracks {
                    if t.actor > index {
                        t.actor -= 1
                    }
                }
            }
        }
        *self = next;
    }
    pub fn reset(&mut self) {
        self.playback_meshes = Default::default();
        self.live = None;
        self.restart = None;
        self.last_view = None;
    }
    pub(crate) fn clear_recent(&mut self) {
        if let Some(live) = &mut self.live {
            live.recent.clear();
        }
    }
    // Camera, lighting and verified visual channels cannot drive the solver.
    // Carry only an ordinary, current clock across confirmed view edits.
    // Meshes and the displayed image still use the new document version.
    pub(crate) fn retain_view_edit(&mut self, from: u64, version: u64, options: &Options) {
        if self.baked.is_some() || !matches!(options.mode, Mode::Always | Mode::Playback)
            || self.restart.is_some_and(|(_, v)| v != from)
        {
            return;
        }
        if let Some(live) = &mut self.live {
            if live.version != from || live.source != *options || live.resumed {
                return;
            }
            live.version = version;
        }
        // Keep the origin of a distant seek in step with its simulation.
        // Reset Bodies can also have a pending origin with no live state.
        if let Some((_, revision)) = &mut self.restart {
            *revision = version;
        }
    }
    pub(crate) fn note_actor_edit(&mut self, version: u64, actor: usize) {
        let Some(live) = self.live.as_mut() else { return };
        if live.version.checked_add(1) == Some(version)
            || live.pending_actor.is_some_and(|(v, i)| i == actor && v.checked_add(1) == Some(version))
        {
            live.pending_actor = Some((version, actor));
        }
    }
    // Keys interpolate back to the preceding key. Discard every state
    // from that key on, including any future states left by a rewind.
    pub(crate) fn retain_before_key(
        &mut self, version: u64, options: &Options, frame: u32, boundary: u32,
    ) {
        if boundary == 0 || frame > MAX_VIEW_GAP + 1 || self.baked.is_some()
            || self.restart.is_some() || !matches!(options.mode, Mode::Always | Mode::Playback)
        {
            return;
        }
        let Some(live) = self.live.as_mut() else { return };
        if live.version.checked_add(1) != Some(version) || live.source != *options || live.resumed
            || live.history.front().is_none_or(|p| p.tick != 0)
        {
            return;
        }
        let limit = boundary.saturating_mul(live.options.hz / 30);
        live.history.retain(|p| p.tick < limit);
        live.recent.retain(|p| p.tick < limit);
        if live.tick >= limit {
            // History is chronological. Recent states are in visit order.
            let point = live.history.back().into_iter().chain(&live.recent)
                .max_by_key(|p| p.tick).expect("the origin precedes the changed interval");
            Live::restore(&mut live.actors, point);
            live.tick = point.tick;
        }
        live.version = version;
    }
    pub(crate) fn reset_bodies(&mut self, frame: u32, version: u64) {
        self.live = None;
        self.restart = Some((frame, version));
        self.last_view = Some(frame as f32);
        if let Some(markers) = &mut self.overlay {
            markers.clear();
        }
    }
    // Only an actual viewport request changes the trace clock. Export and
    // camera sampling can ask the solver for poses independently.
    pub(crate) fn prepare_viewport(
        &mut self, s: &Scene, frame: f32, version: u64, o: &Options, playing: bool,
    ) {
        let frame = finite(frame, 0.).clamp(0., s.end.min(1_000_000) as f32);
        let previous = self.last_view.replace(frame);
        if o.mode == Mode::Trace && !playing {
            let at = previous.unwrap_or(0.);
            if frame != at && frame != at + 1. {
                self.reset_bodies(frame as u32, version);
            }
        }
    }
    // Recording a traced key does not move time. Rebind the keyed colliders
    // at this pose, but keep the simulated position and velocity of all the
    // other bodies. A new origin prevents reuse of pre-edit checkpoints.
    pub(crate) fn retain_trace(
        &mut self, scene: &Scene, frame: u32, before: u64, version: u64, options: &Options,
    ) {
        let Some(live) = self.live.as_mut() else { return };
        if options.mode != Mode::Trace || live.source != *options || live.version != before
            || live.tick != frame * (live.options.hz / 30)
            || live.actors.len() != scene.actors.len()
        {
            return;
        }
        let at = frame as f32;
        let models: &[Frozen] = match self.baked.as_deref() {
            Some(Clips::Global(clip)) if frame >= clip.start && frame <= clip.end => return,
            Some(Clips::Models(clips)) => clips,
            _ => &[],
        };
        let blend = scene.actors.iter().any(|a| !a.motion.physics_off.is_empty());
        scene::walk_solvers(scene, at, Some(&live.simulated), &mut live.actors, None, |i, actor, rig, solver, _| {
            if let Some(clip) = active_clip(models, i, at) {
                clip.sample(i, &actor.model, at, rig);
                return;
            }
            for (p, def) in solver.particles.iter_mut().zip(&actor.model.bodies) {
                let disabled = p.inv_mass > 0. && def.bone.is_some_and(|b| off(actor, b, at));
                if p.inv_mass == 0. || disabled || p.state.disabled {
                    let world = p.pose(def, rig);
                    p.state = Dynamic { world, disabled, ..Default::default() };
                    p.previous = world;
                }
            }
            solver.evaluate(actor, rig, at, blend, true);
        });
        live.blend_keys = blend;
        live.version = version;
        live.history.clear();
        live.recent.clear();
        live.remember();
        self.restart = Some((frame, version));
        self.last_view = Some(at);
    }

    pub(crate) fn actor_frozen(&self, actor: usize) -> bool {
        let includes = |clip: &Frozen| clip.tracks.iter().any(|t| t.actor == actor);
        match self.baked.as_deref() {
            Some(Clips::Global(clip)) => includes(clip),
            Some(Clips::Models(clips)) => clips.iter().any(includes),
            None => false,
        }
    }
    pub(crate) fn gpu_frozen(&self) -> bool {
        match self.baked.as_deref() {
            Some(Clips::Global(b)) => b.gpu,
            Some(Clips::Models(list)) => list.iter().any(|b| b.gpu),
            None => false,
        }
    }
    /// Convert a completed GPU solve into the same immutable world-space
    /// samples used by playback, projects, camera following and export.
    pub(crate) fn from_gpu_samples(
        s: &Scene, start: u32, end: u32, bones: &[(usize, usize)], samples: Vec<Joint>,
    ) -> Result<Self> {
        let mut tracks = Vec::with_capacity(bones.len());
        for &(actor, index) in bones {
            let b = s.actors.get(actor).and_then(|a| a.model.bones.get(index))
                .context("固定するボーンが見つかりません")?;
            tracks.push(Track { actor, index, name: b.name.clone(), bind: b.pos, parent: b.parent });
        }
        let cache = Self {
            baked: Some(Arc::new(Clips::Global(Frozen { gpu: true, start, end, tracks, samples }))),
            ..Self::default()
        };
        cache.validate(s)?;
        Ok(cache)
    }
    pub fn frozen(&self) -> Option<(u32, u32)> {
        match self.baked.as_deref()? {
            Clips::Global(b) => Some((b.start, b.end)),
            Clips::Models(list) => Some((
                list.iter().map(|b| b.start).min()?,
                list.iter().map(|b| b.end).max()?,
            )),
        }
    }
    pub(crate) fn pinned_at(&self, actor: usize, bone: usize, frame: u32) -> bool {
        let clip = match self.baked.as_deref() {
            Some(Clips::Global(b)) if (b.start..=b.end).contains(&frame) => Some(b),
            Some(Clips::Models(list)) => active_clip(list, actor, frame as f32),
            _ => None,
        };
        clip.is_some_and(|b| b.tracks.iter().any(|t| t.actor == actor && t.index == bone))
    }
    pub fn thaw(&mut self) {
        self.baked = None;
        self.reset()
    }
    pub fn validate(&self, s: &Scene) -> Result<()> {
        let clips = match self.baked.as_deref() {
            None => return Ok(()),
            Some(Clips::Global(b)) => std::slice::from_ref(b),
            Some(Clips::Models(list)) => {
                ensure!(
                    !list.is_empty()
                        && list.len() <= s.actors.len()
                        && list.iter().all(|b| !b.tracks.is_empty()
                            && b.tracks.iter().all(|t| t.actor == b.tracks[0].actor))
                        && list
                            .windows(2)
                            .all(|w| w[0].tracks[0].actor < w[1].tracks[0].actor),
                    "物理固定のモデル番号が不正です"
                );
                list.as_slice()
            }
        };
        let mut samples = 0usize;
        for b in clips {
            samples = samples.saturating_add(b.samples.len());
            ensure!(
                b.end <= 1_000_000 && b.matches(s),
                "固定データの範囲または対象モデルが一致しません"
            );
            ensure!(
                samples <= MAX_BAKED / 28
                    && b.tracks
                        .windows(2)
                        .all(|w| (w[0].actor, w[0].index) < (w[1].actor, w[1].index))
                    && b.samples.iter().all(|j| j.p.length_squared() < 1e16
                        && (0.999..1.001).contains(&j.q.length_squared())),
                "固定した剛体の位置または回転データが不正です"
            );
        }
        Ok(())
    }
    pub fn pose(
        &mut self,
        s: &Scene,
        frame: f32,
        version: u64,
        o: &Options,
        playing: bool,
        output: bool,
    ) -> Vec<Pose> {
        self.pose_for_meshes(s,frame,version,o,playing,output,&[])
    }
    /// Animated skeleton before dynamic constraints. The preview compute
    /// pass owns the final secondary motion, leaving CPU playback and bake
    /// histories intact for switching back to ordinary production settings.
    pub(crate) fn pose_for_chains(&mut self,s:&Scene,f:f32,version:u64,gpu:&[bool])->Vec<Pose>{
        scene::evaluate_frame(s,||{
            let rig=scene::walk(s,f,|_,_,_|{});
            self.playback_meshes.skin_preview(s,f,rig,version,gpu)
        })
    }
    pub(crate) fn pose_for_meshes(&mut self,s:&Scene,frame:f32,version:u64,o:&Options,
        playing:bool,output:bool,gpu:&[bool])->Vec<Pose>{
        let f = finite(frame, 0.).clamp(0., s.end.min(1_000_000) as f32);
        let started = self.pose_timing.map(|_| std::time::Instant::now());
        let poses = scene::evaluate_frame(s, || {
            let rig_begin = started.map(|_| std::time::Instant::now());
            let rig = self.rigs(s, f, version, o, playing, output);
            let skin_begin = started.map(|_| std::time::Instant::now());
            // Paused scrubbing uses the same rigid stage as playback. Exports
            // always evaluate independently of the editor's last displayed pose.
            let poses = if !output {
                self.playback_meshes.skin_preview(s, f, rig, version, gpu)
            } else {
                scene::skin(s, f, rig)
            };
            if let (Some(begin), Some(rig), Some(skin), Some(t)) =
                (started, rig_begin, skin_begin, &mut self.pose_timing)
            {
                t.dispatch_ms = (rig - begin).as_secs_f64() * 1000.;
                t.rig_ms = (skin - rig).as_secs_f64() * 1000.;
                t.skin_ms = skin.elapsed().as_secs_f64() * 1000.;
            }
            poses
        });
        if let (Some(start), Some(t)) = (started, &mut self.pose_timing) {
            t.return_ms = (start.elapsed().as_secs_f64() * 1000.
                - t.dispatch_ms - t.rig_ms - t.skin_ms).max(0.);
        }
        poses
    }
    pub(crate) fn rigs(
        &mut self,
        s: &Scene,
        frame: f32,
        version: u64,
        o: &Options,
        playing: bool,
        output: bool,
    ) -> Vec<Skeleton> {
        self.evaluate_rigs(s, frame, version, o, playing, output, None)
    }
    // Own the export cache for the lifetime of one forward-only pass. The
    // reduced solver cannot leak into the viewport or a full scene export.
    pub(crate) fn camera_frames<'a>(
        mut self, s: &'a Scene, version: u64, o: &'a Options, camera_actors: &'a [usize],
    ) -> impl FnMut(f32) -> Vec<Skeleton> + 'a {
        self.reset();
        self.overlay = None;
        debug_assert!(camera_actors.windows(2).all(|pair| pair[0] < pair[1]));
        move |frame| self.evaluate_rigs(s, frame, version, o, false, true, Some(camera_actors))
    }
    fn evaluate_rigs(
        &mut self, s: &Scene, frame: f32, version: u64, o: &Options,
        playing: bool, output: bool, camera_actors: Option<&[usize]>,
    ) -> Vec<Skeleton> {
        let frame = finite(frame, 0.).clamp(0., s.end.min(1_000_000) as f32);
        if output && self.restart.is_some() {
            return self.clone().rigs(s, frame, version, o, playing, output);
        }
        if self
            .restart
            .is_some_and(|(at, v)| v != version || frame < at as f32)
        {
            // This invalidates the old solver origin, not the frame just
            // selected in prepare_viewport. Trace uses it on the next step.
            self.restart = None;
            self.live = None;
        }
        if let Some(display) = self.overlay.as_mut() {
            display.resize_with(s.actors.len(), Vec::new);
            for lane in display {
                lane.clear()
            }
        }
        let mut models: &[Frozen] = &[];
        let mut after = None;
        match self.baked.as_deref() {
            Some(Clips::Global(b)) if frame >= b.start as f32 && b.matches(s) => {
                if frame <= b.end as f32 {
                    return scene::sample_rigs(s, frame, camera_actors, None, |i, a, rig| {
                        b.sample(i, &a.model, frame, rig)
                    });
                }
                after = Some(b);
            }
            Some(Clips::Models(clips)) if clips.iter().all(|c| c.matches(s)) => {
                models = clips;
            }
            _ => {}
        }
        let simple = || {
            scene::sample_rigs(s, frame, camera_actors, None, |i, a, rig| {
                if let Some(clip) = active_clip(models, i, frame) {
                    clip.sample(i, &a.model, frame, rig);
                }
            })
        };
        if !o.runs(playing, output) || !s.actors.iter().any(|a| !a.model.bodies.is_empty()) {
            return simple();
        }
        // Playback-only override controls whether the solver runs. The
        // transition into an OFF key is independent: play, render, trace
        // and bake all blend toward the authored pose. Keep the same live
        // clock when toggling playback if the scene has no switches.
        let blend_keys = (playing || output || o.mode == Mode::Trace)
            && s.actors.iter().any(|a| !a.motion.physics_off.is_empty());
        if !playing && !output && camera_actors.is_none() && o.mode == Mode::Always
            && self.last_view == Some(frame) && frame.fract() == 0.
            && frame <= (MAX_VIEW_GAP + 1) as f32 && self.restart.is_none() && self.baked.is_none()
            && let Some(live) = self.live.as_mut()
            && let Some((pending, actor)) = live.pending_actor.take()
            && pending == version && live.version != version && live.source == *o
            && !live.resumed && live.blend_keys == blend_keys
        {
            live.replay_actor(s, actor, frame as u32, version);
        }
        let mut restart_solver = self.live.as_ref().is_none_or(|l| {
            l.version != version
                || l.source != *o
                || l.blend_keys != blend_keys
                || l.actors.len() != s.actors.len()
                || l.resumed != after.is_some()
        });
        // Apply the playback gap limit *after* checking compatibility. A
        // paused clock cannot supply checkpoints for a different OFF blend.
        // Only the viewport can move the origin. Exports still run in full.
        const MAX_GAP: f32 = MAX_VIEW_GAP as f32;
        if !output && self.last_view == Some(frame) && frame > MAX_GAP + 1. {
            let close = |at: u32| at as f32 <= frame && frame - (at as f32 + 1.) <= MAX_GAP;
            if !self.restart.is_some_and(|(at, _)| close(at))
                && !after.is_some_and(|clip| close(clip.end))
                && (restart_solver || !self.live.as_ref().is_some_and(|l| l.can_resume(frame, close)))
            {
                self.restart = Some((frame as u32, version));
                restart_solver = true;
            }
        }
        if restart_solver {
            self.live = Some(Box::new(Live::start(
                s,
                version,
                o,
                after,
                models,
                blend_keys,
                self.restart.map(|(at, _)| at),
                camera_actors,
            )));
        }
        let live = self.live.as_mut().unwrap();
        if live.simulated.is_empty() {
            return simple();
        }
        let viewport = !output && camera_actors.is_none() && self.last_view == Some(frame);
        live.rigs(s, frame, models, self.overlay.as_deref_mut(), false, camera_actors, viewport)
    }
    pub fn freeze(
        &mut self,
        s: &Scene,
        start: u32,
        end: u32,
        version: u64,
        o: &Options,
    ) -> Result<usize> {
        self.freeze_progress(s, start, end, version, o, |_| true)
    }
    pub(crate) fn freeze_progress(
        &mut self,
        s: &Scene,
        start: u32,
        end: u32,
        version: u64,
        o: &Options,
        mut progress: impl FnMut(u32) -> bool,
    ) -> Result<usize> {
        ensure!(
            start <= end && end <= s.end && end <= 1_000_000,
            "物理演算の固定範囲を確認してください"
        );
        ensure!(progress(0), "固定を中止しました");
        let mut evaluator = Live::start(s, version, o, None, &[], true, None, None);
        let mut tracks = vec![];
        let mut work = 0u64;
        for (actor, solver) in evaluator.actors.iter().enumerate() {
            if solver.particles.is_empty() {
                continue;
            }
            let model = &s.actors[actor].model;
            work +=
                (model.bones.len() + model.morphs.len() + model.bodies.len() + model.joints.len())
                    as u64;
            for (index, driver) in solver.drivers.iter().enumerate() {
                if driver.is_none() {
                    continue;
                }
                let b = &model.bones[index];
                tracks.push(Track {
                    actor,
                    index,
                    name: b.name.clone(),
                    bind: b.pos,
                    parent: b.parent,
                });
            }
        }
        ensure!(!tracks.is_empty(), "物理演算で動くボーンがありません");
        let count = tracks.len().saturating_mul((end - start + 1) as usize);
        ensure!(
            count <= MAX_BAKED / 28,
            "固定データが 28 MB を超えます。固定範囲を短くしてください"
        );
        ensure!(
            work * (end as u64 + 1) * (evaluator.options.hz / 30) as u64 <= 60_000_000,
            "0 F からの計算量が上限を超えます。終了フレームか演算頻度を下げてください"
        );
        let mut samples = Vec::with_capacity(count);
        // Expose cancellation during warm-up, not just while saving samples.
        // A late playback range may require several thousand prior steps.
        for frame in 0..=end {
            ensure!(progress(frame), "固定を中止しました");
            let rig = evaluator.rigs(s, frame as f32, &[], None, true, None, false);
            if frame >= start {
                samples.extend(tracks.iter().map(|t| rig[t.actor][t.index]));
            }
        }
        let data = Self {
            baked: Some(Arc::new(Clips::Global(Frozen {
                gpu: false,
                start,
                end,
                tracks,
                samples,
            }))),
            ..Self::default()
        };
        data.validate(s)?;
        ensure!(progress(end + 1), "固定を中止しました");
        self.baked = data.baked;
        self.reset();
        Ok((end - start + 1) as usize)
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wind_track_seed_and_legacy_start_are_stable() {
        let peak = WindKey { frame: 12, strength: 60., ..Default::default() };
        let mut o = Options::default();
        o.forces.keys.push(peak);
        let migrated = o.forces.take_track();
        assert_eq!(WindKey::at(&migrated, 6., o.forces.wind).strength, 30.);
        o.forces.store_track(&[peak]);
        assert_eq!(o.forces.take_track(), [peak]);
        o.forces.store_track(&migrated);
        o.forces.variation = 20.;
        o.forces.spread = 15.;
        let tick = o.hz / 2;
        let a = o.actor_force(tick, None);
        let mut replay = o.clone();
        replay.hz = o.hz * 2;
        assert_eq!(a, replay.actor_force(2 * tick, Some("second")));
        replay.seed += 1;
        assert_ne!(a, replay.actor_force(2 * tick, None));
        o.forces.wind_excluded.insert("skip".into());
        assert_eq!(o.actor_force(tick, Some("skip")), o.force(tick));
    }

    #[test]
    #[ignore = "set M3WE_TEST_SCENE to a scene with physics"]
    fn measure_constraint_and_collision_time() -> Result<()> {
        use std::{hash::{DefaultHasher, Hasher}, time::Instant};
        let path = std::env::var_os("M3WE_TEST_SCENE").expect("M3WE_TEST_SCENE");
        let (s, settings) = crate::project::open(path.as_ref())?;
        for modern in [false, true] {
            let mut o = settings.job.physics.clone();
            o.modern = modern;
            let mut live = Live::start(&s, 1, &o, None, &[], true, None, None);
            for solver in &mut live.actors {
                solver.stages = Some(Default::default());
            }
            let now = Instant::now();
            let rig = live.rigs(&s, 150., &[], None, false, None, true);
            let mut hash = DefaultHasher::new();
            println!("modern={modern} 150F {:?}", now.elapsed());
            for &i in &live.simulated {
                let solver = &live.actors[i];
                let [joint, contact] = solver.stages.unwrap();
                println!("actor {i} {} bodies {} joints {:?} collisions {:?}",
                    solver.particles.len(), solver.constraints.len(), joint, contact);
                for j in rig[i].iter() {
                    for f in j.p.to_array().into_iter().chain(j.q.to_array()) {
                        hash.write_u32(f.to_bits());
                    }
                }
            }
            println!("150F {:016x}", hash.finish());
        }
        Ok(())
    }

    #[test]
    #[ignore = "uses the five-kind PMX comparison fixture"]
    fn pmx_joint_notices_match_the_solver() -> Result<()> {
        let path = std::path::PathBuf::from(std::env::var_os("M3WE_TEST_JOINTS").unwrap());
        let actor = crate::project::open_model(&path)?;
        assert_eq!(actor.model.joints.len(), 5);
        let notice = actor.model.joint_notice(false).unwrap();
        for name in ["ConeTwist", "Slider", "Hinge"] {
            assert!(notice.contains(&format!("{name} × 1")), "{notice}");
        }
        let rig = actor
            .model
            .bones
            .iter()
            .map(|b| Joint {
                p: b.pos,
                q: Q::IDENTITY,
            })
            .collect::<Vec<_>>();
        for modern in [false, true] {
            let options = Options {
                modern,
                ..Default::default()
            };
            let solver = Solver::new(&actor, &options, &rig, 0.);
            assert_eq!(
                solver
                    .constraints
                    .iter()
                    .map(|v| actor.model.joints[v.index].kind)
                    .collect::<Vec<_>>(),
                vec![1, 2]
            );
        }
        Ok(())
    }
    use crate::{
        model::{Bone, Vertex},
        motion::Motion,
    };
    fn falling_pair() -> Scene {
        let mut scene = scene::blank();
        scene.end = 600;
        let mut model = Model::default();
        for (i, name) in ["髪", "裾"].into_iter().enumerate() {
            let pos = V::new(3. * i as f32, 10., 0.);
            model.bones.push(Bone { name: name.into(), pos, ..Default::default() });
            model.bodies.push(Body {
                bone: Some(i), mode: 1, mass: 1., size: V::splat(0.2),
                position: pos, ..Default::default()
            });
        }
        scene.actors.push(Actor { model, motion: Motion::default(), accessory: vec![] });
        scene
    }

    fn motion_pair(limit: JointLimit) -> (Actor, [Joint; 2]) {
        let mut actor = falling_pair().actors.remove(0);
        let pivot = V::Y * 10.;
        for i in 0..2 {
            actor.model.bones[i].pos = pivot;
            actor.model.bodies[i].position = pivot;
            actor.model.bodies[i].mode = i as u8;
        }
        actor.model.joints.push(JointLimit { a: 0, b: 1, position: pivot, ..limit });
        (actor, [Joint { p: pivot, q: Q::IDENTITY }; 2])
    }

    #[test]
    fn mmd_joint_recovers_without_snapping_or_reversing() {
        let (actor, rig) = motion_pair(JointLimit::default());
        let o = Options { acceleration: 0., floor: false, hz: 60, ..Default::default() };
        let mut solver = Solver::new(&actor, &o, &rig, 0.);
        solver.particles[1].state.world.p.x = 0.4;
        solver.particles[1].state.world.q = Q::from_rotation_z(-0.2);
        for tick in 1..=4 {
            solver.step(&actor, &rig, &o, tick, 1.);
            let pose = solver.particles[1].state.world;
            let remaining = 0.525f32.powi(tick as i32);
            assert!((pose.p.x - 0.4 * remaining).abs() < 1e-5);
            assert!((spin(pose.q).z + 0.2 * remaining).abs() < 1e-5);
        }
    }

    #[test]
    fn mmd_joint_applies_one_spring_per_tick_and_brakes_only_the_limited_axis() {
        let (actor, rig) = motion_pair(JointLimit {
            lower: V::new(1., -0.2, 1.), upper: V::new(-1., 0.2, -1.),
            linear_spring: V::X * 36., ..Default::default()
        });
        for hz in [30, 60, 120] {
            let o = Options { acceleration: 0., floor: false, hz, ..Default::default() };
            let mut solver = Solver::new(&actor, &o, &rig, 0.);
            solver.particles[1].state.world.p.x = 0.5;
            solver.particles[1].state.velocity = V::new(0., 36., 3.);
            solver.step(&actor, &rig, &o, 1, 1.);
            let body = solver.particles[1].state;
            assert!((body.velocity.x + 18. / hz as f32).abs() < 1e-5);
            assert!((body.world.p.y - 10.2).abs() < 1e-5);
            assert!((body.velocity.z - 3.).abs() < 1e-5);
        }
    }

    #[test]
    fn pose_replay_updates_just_the_edited_actor_and_its_rewind_states() {
        use crate::{edit::Document, motion::{ParentLink, SwitchKey}, track::Target};
        for modern in [false, true] {
            let mut s = falling_pair();
            s.actors[0].model.bodies[0].mode = 2;
            s.actors.push(s.actors[0].clone());
            let mut d = Document::new(s, None);
            d.physics.mode = Mode::Always;
            d.physics.noise = true;
            d.physics.modern = modern;
            d.draft.manual = true;
            d.seek(60);
            d.choose(Target::Bone(1, "髪".into()));
            d.viewport_pose(90., false, "", 1.);
            let original = d.viewport_pose(60., false, "", 1.);
            let untouched = d.cache.live.as_ref().unwrap().actors[0].particles.as_ptr();
            d.modify_value(0, 1.);
            d.modify_value(0, 3.);
            let changed = d.viewport_pose(60., false, "", 1.);
            assert_ne!(original[1].joints, changed[1].joints);
            assert_eq!(original[0].joints, changed[0].joints);
            if scene::frame_pool().is_some() {
                assert_eq!(d.cache.live.as_ref().unwrap().actors[0].particles.as_ptr(), untouched);
            }
            let mut keys = d.scene.actors[1].motion.bones.clone();
            keys.insert("髪".into(), vec![d.draft.changes[&(1, "髪".into())].clone()]);
            let mut reference = d.scene.clone();
            reference.actors[1].motion.bones = keys;
            for at in [60., 0., 14., 30., 29.5, 41., 90., 60.] {
                let poses = d.viewport_pose(at, false, "", 1.);
                let fresh = Cache::default().pose(&reference, at, 0, &d.physics, false, false);
                for (a, b) in poses.iter().zip(&fresh) {
                    assert_eq!(a.joints, b.joints, "frame {at}");
                    assert_eq!(a.orientations, b.orientations, "frame {at}");
                }
            }
            d.discard_pose();
            let reset = d.viewport_pose(60., false, "", 1.);
            assert_eq!(reset[1].joints, original[1].joints);
            // Bind only in the middle of the run. Either endpoint alone
            // would wrongly classify the two characters as independent.
            d.scene.actors[0].motion.switches = vec![
                SwitchKey { frame: 10, visible: true, parents: Some([(0, ParentLink {
                    parent: Some((1, 0)), basis: Q::IDENTITY, ..Default::default()
                })].into()), ..Default::default() },
                SwitchKey { frame: 25, visible: true, parents: Some(Default::default()),
                    ..Default::default() },
            ];
            let live = d.cache.live.as_mut().unwrap();
            let prior = live.version;
            live.replay_actor(&d.scene, 1, 60, prior + 1);
            assert_eq!(live.version, prior);
            live.replay_actor(&d.scene, 0, 60, prior + 1);
            assert_eq!(live.version, prior);
        }
    }

    #[test]
    fn graph_bone_history_replays_only_the_changed_interval() {
        use crate::{edit::Document, motion::BoneKey, track::Target};
        for mode in [Mode::Always, Mode::Playback] {
            let mut scene = falling_pair();
            scene.actors[0].model.bodies[0].mode = 2;
            scene.actors[0].motion.bones.insert("髪".into(), [0, 45, 78, 110, 120, 144]
                .map(|frame| BoneKey {
                    frame, pos: V::X * (frame as f32 * 0.01), curves: [scene::LINE; 4],
                    ..Default::default()
                }).into());
            let mut d = Document::new(scene, None);
            d.physics.mode = mode;
            d.physics.modern = mode == Mode::Playback;
            d.physics.noise = true;
            d.choose(Target::Bone(0, "髪".into()));
            d.seek(120);
            d.sel = [120].into();
            let check = |d: &mut Document, at| {
                let actual = d.viewport_pose(at, true, "", 1.);
                let expected = Cache::default().pose(&d.scene, at, d.version, &d.physics, true, false);
                assert_eq!(actual[0].joints, expected[0].joints, "frame {at}");
                assert_eq!(actual[0].orientations, expected[0].orientations, "frame {at}");
            };
            check(&mut d, 150.);
            check(&mut d, 120.);
            let before = d.snapshot();
            let edit = |d: &mut Document| {
                let keys = d.scene.actors[0].motion.bones.get_mut("髪").unwrap();
                keys[4].pos.x += 2.;
            };
            edit(&mut d);
            d.graph_preview_changed(&before, 120);
            let live = d.cache.live.as_ref().unwrap();
            let stride = live.options.hz / 30;
            assert_eq!(live.version, d.version);
            assert_eq!(live.tick, 109 * stride);
            assert!(live.history.iter().chain(&live.recent).all(|p| p.tick < 110 * stride));
            check(&mut d, 120.);
            check(&mut d, 138.5);
            d.cancel_key_preview(before);
            check(&mut d, 131.);
            let before = d.snapshot();
            edit(&mut d);
            d.graph_preview_changed(&before, 120);
            d.commit_graph_key(before);
            check(&mut d, 140.);
            d.history(false);
            check(&mut d, 123.);
            d.history(true);
            check(&mut d, 118.5);
            let before = d.snapshot();
            d.graph_preview_changed(&before, 45);
            assert_ne!(d.cache.live.as_ref().unwrap().version, d.version);
        }
    }

    #[test]
    fn visual_bones_exclude_indirect_and_external_drivers() {
        use crate::{model::Ik, motion::{ParentLink, SwitchKey}};
        let mut s = falling_pair();
        let m = &mut s.actors[0].model;
        for name in ["親", "付与元", "IK", "先端", "節", "指", "目"] {
            m.bones.push(Bone { name: name.into(), ..Default::default() });
        }
        m.bones[0].parent = Some(2);
        m.bones[2].grant = Some(3);
        m.bones[3].grant = Some(2);
        m.bones[7].parent = Some(0);
        m.iks.push(Ik { target: 4, effector: 5, links: vec![6], ..Default::default() });
        let visual = |s: &Scene, name: &str| visual_bones(s, [(0, name)].into_iter());
        for name in ["髪", "親", "付与元", "IK", "先端", "節", "不明"] {
            assert!(!visual(&s, name), "{name}");
        }
        assert!(visual_bones(&s, [(0, "指"), (0, "目")].into_iter()));
        assert!(!visual_bones(&s, [(0, "目"), (0, "節")].into_iter()));
        s.actors.push(falling_pair().actors.remove(0));
        s.actors[1].motion.switches.push(SwitchKey {
            frame: 150,
            parents: Some([(0, ParentLink {
                parent: Some((0, 7)), ..Default::default()
            })].into()),
            ..Default::default()
        });
        s.actors[0].model.bodies.clear();
        assert!(!visual(&s, "指"));
        assert!(visual(&s, "目"));
    }

    #[test]
    fn visual_bones_keep_the_clock_through_drag_key_and_undo() -> Result<()> {
        use crate::{edit::Document, pose_edit::BoneChannels, track::Target};
        for mode in [Mode::Always, Mode::Playback] {
            let mut s = falling_pair();
            s.actors[0].model.bones.push(Bone {
                name: "指".into(), parent: Some(0), ..Default::default()
            });
            let mut d = Document::new(s, None);
            d.physics.mode = mode;
            d.draft.manual = true;
            d.seek(30);
            d.choose(Target::Bone(0, "指".into()));
            d.viewport_pose(30., true, "", 1.);
            let current = |d: &Document| d.cache.live.as_ref().unwrap().version == d.version;
            let revision = d.playback_revision();
            let capture = |d: &Document| BoneChannels::capture(d, 5, |_| Some((V::ZERO, false))).unwrap();
            for cancel in [true, false] {
                let before = d.snapshot();
                let mut drag = capture(&d);
                drag.preview(&mut d, 25.);
                assert!(current(&d));
                drag.finish(&mut d, before, cancel);
                assert_eq!(d.has_drafts(), !cancel);
                assert!(current(&d));
            }
            d.record_active_track()?;
            assert!(current(&d));
            d.history(false);
            assert!(current(&d));
            d.history(true);
            assert!(current(&d));
            if mode == Mode::Playback {
                assert_eq!(d.playback_revision(), revision);
            }
            d.timeline.selected_rows = [d.target.clone(), Target::Bone(0, "髪".into())].into();
            let before = d.snapshot();
            let mut drag = capture(&d);
            drag.preview(&mut d, 15.);
            assert!(!current(&d));
            d.viewport_pose(30., true, "", 1.);
            drag.finish(&mut d, before, true);
            assert!(!current(&d));
        }
        Ok(())
    }

    #[test]
    fn face_edits_reuse_physics_only_for_visual_channels() -> Result<()> {
        use crate::{edit::Document, model::{Impulse, Morph}, track::Target};
        let mut s = falling_pair();
        let m = &mut s.actors[0].model;
        let morph = |name: &str, kind, members: &[usize]| Morph {
            name: name.into(), kind, members: members.iter().map(|&j| (j, 1.)).collect(),
            ..Default::default()
        };
        m.pmx = true;
        m.has_bone_morphs = true;
        m.morphs = vec![
            morph("口", 1, &[]), morph("色", 8, &[]), morph("笑顔", 0, &[0, 1]),
            morph("骨", 2, &[]), morph("風", 10, &[]), morph("切替", 9, &[2, 3]),
            morph("組合せ", 0, &[5]), morph("風あり", 0, &[2, 4]),
        ];
        m.morphs[3].bone_offsets.push((1, V::X, glam::Quat::IDENTITY));
        m.impulses = vec![(4, Impulse { rigid: 0, linear: V::X, ..Default::default() })];
        m.morph_order = vec![6, 7, 2];
        let mut d = Document::new(s, None);
        d.physics.mode = Mode::Always;
        d.seek(90);
        d.viewport_pose(90., false, "", 1.);
        let current = |d: &Document| d.cache.live.as_ref().unwrap().version == d.version;
        d.choose(Target::Face(0, "口".into()));
        d.drag_face(0.4, true);
        assert!(current(&d));
        d.record_active_track()?;
        assert!(current(&d));
        d.history(false);
        assert!(current(&d));
        d.history(true);
        assert!(current(&d));
        d.choose(Target::Face(0, "笑顔".into()));
        let edit = d.snapshot();
        d.drag_face(0.7, false);
        assert!(current(&d));
        d.cancel_key_preview(edit);
        assert!(current(&d));
        for name in ["組合せ", "風あり", "切替", "骨", "風"] {
            d.choose(Target::Face(0, name.into()));
            d.drag_face(0.5, true);
            assert!(!current(&d), "{name} affects dynamics");
            d.viewport_pose(90., false, "", 1.);
            d.discard_pose();
            assert!(!current(&d), "removing {name} changes dynamics too");
            d.viewport_pose(90., false, "", 1.);
        }
        let mixed = d.snapshot_tracks([&Target::Face(0, "風あり".into()), &Target::Camera]);
        d.key_preview_changed(&mixed);
        assert!(!current(&d));
        Ok(())
    }

    #[test]
    fn property_edits_keep_physics_without_reusing_unrelated_snapshots() {
        use crate::{edit::Document, track::Target};
        let mut d = Document::new(falling_pair(), None);
        d.physics.mode = Mode::Always;
        d.seek(120);
        d.viewport_pose(120., false, "", 1.);
        let current = |d: &Document| d.cache.live.as_ref().unwrap().version == d.version;
        for (track, axis, value) in [(Target::Camera, 6, -23.), (Target::Light, 0, 0.42)] {
            d.choose(track);
            d.enter_property(axis, value).unwrap();
            assert!(current(&d));
            d.delete();
            assert!(current(&d));
            d.history(false);
            assert!(current(&d));
            d.history(true);
            assert!(current(&d));
        }
        d.commit_camera(Default::default(), 4);
        assert!(current(&d));
        let before = d.snapshot();
        d.commit(before);
        assert!(!current(&d), "a camera selection is not proof of a camera-only edit");
    }

    #[test]
    fn graph_reuses_only_current_view_only_physics() {
        use crate::{edit::Document, track::Target};
        for mode in [Mode::Always, Mode::Playback] {
            let mut d = Document::new(falling_pair(), None);
            d.physics.mode = mode;
            d.seek(120);
            d.viewport_pose(120., true, "", 1.);
            let current = |d: &Document| d.cache.live.as_ref().unwrap().version == d.version;
            for track in [Target::Camera, Target::Light] {
                d.choose(track);
                let edit = d.snapshot();
                d.key_preview_changed(&edit);
                assert!(current(&d));
                d.cancel_key_preview(edit);
                assert!(current(&d));
                let edit = d.snapshot();
                d.commit_graph_key(edit);
                assert!(current(&d));
                d.history(false);
                assert!(current(&d));
                d.history(true);
                assert!(current(&d));
            }
            let mixed = d.snapshot_tracks([&Target::Camera, &Target::Bone(0, "髪".into())]);
            d.key_preview_changed(&mixed);
            assert!(!current(&d));
            let camera = d.snapshot();
            d.key_preview_changed(&camera);
            assert!(!current(&d), "a stale solver must stay invalid");
            d.viewport_pose(120., true, "", 1.);
            d.physics.seed = d.physics.seed.wrapping_add(1);
            d.key_preview_changed(&camera);
            assert!(!current(&d));
        }
    }

    #[test]
    fn local_parent_edits_validate_targets_without_initializing_live_physics() -> Result<()> {
        use crate::{motion::AccessoryKey, parenting, track::Target};
        let mut scene = falling_pair();
        scene.actors.push(Actor {
            model: Model::default(),
            motion: Motion::default(),
            accessory: vec![AccessoryKey {
                frame: 0, scale: 1., opacity: 1., curves: [scene::LINE; 4],
                ..Default::default()
            }],
        });
        let mut d = crate::edit::Document::new(scene, None);
        d.seek(540);
        d.parenting.keep = false;
        d.choose(Target::Camera);
        assert!(parenting::assign_camera(&mut d, Some((0, 2))).is_err());
        assert!(d.scene.camera.is_empty());
        parenting::assign_camera(&mut d, Some((0, 1)))?;
        assert_eq!(d.scene.camera[0].parent, Some((0, 1)));
        d.choose(Target::Accessory(1));
        assert!(parenting::assign_accessory(&mut d, Some((1, 0))).is_err());
        assert_eq!(d.scene.actors[1].accessory.len(), 1);
        parenting::assign_accessory(&mut d, Some((0, 0)))?;
        assert_eq!(d.scene.actors[1].accessory.last().unwrap().parent, Some((0, 0)));
        assert!(d.cache.live.is_none());
        d.parenting.keep = true;
        parenting::assign_accessory(&mut d, None)?;
        assert!(d.cache.live.is_some());
        Ok(())
    }

    #[test]
    fn trace_step_jump_record_and_undo_keep_the_other_body_moving() -> Result<()> {
        use crate::track::Target;
        for hz in [30, 60, 120] {
            let mut d = crate::edit::Document::new(falling_pair(), None);
            d.physics.mode = Mode::Trace;
            d.physics.hz = hz;
            d.choose(Target::Bone(0, "髪".into()));
            let show = |d: &mut crate::edit::Document, f, playing| {
                d.seek(f);
                d.viewport_pose(f as f32, playing, "", 1.)[0].joints.clone()
            };
            let start = show(&mut d, 0, false);
            let first = show(&mut d, 1, false);
            assert!(first[0].y < start[0].y);
            assert_eq!(show(&mut d, 1, false), first);
            let second = show(&mut d, 2, false);
            assert!(second[0].y < first[0].y);
            assert_eq!(show(&mut d, 4, false), start);
            assert_eq!(show(&mut d, 5, false), first);
            assert_eq!(show(&mut d, 0, false), start);
            assert_eq!(show(&mut d, 2, true), second);
            // Resume from a nonzero edit frame so a mistaken replay from 0
            // cannot pass the continuity assertions by coincidence.
            assert_eq!(show(&mut d, 30, false), start);
            let held = show(&mut d, 31, false);
            assert_eq!(held, first);
            d.record_active_track()?;
            assert_eq!(show(&mut d, 31, false), held);
            assert_eq!(d.scene.actors[0].motion.bones["髪"][0].frame, 31);
            d.key_physics(false)?;
            assert_eq!(show(&mut d, 31, false), held);
            d.history(false);
            assert_eq!(show(&mut d, 31, false), held);
            d.history(true);
            assert_eq!(show(&mut d, 31, false), held);
            let next = show(&mut d, 32, false);
            assert_eq!(next[0], held[0]);
            assert_eq!(next[1], second[1]);
        }
        Ok(())
    }

    #[test]
    fn viewport_rewind_matches_sequential_noise_and_preserves_long_checkpoints() {
        let s = falling_pair();
        for modern in [false, true] {
            let o = Options { modern, noise: true, seed: 293, ..Default::default() };
            let mut reference = Cache::default();
            let mut view = Cache::default();
            let expected: Vec<_> = (0..=180).map(|h| {
                reference.pose(&s, h as f32 * 0.5, 1, &o, false, true)[0].joints.clone()
            }).collect();
            assert!(reference.live.as_ref().unwrap().recent.is_empty());
            for h in [180, 178, 177, 131, 132, 117, 119, 120, 1, 150, 164] {
                let frame = h as f32 * 0.5;
                view.prepare_viewport(&s, frame, 1, &o, false);
                assert_eq!(view.pose(&s, frame, 1, &o, false, false)[0].joints, expected[h]);
            }
            let live = view.live.as_mut().unwrap();
            assert!(!live.recent.is_empty());
            assert_eq!(live.history.len(), 4);
            live.slots = live.history.len() + live.recent.len();
            let before = live.recent.len();
            live.tick += live.options.hz * 4;
            live.remember();
            assert_eq!(live.recent.len(), before - 1);
            assert_eq!(live.history.front().unwrap().tick, 0);
            assert_eq!(live.history.len() + live.recent.len(), live.slots);
            view.prepare_viewport(&s, 0., 2, &o, false);
            view.pose(&s, 0., 2, &o, false, false);
            assert!(view.live.as_ref().unwrap().recent.is_empty());
        }
    }

    #[test]
    fn sparse_rewind_preserves_motion_and_gives_dense_and_whole_seconds_priority() {
        let s = falling_pair();
        for modern in [false, true] {
            let o = Options { modern, seed: 29, noise: true, ..Default::default() };
            let mut view = Cache::default();
            let mut reference = Cache::default();
            for at in [0., 120., 240., 360.] {
                view.prepare_viewport(&s, at, 1, &o, true);
                view.rigs(&s, at, 1, &o, true, false);
            }
            let live = view.live.as_ref().unwrap();
            let step = live.options.hz / 30;
            assert_eq!(live.history.len(), 13);
            assert!(live.recent.len() > RECENT_SLOTS);
            assert!(live.recent.iter().rev().skip(RECENT_SLOTS)
                .all(|p| p.tick.is_multiple_of(5 * step)));
            for f in [58, 119, 178, 237] {
                let p = Live::recent_before(&live.recent, (f / 30 * 30) * step, f * step).unwrap();
                assert_eq!(p.tick / step, f / 5 * 5);
            }
            for at in [178., 119.5, 119., 237., 58., 58.5, 121., 290., 360.] {
                view.prepare_viewport(&s, at, 1, &o, true);
                let actual = view.rigs(&s, at, 1, &o, true, false);
                let expected = reference.rigs(&s, at, 1, &o, true, true);
                assert_eq!(&actual[0][..], &expected[0][..], "at {at}");
            }
            let live = view.live.as_mut().unwrap();
            live.slots = live.history.len() + live.recent.len();
            let slots = live.slots;
            for f in 361..=480 {
                view.prepare_viewport(&s, f as f32, 1, &o, true);
                view.rigs(&s, f as f32, 1, &o, true, false);
                let live = view.live.as_ref().unwrap();
                assert!(live.history.len() + live.recent.len() <= slots);
                assert!(live.recent.len() >= RECENT_SLOTS);
            }
            assert_eq!(view.live.as_ref().unwrap().history.len(), 17);
            view.clear_recent();
            assert!(view.live.as_ref().unwrap().recent.is_empty());
        }
    }


    #[test]
    fn playback_reuses_only_states_before_the_new_cursor_in_the_same_revision() {
        let scene = falling_pair();
        let options = Options { mode: Mode::Playback, noise: true, seed: 93, ..Default::default() };
        let prepare = |f: u32| {
            let mut c = Cache::default();
            c.rigs(&scene, f as f32, 5, &options, true, false);
            c
        };
        for (frame, resumed_at) in [(121, 119), (119, 90), (91, 90), (90, 60), (30, 0)] {
            let prefix = prepare(119).playback_prefix(0, frame);
            let mut worker = Cache::default();
            worker.accept_prepared_playback(&scene, 5, &options, frame, None, prefix.into_iter());
            assert_eq!(worker.prepared_frame(), resumed_at);
            if let Some(live) = worker.live.as_ref() {
                assert!(live.history.iter().all(|p| p.tick % options.hz == 0));
            }
            let mut cache = Cache::default();
            cache.accept_prepared_playback(
                &scene, 5, &options, frame, Some(prepare(119)), std::iter::empty(),
            );
            let live = cache.live.as_ref().unwrap();
            assert_eq!(live.tick / (options.hz / 30), resumed_at);
            assert!(live.history.iter().all(|p| p.tick / (options.hz / 30) < frame));
            let mut reference = Cache::default();
            for at in [frame as f32, frame as f32 + 0.5, frame as f32 + 1.] {
                let actual = cache.rigs(&scene, at, 5, &options, true, false);
                let expected = reference.rigs(&scene, at, 5, &options, true, false);
                assert_eq!(&actual[0][..], &expected[0][..]);
                let from_worker = worker.rigs(&scene, at, 5, &options, true, false);
                assert_eq!(&from_worker[0][..], &expected[0][..]);
            }
        }
        let mut cache = Cache::default();
        cache.accept_prepared_playback(
            &scene, 6, &options, 121, Some(prepare(119)), std::iter::empty(),
        );
        assert!(cache.live.is_none());
        let changed = Options { seed: 94, ..options.clone() };
        let prefix = prepare(119).playback_prefix(0, 121);
        assert!(prefix.iter().all(|p| !p.usable(5, &changed, scene.actors.len(), 121)
            && !p.usable(6, &options, scene.actors.len(), 121)
            && !p.usable(5, &options, scene.actors.len() + 1, 121)));
        cache.accept_prepared_playback(
            &scene, 5, &changed, 121, Some(prepare(119)), std::iter::empty(),
        );
        assert!(cache.live.is_none());
        let steps = [30, 60, 90, 120].into_iter().map(|f| prepare(f).playback_step().unwrap());
        cache.accept_prepared_playback(&scene, 5, &options, 120, Some(prepare(75)), steps);
        let live = cache.live.as_ref().unwrap();
        assert_eq!(live.history.iter().map(|p| p.tick / (options.hz / 30)).collect::<Vec<_>>(),
                   [0, 30, 60, 90]);
    }

    #[test]
    fn seek_across_short_parent_binding_keeps_each_actor_and_rewind_state() {
        use crate::motion::{ParentLink, SwitchKey};
        let mut s = falling_pair();
        let mut parent = s.actors[0].clone();
        parent.model.bodies.clear();
        parent.model.bones[0].pos.x += 4.;
        s.actors.push(parent);
        s.actors.push(s.actors[0].clone());
        s.actors[2].model.bodies[0].mode = 2;
        s.actors[2].motion.switches = vec![
            SwitchKey {
                frame: 19, visible: true,
                parents: Some([(0, ParentLink {
                    parent: Some((1, 0)), basis: Q::IDENTITY, ..Default::default()
                })].into()),
                ..Default::default()
            },
            SwitchKey { frame: 23, visible: true, parents: Some(Default::default()), ..Default::default() },
        ];
        let o = Options { noise: true, seed: 123, ..Default::default() };
        let mut reference = Cache::default();
        let mut view = Cache::default();
        let expected: Vec<_> = (0..=90).map(|f| {
            reference.rigs(&s, f as f32, 0, &o, true, false)
        }).collect();
        for f in [45, 21, 19, 18, 90, 59, 60, 61, 29, 30, 31, 88] {
            view.prepare_viewport(&s, f as f32, 0, &o, true);
            let actual = view.rigs(&s, f as f32, 0, &o, true, false);
            for (rig, target) in actual.iter().zip(&expected[f]) {
                assert_eq!(&rig[..], &target[..], "frame {f}");
            }
        }
    }

    #[test]
    fn prepared_rewind_keeps_only_earlier_states_within_the_tail_budget() {
        let s = falling_pair();
        for modern in [false, true] {
            let o = Options { mode: Mode::Playback, modern, noise: true, seed: 37, ..Default::default() };
            let mut first = Cache::default();
            for at in (5..120).step_by(5).chain([119]) {
                first.prepare_playback_chunk(&s, at, 120, 5, &o);
            }
            let mut next = Cache::default();
            next.accept_prepared_playback(
                &s, 5, &o, 122, None, first.playback_prefix(0, 122).into_iter(),
            );
            next.prepare_playback_chunk(&s, 121, 122, 5, &o);
            next.inherit_prepared_tail(first);
            let live = next.live.as_ref().unwrap();
            assert!(live.recent.len() <= live.preparation_limit());
            let steps = next.playback_prefix(0, 118);
            assert_eq!(steps.last().unwrap().frame, 117);
            let mut view = Cache::default();
            view.accept_prepared_playback(&s, 5, &o, 118, Some(next), std::iter::empty());
            assert_eq!(view.prepared_frame(), 117);
            let live = view.live.as_ref().unwrap();
            assert!(live.recent.iter().all(|c| c.tick < 118 * (live.options.hz / 30)));
            let mut reference = Cache::default();
            for at in [118., 118.5, 112., 112.5, 94., 120.] {
                view.prepare_viewport(&s, at, 5, &o, true);
                let actual = view.rigs(&s, at, 5, &o, true, false);
                let expected = reference.rigs(&s, at, 5, &o, true, false);
                assert_eq!(&actual[0][..], &expected[0][..]);
            }
        }
    }

    #[test]
    fn playback_after_stop_preserves_origin_and_ignores_stale_progress() {
        let s = falling_pair();
        let o = Options { mode: Mode::Playback, noise: true, seed: 37, ..Default::default() };
        let mut c = Cache::default();
        let play = |cache: &mut Cache, frame| {
            cache.prepare_viewport(&s, frame, 5, &o, true);
            cache.rigs(&s, frame, 5, &o, true, false)
        };
        play(&mut c, 333.);
        play(&mut c, 346.);
        let base = PlaybackBase::Live { origin: 333, at: 346 };
        for gap in [29, 30, 150, 151, 152] {
            assert_eq!(c.playback_base(&s, 5, &o, 346 + gap),
                       (30..=150).contains(&gap).then_some(base));
        }
        let mut worker = Cache::default();
        worker.accept_prepared_playback(&s, 5, &o, 470, None, c.playback_seed(base).into_iter());
        assert_eq!(worker.prepared_frame(), 346);
        let steps: Vec<_> = [360, 390, 420, 445].into_iter().map(|f| {
            worker.rigs(&s, f as f32, 5, &o, true, false);
            worker.playback_step().unwrap()
        }).collect();
        c.continue_playback(base, 470, None, steps.into_iter());
        assert_eq!(c.prepared_frame(), 445);
        let live = c.live.as_ref().unwrap();
        let stride = live.options.hz / 30;
        assert_eq!(live.history.front().unwrap().tick, 333 * stride);
        assert_eq!(live.history.back().unwrap().tick, 420 * stride);
        assert!(live.recent.iter().any(|p| p.tick == 345 * stride));
        let mut reference = Cache::default();
        play(&mut reference, 333.);
        play(&mut reference, 346.);
        for at in [470., 470.5, 345., 460.] {
            assert_eq!(&play(&mut c, at)[0][..], &play(&mut reference, at)[0][..]);
        }
        worker.rigs(&s, 479., 5, &o, true, false);
        c.continue_playback(base, 480, Some(worker), std::iter::empty());
        assert_eq!(c.prepared_frame(), 460);
        c.reset_bodies(460, 5);
        assert!(c.playback_base(&s, 5, &o, 520).is_none());
        c.retain_view_edit(5, 6, &o);
        assert!(c.playback_base(&s, 6, &o, 520).is_none());
        assert!(c.live.is_none());
    }

    #[test]
    fn long_viewport_gap_restarts_preview_only_and_short_gaps_use_history() -> Result<()> {
        let mut d = crate::edit::Document::new(falling_pair(), None);
        let mut export = Cache::default();
        let expected = export.pose(&d.scene, 152., d.version, &d.physics, false, true);
        let start = d.viewport_pose(0., true, "", 1.);
        let mut boundary = Cache::default();
        boundary.prepare_viewport(&d.scene, 151., d.version, &d.physics, true);
        boundary.pose(&d.scene, 151., d.version, &d.physics, true, false);
        assert!(boundary.restart.is_none());
        let resumed = d.viewport_pose(152., true, "", 1.);
        assert_eq!(resumed[0].joints, start[0].joints);
        assert_eq!(d.cache.restart, Some((152, d.version)));
        assert_ne!(expected[0].joints, resumed[0].joints);
        let output = d.cache.pose(&d.scene, 152., d.version, &d.physics, false, true);
        assert_eq!(output[0].joints, expected[0].joints);
        assert_eq!(serde_json::to_string(&d.cache)?, "null");
        // A recent checkpoint must take priority over a large time jump.
        let later = export.pose(&d.scene, 210., d.version, &d.physics, false, true);
        export.prepare_viewport(&d.scene, 30., d.version, &d.physics, true);
        assert!(export.restart.is_none());
        let saved = export.pose(&d.scene, 30., d.version, &d.physics, true, false);
        export.prepare_viewport(&d.scene, 210., d.version, &d.physics, true);
        assert!(export.restart.is_none());
        assert_ne!(saved[0].joints, start[0].joints);
        assert_eq!(export.pose(&d.scene, 210., d.version, &d.physics, true, false)[0].joints, later[0].joints);
        assert!(export.restart.is_none());
        Ok(())
    }

    #[test]
    fn presentation_edits_keep_late_physics_and_respect_manual_resets() -> Result<()> {
        use crate::edit::Document;
        for mode in [Mode::Always, Mode::Playback] {
            let mut d = Document::new(falling_pair(), None);
            d.physics.mode = mode;
            d.physics.noise = true;
            let playing = mode == Mode::Playback;
            let revision = d.version;
            let mut reference = d.cache.clone();
            for at in [305., 418.] {
                d.viewport_pose(at, playing, "", 1.);
                reference.prepare_viewport(&d.scene, at, revision, &d.physics, playing);
                reference.pose(&d.scene, at, revision, &d.physics, playing, false);
            }
            d.seek(418);
            d.set_range(418, 520);
            d.set_marker(418, 418, Some("A".into()))?;
            d.set_audio_offset(-6);
            d.set_matte(0, crate::export::MatteMode::Visible);
            let i = d.save_work_range("A")?;
            d.looped = false;
            d.recall_work_range(i, true)?;
            for redo in [false, true] {
                for _ in 0..6 {
                    d.history(redo);
                    assert_eq!(d.cache.restart, Some((305, d.version)));
                    assert_eq!(d.cache.live.as_ref().unwrap().version, d.version);
                    if playing {
                        assert_eq!(d.playback_revision(), revision);
                    }
                }
                assert_eq!(d.dirty(), redo);
            }
            for at in [418., 418.5, 397., 440.] {
                reference.prepare_viewport(&d.scene, at, revision, &d.physics, playing);
                let expected = reference.pose(&d.scene, at, revision, &d.physics, playing, false);
                let actual = d.viewport_pose(at, playing, "", 1.);
                assert_eq!(actual[0].joints, expected[0].joints);
                assert_eq!(actual[0].orientations, expected[0].orientations);
            }
            d.cache.reset_bodies(440, d.version);
            d.set_range(440, 520);
            assert!(d.cache.live.is_none());
            assert_eq!(d.cache.restart, Some((440, d.version)));
            d.viewport_pose(448., playing, "", 1.);
            let live = d.cache.live.as_ref().unwrap();
            assert_eq!(live.history.front().unwrap().tick, 440 * (live.options.hz / 30));
            d.edit_physics(|o| o.seed ^= 1);
            d.history(false);
            assert_ne!(d.playback_revision(), revision);
        }
        Ok(())
    }

    #[test]
    fn distant_play_toggle_checks_off_key_compatibility_before_using_history() {
        for switches in [false, true] {
            let mut s = falling_pair();
            if switches {
                let motion = &mut s.actors[0].motion;
                motion.bones.insert("髪".into(), [0, 300].map(|frame| crate::motion::BoneKey {
                    frame, curves: [scene::LINE; 4], ..Default::default()
                }).into());
                motion.physics_off.insert("髪".into(), vec![300]);
            }
            let mut d = crate::edit::Document::new(s, None);
            for f in [0., 90., 180.] {
                d.viewport_pose(f, false, "", 1.);
            }
            assert!(d.cache.restart.is_none());
            d.viewport_pose(180., true, "", 1.);
            let origin = if switches { 180 } else { 0 };
            assert_eq!(d.cache.restart, switches.then_some((origin, d.version)));
            let live = d.cache.live.as_ref().unwrap();
            assert_eq!(live.history.front().unwrap().tick, origin * (live.options.hz / 30));
            assert_eq!(live.blend_keys, switches);
            d.viewport_pose(181., true, "", 1.);
            assert_eq!(d.cache.restart, switches.then_some((origin, d.version)));
        }
    }

    #[test]
    fn intermediate_physics_keeps_shared_parents_but_skips_unrelated_rigs() -> Result<()> {
        use crate::motion::{ParentLink, SwitchKey};
        let mut s = falling_pair();
        let mut parent = s.actors[0].clone();
        parent.model.bodies.clear();
        s.actors.push(parent.clone());
        s.actors.push(s.actors[0].clone());
        s.actors.push(parent);
        let link = |id, frame| SwitchKey {
            frame, visible: true,
            parents: Some([(0, ParentLink {
                parent: Some((id, 0)), basis: Q::IDENTITY, ..Default::default()
            })].into()),
            ..Default::default()
        };
        s.actors[0].motion.switches = vec![link(1, 0), link(3, 6)];
        s.actors[2].motion.switches = vec![link(1, 0), link(3, 6)];
        let mut sampled = Vec::new();
        scene::walk_subset(&s, 5., Some(&[0, 2]), |i, _, _| sampled.push(i));
        sampled.sort_unstable();
        assert_eq!(sampled, [0, 1, 2]);
        sampled.clear();
        scene::walk_subset(&s, 6., Some(&[0, 2]), |i, _, _| sampled.push(i));
        sampled.sort_unstable();
        assert_eq!(sampled, [0, 2, 3]);
        let o = Options::default();
        let mut continuous = Cache::default();
        let mut direct = Cache::default();
        let mut baked = Cache::default();
        baked.freeze(&s, 2, 12, 0, &o)?;
        for frame in 0..=12 {
            let all = continuous.pose(&s, frame as f32, 0, &o, true, false);
            if frame >= 2 {
                let fixed = baked.pose(&s, frame as f32, 0, &o, false, false);
                for i in 0..4 {
                    assert_eq!(fixed[i].joints, all[i].joints);
                }
            }
            if matches!(frame, 5 | 12) {
                let skipped = direct.pose(&s, frame as f32, 0, &o, true, false);
                for i in 0..4 {
                    assert_eq!(skipped[i].joints, all[i].joints);
                }
            }
        }
        Ok(())
    }

    #[test]
    fn m3we_partial_freeze_keeps_other_models_live() -> Result<()> {
        let mut s = scene::blank();
        for _ in 0..2 {
            let mut model = Model::default();
            model.bones.push(Bone {
                name: "先端".into(),
                pos: V::Y * 10.,
                ..Default::default()
            });
            model.bodies.push(Body {
                bone: Some(0),
                mode: 1,
                mass: 1.,
                position: V::Y * 10.,
                size: V::splat(0.25),
                ..Default::default()
            });
            s.actors.push(Actor {
                model,
                motion: Motion::default(),
                accessory: vec![],
            });
        }
        let clip = |actor, start, y: f32| Frozen {
            gpu: false,
            start,
            end: start + 1,
            tracks: vec![Track {
                actor,
                index: 0,
                name: "先端".into(),
                bind: V::Y * 10.,
                parent: None,
            }],
            samples: [y, y + 1.]
                .into_iter()
                .map(|height| Joint {
                    p: V::Y * height,
                    q: Q::IDENTITY,
                })
                .collect(),
        };
        let per_model = |clips| Cache {
            baked: Some(Arc::new(Clips::Models(clips))),
            ..Cache::default()
        };
        let only_second = per_model(vec![clip(1, 5, 9.)]);
        only_second.validate(&s)?;
        assert!(!only_second.actor_frozen(0) && only_second.actor_frozen(1));
        let cache = per_model(vec![clip(0, 0, 12.), clip(1, 5, 9.)]);
        let mut read: Cache = serde_json::from_slice(&serde_json::to_vec(&cache)?)?;
        read.validate(&s)?;
        let options = Options::default();
        let mut sample = |f| read.pose(&s, f, 0, &options, true, false);
        assert_eq!(sample(0.5)[0].joints[0].y, 12.5);
        let at = sample(2.);
        assert!(at[0].joints[0].y > 13. && at[1].joints[0].y < 10.);
        assert_eq!(sample(5.5)[1].joints[0].y, 9.5);
        let replay = sample(2.);
        assert_eq!(at[0].joints, replay[0].joints);
        assert_eq!(at[1].joints, replay[1].joints);
        Ok(())
    }
    #[test]
    fn reset_bodies_starts_at_pose_without_replacing_bakes() -> Result<()> {
        let mut s = scene::blank();
        let origin = V::Y * 10.;
        let mut a = Actor {
            model: Model::default(),
            motion: Motion::default(),
            accessory: vec![],
        };
        a.model.bones.push(Bone {
            name: "髪".into(),
            pos: origin,
            ..Default::default()
        });
        a.model.bodies.push(Body {
            bone: Some(0),
            mode: 1,
            mass: 1.,
            size: V::splat(0.2),
            position: origin,
            ..Default::default()
        });
        a.motion.bones.insert(
            "髪".into(),
            vec![
                crate::motion::BoneKey {
                    frame: 0,
                    curves: [scene::LINE; 4],
                    ..Default::default()
                },
                crate::motion::BoneKey {
                    frame: 12,
                    pos: V::X * 3.,
                    curves: [scene::LINE; 4],
                    ..Default::default()
                },
            ],
        );
        s.actors.push(a);
        let mut d = crate::edit::Document::new(s, None);
        d.physics.seed = 73;
        d.physics.floor = false;
        d.physics.hz = 120;
        d.physics.mode = Mode::Trace;
        let o = d.physics.clone();
        let v = d.version;
        let s = &d.scene;
        let c = &mut d.cache;
        c.freeze(s, 2, 6, v, &o)?;
        let snapshot = c.clone();
        let fixed = c.rigs(s, 4., v, &o, false, false)[0][0].p;
        c.reset_bodies(4, v);
        assert_eq!(c.rigs(s, 4., v, &o, false, false)[0][0].p, fixed);
        let ordinary = c.rigs(s, 12., v, &o, false, false)[0][0].p;
        let authored = origin + V::X * 3.;
        assert!(ordinary.distance(authored) > 0.1);
        c.reset_bodies(12, v);
        let reset = c.rigs(s, 12., v, &o, false, false)[0][0].p;
        assert!(reset.distance(authored) < 1e-4);
        let particle = c.live.as_ref().unwrap().actors[0].particles[0].state;
        assert_eq!((particle.velocity, particle.omega), (V::ZERO, V::ZERO));
        let next = c.rigs(s, 13., v, &o, true, false)[0][0].p;
        assert!(next.y < reset.y && next.y > ordinary.y);
        assert_eq!(c.rigs(s, 12., v, &o, false, true)[0][0].p, ordinary);
        assert_eq!(c.rigs(s, 4., v, &o, false, false)[0][0].p, fixed);
        assert_eq!(c.rigs(s, 12., v, &o, false, false)[0][0].p, ordinary);
        assert_eq!(*c, snapshot);
        assert_eq!(d.physics, o);
        assert_eq!(d.version, v);
        Ok(())
    }
    #[test]
    fn physics_off_blends_under_a_rotating_external_parent() {
        use crate::motion::{BoneKey, ParentLink, SwitchKey};
        let mut s = scene::blank();
        let actor = |name: &str, pos| Actor {
            model: Model {
                bones: vec![Bone { name: name.into(), pos, ..Default::default() }],
                ..Default::default()
            },
            motion: Motion::default(),
            accessory: vec![],
        };
        let turn = Q::from_rotation_z(std::f32::consts::FRAC_PI_2);
        let mut driver = actor("親", V::ZERO);
        driver.motion.bones.insert("親".into(), vec![
            BoneKey { frame: 1, rot: Q::IDENTITY, ..Default::default() },
            BoneKey { frame: 2, rot: turn, ..Default::default() },
        ]);
        let rest = V::Y * 10.;
        let mut hair = actor("髪", rest);
        hair.model.bodies.push(Body {
            bone: Some(0), mode: 1, mass: 1., size: V::splat(0.2),
            position: rest, ..Default::default()
        });
        hair.motion.switches.push(SwitchKey {
            visible: true,
            parents: Some([(0, ParentLink {
                parent: Some((0, 0)), basis: Q::IDENTITY, ..Default::default()
            })].into()),
            ..Default::default()
        });
        hair.motion.bones.insert("髪".into(), [1, 3].map(|frame| BoneKey {
            frame, rot: Q::IDENTITY, curves: [scene::LINE; 4], ..Default::default()
        }).into());
        hair.motion.physics_off.insert("髪".into(), vec![3]);
        s.actors.extend([driver, hair]);
        let mut cache = Cache::default();
        let options = Options { floor: false, ..Default::default() };
        let mut sample = |frame| cache.rigs(&s, frame, 0, &options, true, false)[1][0].p;
        let on = sample(1.);
        assert!(on.y < rest.y);
        let halfway = sample(2.);
        assert!(halfway.distance(turn * on.lerp(rest, 0.5)) < 1e-4);
        assert!(sample(2.).distance(halfway) < 1e-4);
        assert!(sample(3.).distance(turn * rest) < 1e-4);
    }

    #[test]
    fn preview_impulse_uses_visible_group_weight_even_after_the_override_is_gone() {
        use crate::{model::{Impulse, Morph}, motion::FaceKey};
        let mut s = falling_pair();
        let model = &mut s.actors[0].model;
        model.pmx = true;
        model.morphs = vec![
            Morph { name: "表情".into(), kind: 0, members: vec![(1, 0.5)], ..Default::default() },
            Morph { name: "風".into(), kind: 10, ..Default::default() },
        ];
        model.morph_order = vec![0];
        model.impulses = vec![(1, Impulse { rigid: 0, linear: V::X * 6., ..Default::default() })];
        let options = Options { acceleration: 0., floor: false, hz: 60, ..Default::default() };
        let sample = |cache: &mut Cache, scene: &Scene, frame| {
            cache.rigs(scene, frame, 0, &options, true, false)[0][0].p.x
        };
        let mut preview = Cache::default();
        let mut reference = Cache::default();
        s.actors[0].motion.faces.insert("表情".into(), vec![
            FaceKey { frame: 0, value: 1. }, FaceKey { frame: 1, value: 0. },
        ]);
        let expected = sample(&mut reference, &s, 2.);
        assert!(expected > 0.);
        s.actors[0].motion.faces.clear();
        assert_eq!(sample(&mut preview, &s, 0.), 0.);
        // Repaint the same frame with the live expression, then remove it
        // just like PreviewLanes does before displaying the next frame.
        s.actors[0].motion.faces.insert("表情".into(), vec![FaceKey { frame: 0, value: 1. }]);
        assert_eq!(sample(&mut preview, &s, 0.), 0.);
        s.actors[0].motion.faces.clear();
        let half = sample(&mut preview, &s, 0.5);
        assert!(half > 0.);
        assert_eq!(sample(&mut preview, &s, 0.5), half);
        assert_eq!(sample(&mut preview, &s, 2.), expected);
        // After rewinding, the temporary impulse must not be applied again.
        assert_eq!(sample(&mut preview, &s, 0.), 0.);
        assert_eq!(sample(&mut preview, &s, 2.), 0.);
    }

    #[test]
    fn impulse_morph_stops_then_combines_local_and_world_motion_once() {
        use crate::{model::{Impulse, Morph}, motion::FaceKey};
        let mut a = Actor {
            model: Model {
                pmx: true,
                bodies: vec![Body {
                    mode: 1, mass: 2., size: V::ONE, ..Default::default()
                }],
                morphs: vec![Morph { name: "風".into(), kind: 10, ..Default::default() }],
                impulses: vec![
                    (0, Impulse { local: true, linear: V::X * 4., angular: V::Y, ..Default::default() }),
                    (0, Impulse::default()),
                    (0, Impulse { linear: -V::Y * 2., angular: V::X, ..Default::default() }),
                ],
                ..Default::default()
            },
            motion: Motion::default(),
            accessory: vec![],
        };
        a.motion.faces.insert("風".into(), vec![
            FaceKey { frame: 0, value: 1. }, FaceKey { frame: 1, value: 0. }
        ]);
        let mut solver = Solver::new(&a, &Options::default(), &[], 0.);
        let state = &mut solver.particles[0].state;
        state.world.q = Q::from_rotation_z(std::f32::consts::FRAC_PI_2);
        state.velocity = V::Z;
        state.omega = V::Z;
        for frame in [0, 1] {
            solver.impulses(&a, frame);
            let state = &solver.particles[0].state;
            assert!(state.velocity.distance(V::Y) < 1e-5);
            assert!(state.omega.length() < 1e-5);
        }
    }

    #[test]
    fn playback_render_trace_and_bake_blend_to_same_off_key() -> Result<()> {
        let mut s = scene::blank();
        let mut a = Actor {
            model: Model::default(),
            motion: Motion::default(),
            accessory: vec![],
        };
        let pos = V::Y * 10.;
        a.model.bones.push(Bone {
            name: "髪".into(),
            pos,
            ..Default::default()
        });
        a.model.bodies.push(Body {
            bone: Some(0),
            mode: 1,
            mass: 1.,
            size: V::splat(0.2),
            position: pos,
            ..Default::default()
        });
        a.motion.bones.insert(
            "髪".into(),
            [0, 4]
                .map(|frame| crate::motion::BoneKey {
                    frame,
                    pos: V::X * frame as f32 * 2.,
                    curves: [scene::LINE; 4],
                    ..Default::default()
                })
                .into(),
        );
        a.motion.physics_off.insert("髪".into(), vec![4]);
        s.actors.push(a);
        let mut cache = Cache::default();
        let mut options = Options::default();
        let sample =
            |c: &mut Cache, o: &Options, play, render| c.rigs(&s, 2., 0, o, play, render)[0][0].p;
        let static_frame = sample(&mut cache, &options, false, false);
        let playback = sample(&mut cache, &options, true, false);
        assert!(playback.distance(V::new(4., 10., 0.)) < 1e-4);
        assert!(static_frame.distance(playback) > 1.);
        assert_eq!(sample(&mut cache, &options, false, true), playback);
        options.mode = Mode::Trace;
        assert_eq!(sample(&mut cache, &options, false, false), playback);
        options.mode = Mode::Always;
        cache.freeze(&s, 1, 3, 0, &options)?;
        assert_eq!(sample(&mut cache, &options, false, false), playback);
        Ok(())
    }
    #[test]
    fn fixed_clock_rewind_noise_bake_and_restore() -> Result<()> {
        let mut s = scene::blank();
        let mut model = Model::default();
        model.bones.push(Bone {
            name: "毛先".into(),
            pos: V::new(0., 10., 0.),
            ..Default::default()
        });
        model.vertices.push(Vertex {
            pos: V::new(0., 10., 0.),
            weights: [1., 0., 0., 0.],
            ..Default::default()
        });
        model.bodies.push(Body {
            name: "質点".into(),
            bone: Some(0),
            mode: 1,
            mass: 1.,
            position: V::new(0., 10., 0.),
            size: V::splat(0.5),
            ..Default::default()
        });
        s.actors.push(Actor {
            model,
            motion: Motion::default(),
            accessory: vec![],
        });
        let params = Options {
            noise: true,
            noise_strength: 2.,
            ..Default::default()
        };
        let mut c = Cache::default();
        let mut other = Cache::default();
        let sample =
            |c: &mut Cache, o: &Options, f: f32| c.pose(&s, f, 0, o, true, false)[0].positions[0];
        let expected = sample(&mut c, &params, 12.);
        assert!(expected.y < 9.);
        for step in 0..=24 {
            sample(&mut other, &params, step as f32 / 2.);
        }
        assert_eq!(expected, sample(&mut other, &params, 12.));
        assert!((sample(&mut c, &params, 60.).y - 0.5).abs() < 1e-5);
        assert_eq!(expected, sample(&mut c, &params, 12.));
        let alternate = Options {
            seed: 91,
            modern: true,
            ..params.clone()
        };
        assert_ne!(expected, sample(&mut other, &alternate, 12.));
        assert_eq!(c.freeze(&s, 8, 16, 0, &params)?, 9);
        // Cancelling during the warm-up for a later range must not discard
        // an earlier, already-baked segment.
        let previous = c.clone();
        assert!(
            c.freeze_progress(&s, 25, 26, 0, &params, |f| f < 4)
                .is_err()
        );
        assert_eq!(c, previous);
        let mut read: Cache = serde_json::from_slice(&serde_json::to_vec(&c)?)?;
        read.validate(&s)?;
        assert_eq!(read.frozen(), Some((8, 16)));
        assert_eq!(expected, sample(&mut read, &alternate, 12.));
        let coast = Options {
            acceleration: 0.,
            noise: false,
            floor: false,
            ..Default::default()
        };
        let penultimate = sample(&mut read, &coast, 15.);
        let last = sample(&mut read, &coast, 16.);
        let next = sample(&mut read, &coast, 17.);
        assert!(next.distance(last + (last - penultimate)) < 1e-5);
        sample(&mut read, &coast, 2.);
        assert_eq!(next, sample(&mut read, &coast, 17.));
        read.thaw();
        assert_ne!(expected, sample(&mut read, &alternate, 12.));
        Ok(())
    }
    #[test]
    fn skew_capsule_torque_and_projected_contact_speed() {
        // Orthogonal, off-centre capsule contact. The contact point is not
        // the projection of either centre on the opposite half-axis.
        let mut a = Particle {
            segment: V::X,
            radius: 0.5,
            shape: 2,
            inv_mass: 1.,
            ..Default::default()
        };
        let mut b = Particle {
            segment: V::new(0.5, 1., 0.),
            radius: 0.5,
            shape: 2,
            ..Default::default()
        };
        b.state.world.p = V::new(0.75, 0.5, -0.9);
        let (ra, rb) = contact_arms(&a, &b, V::Z);
        assert!(ra.distance(V::new(0.5, 0., -0.5)) < 1e-5);
        assert!(rb.distance(V::new(-0.25, -0.5, 0.5)) < 1e-5);
        a.incoming = -V::Z * 3.;
        a.state.velocity = V::Z * 2.;
        let material = Body {
            restitution: 0.,
            ..Default::default()
        };
        resolve(&mut a, &mut b, V::Z, false, &material, &material);
        assert_eq!(a.state.velocity, V::ZERO);
    }
    #[test]
    #[ignore = "requires M3WE_TEST_SCENE with animated rigid bodies"]
    fn local_scene_dynamics() -> Result<()> {
        let path = std::path::PathBuf::from(std::env::var_os("M3WE_TEST_SCENE").unwrap());
        let s = crate::project::read(&path)?;
        let idx = s
            .actors
            .iter()
            .position(|a| {
                !a.model.joints.is_empty()
                    && a.model
                        .bodies
                        .iter()
                        .any(|b| b.mode > 0 && b.mass > 0. && b.bone.is_some())
            })
            .expect("剛体付きモデルが必要です");
        let m = &s.actors[idx].model;
        eprintln!(
            "{}: {} bodies, {} joints",
            m.name,
            m.bodies.len(),
            m.joints.len()
        );
        let keyed = scene::pose(&s, 40.);
        for modern in [false, true] {
            let settings = Options {
                modern,
                ..Default::default()
            };
            let mut c = Cache::default();
            let mut forward = vec![];
            let mut rotations = vec![];
            let now = std::time::Instant::now();
            for i in 0..=40 {
                let mut poses = c.pose(&s, i as f32, 0, &settings, true, false);
                assert!(
                    poses[idx]
                        .positions
                        .iter()
                        .all(|p| p.is_finite() && p.length() < 10000.)
                );
                if i == 40 {
                    rotations = std::mem::take(&mut poses[idx].orientations);
                    forward = std::mem::take(&mut poses[idx].positions)
                }
            }
            eprintln!(
                "modern={modern} 0..40 CPU pose {:.2} ms/frame",
                now.elapsed().as_secs_f64() * 1000. / 41.
            );
            c.pose(&s, 32., 0, &settings, true, false);
            for subframe in 65..80 {
                c.pose(&s, subframe as f32 * 0.5, 0, &settings, true, false);
            }
            let replay = c.pose(&s, 40., 0, &settings, true, false);
            assert!(forward == replay[idx].positions);
            assert!(rotations == replay[idx].orientations);
            assert_ne!(forward, keyed[idx].positions);
            assert!(c.freeze(&s, 38, 41, 0, &settings)? > 0);
            assert!(forward == c.pose(&s, 40., 0, &settings, false, true)[idx].positions);
        }
        Ok(())
    }
}
