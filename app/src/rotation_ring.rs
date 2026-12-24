//! Screen-space bone rotation handles. Use the same polygon for picking
//! and painting, including rings seen almost edge on.
use glam::{Vec2, Vec3};

pub(crate) const STEPS: usize = 48;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Ring {
    pub axis: usize,
    pub pivot: Vec2,
    u: Vec2,
    v: Vec2,
}

impl Ring {
    pub fn new(axis: usize, pivot: Vec2, normal: Vec3, right: Vec3, up: Vec3, forward: Vec3) -> Self {
        let radius = 32. + (axis % 3) as f32 * 3.;
        let along = Vec2::new(normal.dot(up), normal.dot(right));
        let u = if along.length_squared() < 1e-8 {
            Vec2::X
        } else {
            along.normalize()
        } * radius;
        let facing = normal.dot(forward);
        let v = Vec2::new(u.y, -u.x) * facing.abs().max(0.18).copysign(facing);
        Self { axis, pivot, u, v }
    }

    pub fn point(self, step: usize) -> Vec2 {
        let angle = std::f32::consts::TAU * (step % STEPS) as f32 / STEPS as f32;
        let (s, c) = angle.sin_cos();
        self.pivot + self.u * c + self.v * s
    }

    fn unproject(self, p: Vec2) -> Vec2 {
        let offset = p - self.pivot;
        Vec2::new(offset.dot(self.u) / self.u.length_squared(),
                  offset.dot(self.v) / self.v.length_squared())
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Turn {
    pub(super) ring: Ring,
    last: Vec2,
    tangent: Vec2,
    pub degrees: f32,
}

impl Turn {
    pub(crate) fn pick(rings: &[Ring], p: Vec2) -> Option<Self> {
        let mut best = None;
        let mut distance = 6.5f32.powi(2);
        for &ring in rings {
            if !(64.0..=2025.0).contains(&p.distance_squared(ring.pivot)) {
                continue;
            }
            let mut a = ring.point(0);
            for i in 1..=STEPS {
                let b = ring.point(i);
                let d = b - a;
                let nearest = a + d * ((p - a).dot(d) / d.length_squared()).clamp(0., 1.);
                let gap = p.distance_squared(nearest);
                if gap < distance {
                    distance = gap;
                    best = Some(Self { ring, last: p, tangent: d.normalize(), degrees: 0. });
                }
                a = b;
            }
        }
        best
    }

    // Freeze the axes at mouse-down. Advance by signed angular increments so
    // crossing the seam and pressing Shift mid-drag do not change prior turns.
    pub fn advance(&mut self, p: Vec2, slow: bool) -> f32 {
        let ring = self.ring;
        let previous = std::mem::replace(&mut self.last, p);
        let radians = if ring.v.length() < 0.28 * ring.u.length() {
            (p - previous).dot(self.tangent) / ring.u.length()
        } else {
            let a = ring.unproject(previous);
            let b = ring.unproject(p);
            if a.length_squared().min(b.length_squared()) < 0.12 * 0.12 {
                0.
            } else {
                a.perp_dot(b).atan2(a.dot(b))
            }
        };
        self.degrees += radians.to_degrees() * if slow { 0.1 } else { 1. };
        self.degrees
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ring(axis: usize, normal: Vec3) -> Ring {
        Ring::new(axis, Vec2::new(123., 201.), normal, Vec3::X, Vec3::Y, Vec3::Z)
    }

    #[test]
    fn each_axis_can_be_grabbed_from_the_front_including_edge_on_rings() {
        let rings = [ring(3, Vec3::X), ring(4, Vec3::Y), ring(5, Vec3::Z)];
        assert!(Turn::pick(&rings, rings[0].pivot).is_none());
        for r in rings {
            assert!((0..STEPS).any(|i| {
                let Some(mut turn) = Turn::pick(&rings, r.point(i)) else { return false };
                turn.ring.axis == r.axis && turn.advance(r.point(i + 1), false) > 0.
            }));
        }
        assert!(Turn::pick(&rings[0..1], rings[0].pivot + Vec2::X * 12.5).is_none());
    }

    #[test]
    fn oblique_turn_follows_a_full_revolution_and_keeps_precision_incremental() {
        for z in [0.55, -0.55] {
            let r = ring(4, Vec3::new(0.7, 0.2, z).normalize());
            let mut turn = Turn::pick(&[r], r.point(0)).unwrap();
            for i in 1..=STEPS {
                turn.advance(r.point(i), false);
            }
            assert!((turn.degrees - 360.).abs() < 0.002);
            assert!((turn.advance(r.point(12), true) - 369.).abs() < 0.002);
            turn.advance(r.pivot, false);
            assert!((turn.advance(r.point(36), false) - 369.).abs() < 0.002);
        }
    }
}
