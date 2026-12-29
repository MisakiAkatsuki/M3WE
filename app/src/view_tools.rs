use super::*;
use glam::{Quat, Vec2, Vec3};

pub(crate) fn project(c: scene::Camera, p: Vec3, w: f32, h: f32) -> Option<Vec2> {
    let v = scene::rotate(-c.rotation).conjugate() * (p - c.target) - Vec3::Z * c.distance;
    if v.z < 0.1 {
        return None;
    }
    let z = if c.perspective {
        v.z
    } else {
        c.distance.abs().max(0.1)
    };
    let scale = h * 0.5 / (c.half_height_ratio(w / h) * z);
    Some(Vec2::new(w * 0.5 + v.x * scale, h * 0.5 - v.y * scale))
}

#[derive(Clone, Copy)]
pub(crate) struct MotionAxes {
    movable: bool,
    pmx: bool,
    fixed: Option<usize>,
}

impl MotionAxes {
    pub(crate) fn enabled(self, axis: usize) -> bool {
        if axis < 3 && !self.movable {
            return false;
        }
        axis < 3 && !self.pmx || self.fixed.is_none_or(|n| axis % 3 == n)
    }
}

pub(crate) fn bone_axes(d: &crate::edit::Document) -> MotionAxes {
    if let Target::Bone(i, name) = &d.target
        && let Some(actor) = d.scene.actors.get(*i)
        && let Some(b) = actor.model.bones.iter().find(|b| b.name == *name)
    {
        let fixed = b.axis.and_then(|n| n.try_normalize()).map(|n| {
            let n = n.abs();
            if n.x >= n.y && n.x >= n.z {
                0
            } else if n.y >= n.z {
                1
            } else {
                2
            }
        });
        MotionAxes {
            movable: b.movable,
            pmx: actor.model.pmx,
            fixed,
        }
    } else {
        MotionAxes {
            movable: true,
            pmx: false,
            fixed: None,
        }
    }
}

fn camera_axis_rotation(
    initial: Vec3,
    previous: Vec3,
    dir: Vec3,
    axis: usize,
    degrees: f32,
) -> Vec3 {
    let q = scene::rotate(initial * (std::f32::consts::PI / 180.));
    // Local roll and global yaw are direct factors of the YXZ rotation.
    // Avoid changing the other two channels at a pitch of +/-90 degrees.
    if (axis == 5 && dir.distance_squared(q * Vec3::Z) < 1e-10)
        || (axis == 4 && dir.distance_squared(Vec3::Y) < 1e-10)
    {
        let mut result = initial;
        result[axis - 3] += degrees;
        return result;
    }
    let q = Quat::from_axis_angle(dir.normalize_or_zero(), degrees.to_radians()) * q;
    let angles = scene::angles(q) * (180. / std::f32::consts::PI);
    let near = |v: Vec3| v + ((previous - v) / 360.).round() * 360.;
    let a = near(angles);
    let b = near(Vec3::new(180. - angles.x, angles.y + 180., angles.z + 180.));
    if a.distance_squared(previous) <= b.distance_squared(previous) {
        a
    } else {
        b
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Handle {
    pub(crate) axis: usize,
    pub(crate) a: Vec2,
    pub(crate) dir: Vec2,
    pub(crate) gain: f32,
}

impl Handle {
    pub(crate) fn new(axis: usize, camera: scene::Camera, pos: Vec3, world: Vec3, size: Vec2) -> Option<Self> {
        let a = project(camera, pos, size.x, size.y)?;
        let basis = scene::rotate(-camera.rotation).conjugate();
        let offset = basis * (pos - camera.target) - Vec3::Z * camera.distance;
        let mut normal = basis * world;
        let depth = if camera.perspective {
            normal -= offset * (normal.z / offset.z);
            offset.z
        } else {
            camera.distance.abs().max(0.1)
        };
        let projected = Vec2::new(normal.x, -normal.y);
        let scale = projected.length();
        let dir = if scale < 0.035 {
            Vec2::new(-1., 1.).normalize()
        } else {
            projected / scale
        };
        let gain = 2. * depth * camera.half_height_ratio(size.x / size.y)
            / (size.y * scale.max(0.32));
        (a.is_finite() && dir.is_finite() && gain.is_finite() && gain > 0.)
            .then_some(Self { axis, a, dir, gain })
    }
    pub(crate) fn separate(handles: &mut [Self]) {
        handles.sort_by(|a, b| a.gain.total_cmp(&b.gain));
        for i in 1..handles.len() {
            let original = handles[i].dir;
            for step in [1., -1., 2., -2., 3.] {
                if handles[..i].iter().all(|prev| prev.dir.dot(handles[i].dir) < 0.87) {
                    break;
                }
                let (s, c) = (step * 0.58_f32).sin_cos();
                handles[i].dir = original * c + Vec2::new(-original.y, original.x) * s;
            }
        }
    }
}

pub(crate) fn rig_geometry(o: Vec3, camera: Option<scene::Camera>, directional: bool, mut segment: impl FnMut(Vec3, Vec3, u32)) {
        let wire = 0xffba56ff;
        let dim = 0x63cbface;
        if let Some(c) = camera {
            let q = scene::rotate(-c.rotation);
            let z = q * Vec3::Z;
            let extent = (c.distance.abs() * 0.16).clamp(2., 9.);
            let half = c.half_height_ratio(c.aspect) * if c.perspective { extent } else { c.distance.abs().max(0.1) };
            let (x, y) = (q * Vec3::X * half * c.aspect, q * Vec3::Y * half);
            let center = o + z * extent;
            let corners = [x + y, x - y, -x - y, -x + y];
            for i in 0..4 {
                let v = corners[i];
                segment(center + v, center + corners[(i+1)%4], wire);
                segment(if c.perspective { o } else { o + v }, center + v, dim);
                if !c.perspective { segment(o + v, o + corners[(i+1)%4], dim); }
            }
            segment(center + y - x * 0.25, center + y * 1.35, wire);
            segment(center + y + x * 0.25, center + y * 1.35, wire);
            segment(o, c.target, dim);
            for v in [Vec3::X, Vec3::Y, Vec3::Z] { segment(c.target - v * 0.35, c.target + v * 0.35, wire); }
        } else {
            for (a, b) in [(Vec3::X, Vec3::Y), (Vec3::Y, Vec3::Z), (Vec3::Z, Vec3::X)] {
                let circle = |j: usize| {
                    let (sn, cs) = (j as f32 * std::f32::consts::TAU / 24.).sin_cos();
                    o + (a * cs + b * sn) * 0.65
                };
                for j in 0..24 { segment(circle(j), circle(j + 1), wire); }
                if directional { segment(o + a * 0.35, Vec3::Y * 10. + a * 0.35, dim); }
            }
        }
}

pub(crate) fn bone_basis(d: &crate::edit::Document, rotations: &[Vec<Quat>], global: bool, axis: usize, i: usize, j: usize) -> Option<(Vec3, Vec3)> {
        let unit = [Vec3::X, Vec3::Y, Vec3::Z][axis % 3];
        let b = d.scene.actors.get(i)?.model.bones.get(j)?;
        let world = *rotations.get(i)?.get(j)?;
        let parent = super::bone_pick::position_basis(d, rotations, j);
        let local = if let Some((x, z)) = b.local_axes
            && let Some(x) = x.try_normalize()
            && let Some(y) = z.cross(x).try_normalize()
        {
            [x, y, x.cross(y)][axis % 3]
        } else {
            unit
        };
        let mut direction = if global {
            unit
        } else {
            world * local
        };
        if (axis >= 3 || d.scene.actors[i].model.pmx)
            && let Some(fixed) = b.axis.and_then(|n| n.try_normalize())
        {
            direction = parent * fixed;
        }
        Some((parent.conjugate() * direction, direction))
}

impl crate::studio::Adjust {
    pub(crate) fn preview(&mut self,d: &mut crate::edit::Document,delta:f32) {
        let a = self;
        a.changed = true;
        a.at_origin = delta == 0.;
        let axis = a.axis;
        if let Some(bones) = &mut a.bones {
            bones.preview(d, delta);
            return;
        }
        // The last pending reset may disappear while dragging. Keep the
        // mode captured at pointer-down for the entire gesture.
        if matches!(a.saved, crate::track::Keys::Face(_)) {
            d.drag_face(a.saved.value(d.frame as f32, axis) + delta, a.prior.is_some());
            return;
        }
        if let crate::track::Keys::Accessory(keys) = &a.saved {
            use crate::track::Channel;
            if let Some(initial) = keys.first() {
                d.preview_accessory_value(axis, initial.value(axis) + delta);
            }
            return;
        }
        let dir = a.direction;
        let mut k = a.saved.clone();
        k.seed_camera(&d.scene, d.frame);
        let t = d.frame as f32;
        let mode = d.insertion();
        if dir == Vec3::ZERO {
            let v = k.value(t, axis) + delta;
            k.put_mode(d.frame, axis, v, mode);
        } else {
            let base = axis / 3 * 3;
            let initial = Vec3::new(k.value(t, base), k.value(t, base + 1), k.value(t, base + 2));
            let next = if base == 0 {
                initial + dir * delta
            } else if d.target == Target::Camera {
                let current =
                    scene::local_view(&d.scene, t).rotation * (180. / std::f32::consts::PI);
                camera_axis_rotation(initial, current, dir, axis, delta)
            } else {
                let q = scene::rotate(initial * (std::f32::consts::PI / 180.));
                let rotation =
                    Quat::from_axis_angle(dir.normalize_or_zero(), delta.to_radians()) * q;
                let v = scene::angles(rotation) * (180. / std::f32::consts::PI);
                v + ((initial - v) / 360.).round() * 360.
            };
            if !next.is_finite() {
                return;
            }
            for i in 0..3 {
                k.put_mode(d.frame, base + i, next[i], mode);
            }
        }
        if d.draft.manual && matches!(d.target, Target::Bone(..)) {
            d.stage_bone(&k);
        } else {
            k.write_to(d, &a.before);
            d.sel = std::collections::BTreeSet::from([d.frame]);
        }
    }
    pub(crate) fn finish(self, d: &mut crate::edit::Document, cancel: bool) {
        if !self.changed {
            return;
        }
        if let Some(bones) = self.bones {
            bones.finish(d, self.before, cancel);
        } else if matches!(self.saved, crate::track::Keys::Accessory(_)) {
            d.finish_accessory_drag(self.before, self.prior, cancel || self.at_origin);
        } else if cancel || self.at_origin {
            // A preview can split the curves at a new key. Returning to
            // the origin restores both neighbours, not just the value.
            if let Some(prior) = self.prior {
                d.restore_draft(prior);
            } else {
                d.cancel_key_preview(self.before);
            }
        } else if self.prior.is_none() {
            d.commit_keys(self.before);
        }
    }
}

#[cfg(test)]
mod camera_axis_tests {
    use super::{Vec3, camera_axis_rotation, scene};

    #[test]
    fn orthographic_gate_matches_raster_picking_and_dragging() {
        use super::{Handle, Vec2, project};
        for (w, h, distance, fov) in [
            (896., 896., -48., 32.), (896., 896., -48., 60.),
            (1280., 720., -40., 32.), (720., 1280., -48., 60.),
        ] {
            let mut camera = scene::Camera {
                distance, fov, aspect: w / h, perspective: false, mmd_ortho: true,
                ..Default::default()
            };
            let point = camera.target + Vec3::new(10., 2., 5.);
            for (size, gate) in [(Vec2::new(w, h), h), (Vec2::new(1510., 1024.), h * 0.6)] {
                if gate != h {
                    crate::viewport::widen(&mut camera, size.y / gate);
                }
                let matrix = crate::render::camera_matrix(&camera, size.x / size.y);
                let projected = matrix.project_point3(point);
                let raster = size * (Vec2::splat(0.5) + projected.truncate() * Vec2::new(0.5, -0.5));
                let screen = project(camera, point, size.x, size.y).unwrap();
                let pixels = gate * camera.aspect / distance.abs();
                assert!(screen.distance(size * 0.5 + Vec2::new(10., -2.) * pixels) < 0.001);
                assert!(screen.distance(raster) < 0.001);
                let handle = Handle::new(0, camera, point, Vec3::X, size).unwrap();
                assert!((handle.gain * pixels - 1.).abs() < 1e-5);
                assert_eq!(camera.fov, fov);
            }
        }
    }

    #[test]
    fn returning_accessory_axis_to_origin_conserves_keys_and_selection() {
        use crate::{edit::Document, motion::{AccessoryKey, Actor}, studio::Adjust, track::Target};
        let mut scene = scene::blank();
        scene.actors.push(Actor {
            model: Default::default(), motion: Default::default(),
            accessory: [0, 12].map(|frame| AccessoryKey {
                frame, pos: Vec3::X * frame as f32, opacity: 0.8, scale: 1.,
                curves: [[24, 50, 81, 96]; 4], ..Default::default()
            }).into(),
        });
        let mut d = Document::new(scene, None);
        d.choose(Target::Accessory(0));
        d.frame = 6;
        d.sel.insert(12);
        let original = d.scene.actors[0].accessory.clone();
        for (at_origin, cancel) in [(true, false), (false, true), (false, false)] {
            let drag = Adjust {
                axis: 0, changed: true, at_origin, fixed_gain: true,
                start: glam::Vec2::ZERO, screen: glam::Vec2::NEG_Y, amount: 0.03,
                direction: Vec3::ZERO, prior: None, before: d.snapshot(),
                saved: d.property_keys(), turn: None, axis_drag: None, bones: None,
            };
            let x = drag.saved.value(6., 0);
            d.preview_accessory_value(0, x + 2.);
            d.preview_accessory_value(0, if at_origin { x } else { x + 1. });
            assert_eq!(d.scene.actors[0].accessory, original);
            assert_eq!(d.sel, [12].into());
            assert_eq!(d.property_values()[0], if at_origin { x } else { x + 1. });
            drag.finish(&mut d, cancel);
            assert!(!d.has_drafts());
            if !at_origin && !cancel {
                assert_eq!(d.scene.actors[0].accessory.len(), 3);
                assert!(d.dirty());
                d.history(false);
            }
            assert_eq!(d.scene.actors[0].accessory, original);
            assert_eq!(d.sel, [12].into());
            assert!(!d.dirty());
        }
    }

    #[test]
    fn accessory_slider_restores_manual_pose_and_records_one_auto_key_on_release() {
        use crate::{edit::Document, motion::{AccessoryKey, Actor}, track::Target};
        let mut scene = scene::blank();
        scene.actors.push(Actor {
            model: Default::default(), motion: Default::default(),
            accessory: vec![AccessoryKey {
                frame: 18, opacity: 0.75, scale: 1.5, shadow: true, ..Default::default()
            }],
        });
        let mut d = Document::new(scene, None);
        d.choose(Target::Accessory(0));
        d.frame = 9;
        d.axis = 7;
        d.draft.manual = true;
        d.modify_value(0, 4.);
        let draft = d.pending_accessory(0).cloned();
        let before = d.snapshot();
        let prior = d.prior_draft();
        d.preview_accessory_value(7, 0.2);
        d.finish_accessory_drag(before, prior, true);
        assert_eq!(d.pending_accessory(0), draft.as_ref());
        assert!(d.undo.is_empty());
        d.discard_pose();
        d.draft.manual = false;
        let before = d.snapshot();
        let original = d.scene.actors[0].accessory.clone();
        let buffer = d.scene.actors[0].accessory.as_ptr();
        for value in [0.3, 0.4, 0.25] {
            d.preview_accessory_value(7, value);
            assert_eq!(d.scene.actors[0].accessory.as_ptr(), buffer);
            assert_eq!(d.scene.actors[0].accessory, original);
            assert_eq!(d.property_values()[7], value);
        }
        d.finish_accessory_drag(before, None, false);
        assert_eq!(d.undo.len(), 1);
        assert!(!d.has_drafts());
        assert_eq!(d.keys().frames(), [0, 9, 18]);
        assert_eq!(d.scene.actors[0].accessory[0].opacity, 0.75);
        assert_eq!(d.scene.actors[0].accessory[1].opacity, 0.25);
        assert!(d.scene.actors[0].accessory[1].shadow);
        d.history(false);
        assert_eq!(d.scene.actors[0].accessory, original);
    }

    #[test]
    fn pole_roll_and_world_yaw_leave_unrelated_axes_intact() {
        for pitch in [-90., 90.] {
            let angle = Vec3::new(pitch, 378., -18.);
            let q = scene::rotate(angle * (std::f32::consts::PI / 180.));
            assert_eq!(
                camera_axis_rotation(angle, angle, q * Vec3::Z, 5, 4.),
                angle + Vec3::Z * 4.
            );
            assert_eq!(
                camera_axis_rotation(angle, angle, Vec3::Y, 4, -8.),
                angle - Vec3::Y * 8.
            );
        }
        let angle = Vec3::new(89., 0., 0.);
        let result = camera_axis_rotation(angle, angle, Vec3::X, 3, 2.);
        assert!(result.distance(Vec3::new(91., 0., 0.)) < 0.01);
    }
}

#[cfg(test)]
mod motion_axis_tests {
    use super::MotionAxes;

    #[test]
    fn axis_buttons_match_view_gizmo_restrictions() {
        let mut axes = MotionAxes {
            movable: false,
            pmx: true,
            fixed: Some(1),
        };
        let active = |a: MotionAxes| (0..6).filter(|&n| a.enabled(n)).collect::<Vec<_>>();
        assert_eq!(active(axes), [4]);
        axes.movable = true;
        assert_eq!(active(axes), [1, 4]);
        axes.pmx = false;
        assert_eq!(active(axes), [0, 1, 2, 4]);
        axes.fixed = None;
        assert_eq!(active(axes), [0, 1, 2, 3, 4, 5]);
    }
}
