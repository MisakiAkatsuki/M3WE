use crate::model::Model;
use crate::motion::*;
use crate::parenting::{self, Bindings};
use glam::{EulerRot, Quat, Vec3};
use rayon::prelude::*;

// Authored frames use the MMD time base, regardless of preview and output fps.
pub(crate) const SCENE_FPS: u32 = 30;

pub(crate) fn scene_timecode(frame: u32) -> String {
    let seconds = frame / SCENE_FPS;
    format!("{}:{:02}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60, frame % SCENE_FPS)
}

#[derive(Default)]
pub struct Pose {
    /// Final world placement of a rigid X mesh, including its parent bone.
    pub x_transform: Option<(Vec3, Quat, f32)>,
    /// Skeleton and material pose are final. The preview will fill its own vertex stream.
    pub(crate) gpu_weights: Option<Vec<f32>>,
    pub positions: Vec<Vec3>,
    pub normals: Vec<Vec3>,
    pub joints: Vec<Vec3>,
    pub orientations: Vec<Quat>,
    pub materials: Vec<crate::model::Material>,
    pub uvs: Vec<glam::Vec2>,
    pub extra_uvs: Vec<glam::Vec2>,
    pub uv_channels: Vec<[glam::Vec4; 4]>,
    pub opacity: f32,
    pub cast: bool,
}
#[derive(Debug, Clone, Copy)]
pub struct Camera {
    pub extra: crate::rig::Extra,
    pub target: Vec3,
    pub rotation: Vec3,
    pub distance: f32,
    pub fov: f32,
    pub output_fov: f32,
    pub perspective: bool,
    pub mmd_ortho: bool,
    /// Only the live viewport includes space outside the output frame.
    pub(crate) preview_half_height: Option<f32>,
    pub light: Vec3,
    pub color: Vec3,
    pub aspect: f32,
    /// The soft renderer supplies a fallback shadow only on an empty track.
    /// An authored mode 0 must remain off in both renderers.
    pub shadow_keyed: bool,
    pub shadow_mode: u8,
    pub shadow_step_distance: f32,
    pub shadow_distance: f32,
}
impl Default for Camera {
    fn default() -> Self {
        Self {
            extra: Default::default(),
            target: Vec3::Y * 10.,
            rotation: Vec3::ZERO,
            distance: -42.,
            fov: 32.,
            output_fov: 32.,
            perspective: true,
            mmd_ortho: true,
            preview_half_height: None,
            light: Vec3::new(-0.5, -1., 0.5),
            color: Vec3::splat(0.95),
            aspect: 16. / 9.,
            shadow_keyed: false,
            shadow_mode: 0,
            shadow_step_distance: 0.01125,
            shadow_distance: 0.01125,
        }
    }
}
impl Camera {
    /// Vertical half-span per unit of depth (per unit of orbit distance
    /// for parallel views). The authored angle is never replaced.
    pub(crate) fn half_height_ratio(&self, aspect: f32) -> f32 {
        if !self.perspective && self.mmd_ortho {
            self.preview_half_height.unwrap_or_else(|| 0.5 / aspect.max(f32::EPSILON))
        } else {
            (0.5 * self.fov.clamp(0.1, 179.).to_radians()).tan()
        }
    }
}
/// MMD 9.32 writes this neutral key when saving an untouched project.
/// Keep the empty-track fallback unchanged for existing M3WE projects.
pub(crate) fn initial_light() -> LightKey {
    LightKey {
        frame: 0,
        direction: Vec3::new(-0.5, -1., 0.5),
        color: Vec3::splat(0.602),
    }
}

pub(crate) fn new_project() -> Scene {
    let mut scene = blank();
    scene.lights.push(initial_light());
    scene
}

pub fn blank() -> Scene {
    Scene {
        rig: Default::default(),
        actors: vec![],
        draw_order: vec![],
        calculation_order: vec![],
        camera: vec![],
        lights: vec![],
        wind: vec![],
        shadows: vec![],
        end: 300,
        width: 1920,
        height: 1080,
    }
}
pub const LINE: [u8; 4] = [20, 20, 107, 107];
pub(crate) fn is_linear([x1, y1, x2, y2]: [u8; 4]) -> bool {
    x1 == y1 && x2 == y2
}
pub fn ease(points: [u8; 4], t: f32) -> f32 {
    if t <= 0. || t >= 1. || is_linear(points) {
        return t;
    }
    // Round only the final value: a flat end tangent can otherwise reverse
    // by one float step as it approaches a weight of one.
    let t = f64::from(t);
    let [a, b, c, d] = points.map(|v| f64::from(v.min(127)) / 127.);
    let cubic = |p: f64, q: f64, u: f64| (3. * (1. - u) * ((1. - u) * p + u * q) + u * u) * u;
    // Returning the midpoint after a fixed number of bisections quantizes
    // time. Two close samples of that staircase produce a sawtooth velocity.
    // Solve x(u)=t inside a bracket, keeping even flat tangents bounded.
    let (mut lo, mut hi) = (0., 1.);
    let mut u = t;
    for _ in 0..6 {
        let x = cubic(a, c, u);
        if x == t {
            return cubic(b, d, u) as f32;
        }
        if x < t { lo = u; } else { hi = u; }
        let v = 1. - u;
        let slope = 3. * (a * v * v + 2. * (c - a) * v * u + (1. - c) * u * u);
        let next = if slope > 0. { u - (x - t) / slope } else { (lo + hi) * 0.5 };
        if next == u {
            return cubic(b, d, u) as f32;
        }
        u = if next > lo && next < hi { next } else { (lo + hi) * 0.5 };
    }
    // Near a horizontal tangent Newton's step may jump past the solution.
    // Resolve the remaining interval without assuming a minimum derivative.
    for _ in 0..16 {
        let x = cubic(a, c, u);
        if x == t { break; }
        if x < t { lo = u; } else { hi = u; }
        u = (lo + hi) * 0.5;
    }
    cubic(b, d, u) as f32
}

#[cfg(test)]
#[test]
fn eased_graph_velocity_tracks_the_bezier_tangent_without_quantization() {
    // Evaluate the reference at known parameter values so it does not
    // depend on the inverse used by the renderer.
    let curve = [42, 0, 85, 127];
    let x1 = 42. / 127.;
    let x2 = 85. / 127.;
    let r = crate::track::graph_speed_radius(15.) / 30.;
    for i in 1..500 {
        let u = i as f32 / 500.;
        let v = 1. - u;
        let t = 3. * v * u * (v * x1 + u * x2) + u * u * u;
        let velocity = (ease(curve, t + r) - ease(curve, t - r)) / (2. * r);
        let expected = 2. * v * u / (x1 * v * v + 2. * (x2 - x1) * v * u + (1. - x2) * u * u);
        assert!((velocity - expected).abs() < 0.001, "u={u} expected={expected}, got {velocity}");
    }
    for curve in [[0, 127, 0, 127], [127, 0, 0, 127], [127, 0, 127, 0]] {
        let mut previous = 0.;
        for i in 0..=512 {
            let value = ease(curve, i as f32 / 512.);
            assert!(value >= previous && value <= 1., "{curve:?} at {i}/512: {previous} -> {value}");
            previous = value;
        }
    }
    assert_eq!(ease(LINE, 0.12345), 0.12345);
}
pub fn between<K>(keys: &[K], f: f32, at: impl Fn(&K) -> u32) -> Option<(&K, &K, f32)> {
    let hi = keys.partition_point(|k| at(k) as f32 <= f);
    let a = keys.get(hi.saturating_sub(1))?;
    let b = keys.get(hi).unwrap_or(a);
    let t = ((f - at(a) as f32) / at(b).saturating_sub(at(a)).max(1) as f32).clamp(0., 1.);
    Some((a, b, t))
}
pub fn angles(q: Quat) -> Vec3 {
    let (y, x, z) = q.to_euler(EulerRot::YXZ);
    Vec3::new(x, y, z)
}
pub fn rotate(r: Vec3) -> Quat {
    Quat::from_euler(EulerRot::YXZ, r.y, r.x, r.z)
}
/// Interpolate towards the *incoming* placement at a parent switch.
/// Sampling on the key itself already uses that key as the left endpoint.
/// Scale and opacity still use the original segment time.
pub(crate) fn accessory_motion(a: &AccessoryKey, b: &AccessoryKey, t: f32) -> (Vec3, Vec3, f32) {
    let (end, rotation) = b.incoming.filter(|_| a.parent != b.parent).unwrap_or((b.pos, b.rotation));
    let [x, y, z, r] = b.curves.map(|c| ease(c, t));
    let pos = if x == y && y == z {
        a.pos.lerp(end, x)
    } else {
        a.pos + (end - a.pos) * Vec3::new(x, y, z)
    };
    (pos, rotation, r)
}
// The PMM stores an X accessory's Euler channels. FrameWeave evaluates
// them as one quaternion, keeping their authored turns at exact keys.
fn accessory_rotation(a: Vec3, b: Vec3, t: f32) -> Quat {
    if t <= 0. || a == b {
        rotate(a)
    } else if t >= 1. {
        rotate(b)
    } else {
        rotate(a).slerp(rotate(b), t).normalize()
    }
}
pub fn accessory_angles(a: Vec3, b: Vec3, t: f32) -> Vec3 {
    if t <= 0. || a == b {
        return a;
    }
    if t >= 1. {
        return b;
    }
    let principal = angles(accessory_rotation(a, b, t));
    let turn = std::f32::consts::TAU;
    principal + ((a.lerp(b, t) - principal) / turn).round() * turn
}
#[cfg(test)]
#[test]
fn accessory_spin_keeps_authored_turns_and_follows_the_short_arc() {
    let a = Vec3::Y * 170f32.to_radians();
    let b = Vec3::Y * (-170f32).to_radians();
    assert_eq!(accessory_angles(a, b, 0.), a);
    assert_eq!(accessory_angles(a, b, 1.), b);
    let halfway = rotate(accessory_angles(a, b, 0.5)) * Vec3::Z;
    assert!(halfway.distance(Vec3::NEG_Z) < 1e-5);
}
pub fn bone(keys: &[BoneKey], f: f32) -> (Vec3, Quat) {
    let Some((a, b, u)) = between(keys, f, |k| k.frame) else {
        return (Vec3::ZERO, Quat::IDENTITY);
    };
    let [x, y, z, r] = b.curves.map(|c| ease(c, u));
    (
        a.pos + (b.pos - a.pos) * Vec3::new(x, y, z),
        a.rot.slerp(b.rot, r).normalize(),
    )
}
pub fn face(keys: &[FaceKey], f: f32) -> f32 {
    between(keys, f, |k| k.frame).map_or(0., |(a, b, u)| a.value + (b.value - a.value) * u)
}
pub fn view(s: &Scene, f: f32) -> Camera {
    view_of_track(s, f, s.rig.output_at(f as u32))
}
pub(crate) fn view_of_track(s: &Scene, f: f32, index: usize) -> Camera {
    let keys=s.camera_track(index);
    let mut last=None;
    let mut values=Vec::new();
    let mut get=|i:usize,b:usize| {
        if last!=Some(i) {
            values=walk_subset(s, f, Some(&[i]), |_, _, _| {});
            last=Some(i);
        }
        values.get(i)?.get(b).copied()
    };
    let basis=parenting::track_mount(keys, f, &mut get);
    let world=parenting::transform(sample_view(s,f,index),basis);
    crate::target_camera::evaluate(s,index,f,world,get)
}
pub(crate) fn view_with_rigs(s:&Scene,f:f32,rigs:&[Skeleton])->Camera{
    let index=s.rig.output_at(f as u32);
    let keys=s.camera_track(index);
    let get=|i:usize,b:usize| rigs.get(i)?.get(b).copied();
    let base=parenting::track_mount(keys,f,get);
    crate::target_camera::evaluate(s,index,f,parenting::transform(sample_view(s,f,index),base),get)
}
pub fn view_with_pose(s: &Scene, f: f32, poses: &[Pose]) -> Camera {
    track_view_with_pose(s, f, poses, s.rig.output_at(f as u32))
}
pub(crate) fn track_view_with_pose(s: &Scene, f: f32, poses: &[Pose], index:usize) -> Camera {
    projected_camera(s, f, poses, index, sample_view(s, f, index))
}
pub(crate) fn projected_camera(s:&Scene, f:f32, poses:&[Pose], index:usize, local:Camera)->Camera {
    let get=|i:usize,b:usize| {
        let actor = poses.get(i)?;
        Some(Joint {
            p: *actor.joints.get(b)?,
            q: *actor.orientations.get(b)?,
        })
    };
    let base = parenting::track_mount(s.camera_track(index), f, get);
    crate::target_camera::evaluate(s,index,f,parenting::transform(local,base),get)
}
pub(crate) fn local_view(s: &Scene, f: f32) -> Camera {
    sample_view(s, f, s.rig.camera)
}
pub(crate) fn sample_view(s: &Scene, f: f32, index: usize) -> Camera {
    let track = s.camera_track(index);
    let mut c = Camera {
        aspect: s.width.max(1) as f32 / s.height.max(1) as f32,
        ..Default::default()
    };
    if let Some((a, b, u)) = between(track, f, |k| k.frame) {
        let u = if b.frame == a.frame.saturating_add(1) {
            0.
        } else {
            u
        };
        let [x, y, z, r, d, l] = b.curves.map(|q| ease(q, u));
        c.target = a.target + (b.target - a.target) * Vec3::new(x, y, z);
        c.rotation = a.rotation.lerp(b.rotation, r);
        c.distance = a.distance + (b.distance - a.distance) * d;
        c.fov = a.fov + (b.fov - a.fov) * l;
        c.perspective = a.perspective;
        c.mmd_ortho = a.mmd_ortho;
    } else if index == 0 && let Some(view) = s.rig.framing {
        c.target = view.target;
        c.distance = view.distance;
        c.rotation = view.rotation;
    }
    s.illumination(f, &mut c);
    if let Some((a, b, u)) = between(&s.shadows, f, |k| k.frame) {
        c.shadow_keyed = true;
        c.shadow_mode = if u >= 1. { b.mode } else { a.mode };
        c.shadow_step_distance = if u >= 1. { b.distance } else { a.distance };
        c.shadow_distance = a.distance + (b.distance - a.distance) * u;
    }
    c.output_fov = c.fov;
    c
}
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Joint {
    pub p: Vec3,
    pub q: Quat,
}
fn update(i: usize, m: &Model, local: &[Joint], world: &mut [Joint], external: &Bindings) {
    let bone = &m.bones[i];
    let t = local[i];
    let transform = external.get(i).copied().flatten();
    let pose = if transform.is_some_and(|t| t.world_space) {
        t
    } else if let Some(k) = bone.parent.filter(|&x| x < world.len()) {
        let a = world[k];
        Joint {
            p: a.p + a.q * (bone.pos - m.bones[k].pos + t.p),
            q: (a.q * t.q).normalize(),
        }
    } else {
        Joint {
            p: bone.pos + t.p,
            q: t.q,
        }
    };
    world[i] = transform.map_or(pose, |t| t.transform.then(pose));
}
pub(crate) fn morph_weights(a: &Actor, frame: f32) -> Vec<f32> {
    let m = &a.model;
    let mut w: Vec<_> = m
        .morphs
        .iter()
        .map(|morph| {
            let base = a.motion
                .faces
                .get(&morph.name)
                .map_or(0., |keys| face(keys, frame));
            a.motion.corrected_face(&morph.name, frame, base)
        })
        .collect();
    if !m.pmx {
        return w;
    }
    let flip = |i: usize, value: f32, w: &mut [f32]| {
        let slots = &m.morphs[i].members;
        if slots.is_empty() || !value.is_finite() || value <= 0. {
            return;
        }
        let selected = ((slots.len() + 1) as f32 * value.min(1.)) as usize;
        if selected > 0 {
            let (target, ratio) = slots[(selected - 1).min(slots.len() - 1)];
            w[target] = ratio;
        }
    };
    for (i, mo) in m.morphs.iter().enumerate() {
        let weight = w[i];
        if weight == 0. {
            continue;
        }
        if mo.kind == 9 {
            flip(i, weight, &mut w)
        } else if mo.kind == 0 {
            for &(index, ratio) in &mo.members {
                if m.morphs[index].kind == 9 {
                    flip(index, weight * ratio, &mut w)
                }
            }
        }
    }
    for &i in &m.morph_order {
        let weight = w[i];
        if weight == 0. || !weight.is_finite() {
            continue;
        }
        for &(index, ratio) in &m.morphs[i].members {
            if m.morphs[index].kind != 9 {
                w[index] += weight * ratio;
            }
        }
    }
    for v in &mut w {
        if !v.is_finite() {
            *v = 0.
        }
    }
    w
}
fn axis_rotation(q: Quat, axis: Option<Vec3>) -> Quat {
    let Some(axis) = axis else { return q };
    let v = axis * axis.dot(q.xyz());
    let projected = Quat::from_xyzw(v.x, v.y, v.z, q.w);
    if projected.length_squared() > 1e-12 {
        projected.normalize()
    } else {
        Quat::IDENTITY
    }
}
fn grant(i: usize, m: &Model, local: &mut [Joint], world: &[Joint]) {
    local[i] = granted(i, m, local, world);
}
fn granted(i: usize, m: &Model, local: &[Joint], world: &[Joint]) -> Joint {
    let b = &m.bones[i];
    let mut out = local[i];
    if let Some(source) = b.grant.filter(|&s| s != i && s < local.len()) {
        let p = if b.local_grant {
            world[source].p - m.bones[source].pos
        } else {
            local[source].p
        };
        let q = if b.local_grant {
            world[source].q
        } else {
            local[source].q
        };
        if b.inherit_position {
            out.p += p * b.ratio;
        }
        if b.inherit_rotation {
            let given = Quat::IDENTITY.slerp(q, b.ratio);
            out.q = if m.pmx {
                given * out.q
            } else {
                out.q * given
            }
            .normalize();
        }
    }
    // A PMX fixed axis constrains the editing gizmo. An imported rotation
    // may point elsewhere and must still reach the mesh and grant targets.
    if !m.pmx {
        out.q = axis_rotation(out.q, b.axis);
    }
    out
}
fn limit(q: Quat, lo: Vec3, hi: Vec3) -> Quat {
    let (z, y, x) = q.to_euler(EulerRot::ZYX);
    let v = Vec3::new(x, y, z).clamp(lo.min(hi), lo.max(hi));
    Quat::from_euler(EulerRot::ZYX, v.z, v.y, v.x)
}
fn solve(
    ik: &crate::model::Ik,
    m: &Model,
    local: &mut [Joint],
    world: &mut [Joint],
    order: &[usize],
    pinned: &[bool],
    budget: &mut usize,
    external: &Bindings,
) {
    if ik.links.is_empty() || ik.angle <= 0. || *budget == 0 {
        return;
    }
    let goal = world[ik.target].p;
    let mut error = goal.distance_squared(world[ik.effector].p);
    if error <= 1e-8 {
        return;
    }
    let mut path = vec![ik.effector];
    while path.len() <= world.len() {
        let Some(p) = m.bones[*path.last().unwrap()].parent else {
            break;
        };
        path.push(p);
    }
    'steps: for step in 0..ik.iterations.min(64) {
        for (k, &j) in ik.links.iter().enumerate() {
            if *budget == 0 {
                break 'steps;
            }
            *budget -= 1;
            if j == ik.target || j == ik.effector || pinned.get(j) == Some(&true) {
                continue;
            }
            let Some(position) = path.iter().position(|&i| i == j) else {
                continue;
            };
            let joint = world[j];
            let inv = joint.q.conjugate();
            let from = inv * (world[ik.effector].p - joint.p);
            let to = inv * (goal - joint.p);
            let Some(v) = from.try_normalize() else {
                continue;
            };
            let Some(u) = to.try_normalize() else {
                continue;
            };
            let limits = ik.limits.get(k).copied().flatten();
            let dot = v.dot(u);
            let mut axis = v.cross(u);
            // PMD stores a control weight, not PMX's radian limit. The
            // effector end of a PMD chain has the smallest angular step.
            let limit_angle = if m.pmx { ik.angle } else { ik.angle * 4. * (k + 1) as f32 };
            let mut angle = axis.length().atan2(dot).min(limit_angle);
            if axis.length_squared() < 1e-12 {
                if let Some((lo, hi)) = limits
                    && step == 0
                    && lo.x != hi.x
                    && lo.y == hi.y
                    && lo.z == hi.z
                    && to.length_squared() < from.length_squared()
                {
                    axis = if hi.x <= 0. { Vec3::NEG_X } else { Vec3::X };
                    angle = limit_angle.min(0.05)
                } else if dot < 0. {
                    axis = v.cross(if v.x.abs() < v.y.abs() {
                        Vec3::X
                    } else {
                        Vec3::Y
                    });
                } else {
                    continue;
                }
            }
            if angle < 1e-6 {
                continue;
            }
            let Some(axis) = axis.try_normalize() else {
                continue;
            };
            let mut q = (local[j].q * Quat::from_axis_angle(axis, angle)).normalize();
            if let Some((lower, upper)) = limits {
                q = limit(q, lower, upper);
            }
            local[j].q = if m.pmx { q } else { axis_rotation(q, m.bones[j].axis) };
            for &id in path[..=position].iter().rev() {
                if pinned.get(id) != Some(&true) {
                    update(id, m, local, world, external)
                }
            }
            if world[ik.effector].p.distance_squared(goal) <= 1e-8 {
                break 'steps;
            }
        }
        let next = world[ik.effector].p.distance_squared(goal);
        if (next - error).abs() < 1e-10 {
            break;
        }
        error = next;
    }
    for &i in order {
        if pinned.get(i) != Some(&true) {
            update(i, m, local, world, external)
        }
    }
}
fn deform(
    a: &Actor,
    frame: f32,
    steps: &[usize],
    local: &mut [Joint],
    world: &mut [Joint],
    order: &[usize],
    pinned: &[bool],
    external: &Bindings,
    budget: &mut usize,
) {
    if steps.is_empty() {
        return;
    }
    let m = &a.model;
    let switches = &a.motion.switches;
    let active = switches.partition_point(|k| k.frame as f32 <= frame);
    // The initial hierarchy (or the physics pass) has already composed the
    // world pose. Only grants can make it stale; solve propagates IK itself.
    let mut propagate = !pinned.is_empty();
    for &i in steps {
        let b = &m.bones[i];
        if m.pmx {
            // A simulated or baked bone owns its world transform, but later
            // ordinary grants still inherit its authored local channels.
            if b.grant.is_some() {
                grant(i, m, local, world);
                propagate = true;
            }
            if propagate && pinned.get(i) != Some(&true) {
                update(i, m, local, world, external);
            }
        }
        if let Some(k) = b.ik
            && *budget > 0
            && switches[..active]
                .iter()
                .rev()
                .find_map(|s| s.ik.get(&b.name))
                != Some(&false)
        {
            solve(
                &m.iks[k],
                m,
                local,
                world,
                order,
                pinned,
                budget,
                external,
            );
        }
    }
    if propagate {
        for &i in order {
            if pinned.get(i) != Some(&true) {
                update(i, m, local, world, external)
            }
        }
    }
}

// Keep authored local channels apart from physics-owned world transforms.
// PMX post-physics grants can read either one, according to their flags.
#[derive(Default)]
pub(crate) struct Skeleton {
    external: Bindings,
    // Resolve group / flip morphs once for the bones, mesh and body impulses.
    pub(crate) resolved_weights: Option<Vec<f32>>,
    world: Vec<Joint>,
    local: Vec<Joint>,
    pinned: Vec<bool>,
    post_start: usize,
    ik_budget: usize,
}
impl std::ops::Deref for Skeleton {
    type Target = [Joint];
    fn deref(&self) -> &[Joint] {
        &self.world
    }
}
impl Skeleton {
    /// Reconstruct the editable transform from a displayed body. The
    /// external transform is applied last, so it must be removed first.
    pub(crate) fn local_pose(&self, i: usize, a: &Actor, frame: f32, morphs: &[f32]) -> Option<Joint> {
        let m = &a.model;
        let bone = m.bones.get(i)?;
        let mut pose = *self.world.get(i)?;
        let binding = self.external.get(i).copied().flatten();
        if let Some(binding) = binding {
            pose = binding.transform.inverse().then(pose);
        }
        if !binding.is_some_and(|b| b.world_space) {
            if let Some(parent) = bone.parent.filter(|&k| k < self.world.len()) {
                pose = self.world[parent].inverse().then(pose);
                pose.p -= bone.pos - m.bones[parent].pos;
            } else {
                pose.p -= bone.pos;
            }
        }
        // Grant sources may have moved since the grant was applied. Recover
        // the transform actually applied from the pre-simulation local pose.
        // PMX composes grant * input * morph. PMD puts the grant last.
        let (p, q) = a.motion.bones.get(&bone.name).map_or((Vec3::ZERO, Quat::IDENTITY), |keys| {
            parenting::bone_sample(a, i, keys, frame)
        });
        let (p, q) = a.motion.corrected_bone(&bone.name, frame, p, q);
        let authored = self.local[i];
        let mut morph = Quat::IDENTITY;
        for (mo, &w) in m.morphs.iter().zip(morphs) {
            if w == 0. { continue; }
            for &(index, _, rotation) in &mo.bone_offsets {
                if index == i {
                    morph = (morph * Quat::IDENTITY.slerp(rotation, w)).normalize();
                }
            }
        }
        pose.p -= authored.p - p;
        pose.q = if m.pmx {
            let received = authored.q * (q * morph).conjugate();
            received.conjugate() * pose.q * morph.conjugate()
        } else {
            pose.q * authored.q.conjugate() * q
        }.normalize();
        Some(pose)
    }
    /// Orientation of the space used by the editable key, including a moving
    /// external parent. A ground link replaces the ordinary parent entirely.
    pub(crate) fn key_space_rotation(&self, i: usize, m: &Model) -> Quat {
        let parent = m.bones[i].parent.and_then(|p| self.world.get(p))
            .map_or(Quat::IDENTITY, |p| p.q);
        match self.external.get(i).copied().flatten() {
            Some(b) if b.world_space => b.transform.q,
            Some(b) => (b.transform.q * parent).normalize(),
            None => parent,
        }
    }
    pub(crate) fn turn_branch(&mut self, model: &Model, root: usize, delta: Quat, affected: &mut [bool]) {
        let pivot = self.world[root].p;
        // The hierarchy is parent-first. Carry already evaluated descendants,
        // including hair, through the same rotation without rerunning physics.
        for &id in &model.hierarchy {
            affected[id] = id == root || (model.bones[id].parent.is_some_and(|p| affected[p])
                && self.external.get(id).is_none_or(Option::is_none));
            if affected[id] {
                let joint = &mut self.world[id];
                joint.p = pivot + delta * (joint.p - pivot);
                joint.q = (delta * joint.q).normalize();
            }
        }
    }
    pub(crate) fn refresh(&mut self, i: usize, m: &Model) {
        update(i, m, &self.local, &mut self.world, &self.external);
    }
    pub(crate) fn pin(&mut self, i: usize, world: Joint) {
        self.world[i] = world;
        if let Some(flag) = self.pinned.get_mut(i) {
            *flag = true
        }
    }
}
pub(crate) fn skeleton(a: &Actor, frame: f32, external: Bindings) -> Skeleton {
    skeleton_with_pose(a, frame, external, &[])
}
fn skeleton_with_pose(a: &Actor, frame: f32, external: Bindings, overrides: &[Option<Joint>]) -> Skeleton {
    let m = &a.model;
    if m.bones.is_empty() {
        return Skeleton::default();
    }
    let mut local: Vec<_> = m
        .bones
        .iter()
        .enumerate()
        .map(|(i, b)| {
            if let Some(&Some(joint)) = overrides.get(i) {
                return joint;
            }
            let (p, q) = a
                .motion
                .bones
                .get(&b.name)
                .map_or((Vec3::ZERO, Quat::IDENTITY), |keys| {
                    parenting::bone_sample(a, i, keys, frame)
                });
            let (p, q) = a.motion.corrected_bone(&b.name, frame, p, q);
            Joint { p, q }
        })
        .collect();
    let resolved_weights = (m.has_bone_morphs || (!m.impulses.is_empty() && frame.fract() == 0.))
        .then(|| morph_weights(a, frame));
    if m.has_bone_morphs && let Some(weights) = &resolved_weights {
        for (mo, &w) in m.morphs.iter().zip(weights) {
            if w == 0. {
                continue;
            }
            for &(i, p, q) in &mo.bone_offsets {
                local[i].p += p * w;
                local[i].q = (local[i].q * Quat::IDENTITY.slerp(q, w)).normalize();
            }
        }
    }
    let n = local.len();
    let fallback;
    let order = if m.hierarchy.len() == n {
        &m.hierarchy
    } else {
        fallback = (0..n).collect::<Vec<_>>();
        &fallback
    };
    let mut world = vec![Joint::default(); n];
    for &i in order {
        if !m.pmx {
            grant(i, m, &mut local, &world)
        }
        update(i, m, &local, &mut world, &external);
    }
    // Model loading sorts PMX steps by before/after physics, layer, then
    // file index. Both phases share the same bounded IK work per frame.
    let post_start = if m.pmx {
        m.deform_order.partition_point(|&i| !m.bones[i].after_physics)
    } else {
        m.deform_order.len()
    };
    let mut ik_budget = (800000 / n).clamp(48, 4096);
    deform(
        a,
        frame,
        &m.deform_order[..post_start],
        &mut local,
        &mut world,
        order,
        &[],
        &external,
        &mut ik_budget,
    );
    let pinned = if post_start < m.deform_order.len() {
        vec![false; n]
    } else {
        vec![]
    };
    Skeleton {
        external,
        resolved_weights,
        local,
        world,
        pinned,
        post_start,
        ik_budget,
    }
}
pub fn pose(s: &Scene, frame: f32) -> Vec<Pose> {
    skin(s, frame, walk(s, frame, |_, _, _| {}))
}
/// Apply a temporary pose at the same point as authored local keys, before
/// bone morphs, external parents, grants, IK and skinning.
pub(crate) fn preview_pose(s: &Scene, frame: f32, actor: usize, joints: &[Option<Joint>]) -> Vec<Pose> {
    let rig = sample_rigs(s, frame, None, Some((actor, joints)), |_, _, _| {});
    skin(s, frame, rig)
}
/// The isolated audition draws one mesh, but external parents and the
/// output camera still need every actor's joints at their original indices.
pub(crate) fn audition_pose(s: &Scene, frame: f32, actor: usize) -> Vec<Pose> {
    skin_meshes(s, frame, walk(s, frame, |_, _, _| {}), Some(actor), &mut [], &[])
}
pub(crate) fn walk(
    s: &Scene,
    frame: f32,
    simulate: impl Fn(usize, &Actor, &mut Skeleton) + Sync,
) -> Vec<Skeleton> {
    sample_rigs(s, frame, None, None, simulate)
}

// A paused pose, audition or bake is read-only. Unit states let these use
// the same actor scheduler without allocating per-actor solver storage.
pub(crate) fn sample_rigs(
    s: &Scene,
    frame: f32,
    targets: Option<&[usize]>,
    preview: Option<(usize, &[Option<Joint>])>,
    sample: impl Fn(usize, &Actor, &mut Skeleton) + Sync,
) -> Vec<Skeleton> {
    evaluate_actors(s, frame, targets, preview, &mut vec![(); s.actors.len()], None,
        |i, a, rig, _, _| sample(i, a, rig))
}

// For callers with a stateful visitor that requires dependency order.
pub(crate) fn walk_subset(
    s: &Scene,
    frame: f32,
    targets: Option<&[usize]>,
    simulate: impl FnMut(usize, &Actor, &mut Skeleton),
) -> Vec<Skeleton> {
    walk_with_pose(s, frame, targets, None, simulate)
}
fn walk_with_pose(
    s: &Scene,
    frame: f32,
    targets: Option<&[usize]>,
    preview: Option<(usize, &[Option<Joint>])>,
    simulate: impl FnMut(usize, &Actor, &mut Skeleton),
) -> Vec<Skeleton> {
    walk_with_plan(s, frame, targets, preview, parenting::Plan::new(s, frame, None), simulate)
}

pub(crate) fn walk_with_plan(
    s: &Scene,
    frame: f32,
    targets: Option<&[usize]>,
    preview: Option<(usize, &[Option<Joint>])>,
    plan: parenting::Plan<'_>,
    mut simulate: impl FnMut(usize, &Actor, &mut Skeleton),
) -> Vec<Skeleton> {
    let needed = targets.map(|actors| plan.dependencies(actors));
    let mut rig: Vec<_> = (0..s.actors.len()).map(|_| Skeleton::default()).collect();
    for &i in &plan.order {
        if needed.as_ref().is_some_and(|active| !active[i]) {
            continue;
        }
        let a = &s.actors[i];
        let bindings = plan.bindings(i, a, &rig);
        let mut skel = match preview {
            Some((actor, joints)) if actor == i => skeleton_with_pose(a, frame, bindings, joints),
            _ => skeleton(a, frame, bindings),
        };
        simulate(i, a, &mut skel);
        finish_skeleton(a, frame, &mut skel);
        rig[i] = skel;
    }
    rig
}

fn finish_skeleton(a: &Actor, frame: f32, skel: &mut Skeleton) {
    if !skel.pinned.is_empty() {
        deform(
            a,
            frame,
            &a.model.deform_order[skel.post_start..],
            &mut skel.local,
            &mut skel.world,
            &a.model.hierarchy,
            &skel.pinned,
            &skel.external,
            &mut skel.ik_budget,
        );
    }
}

// Keep frame jobs separate from the global image codec pool. Dispatching a
// short pose to all 32 logical cores was slower than using one worker per
// character in the nine-model playback benchmark, particularly at the tail.
// Never rebuild a pool on a tab switch or create a thread per frame.
pub(crate) fn frame_pool() -> Option<&'static rayon::ThreadPool> {
    static POOL: std::sync::OnceLock<Option<rayon::ThreadPool>> = std::sync::OnceLock::new();
    POOL.get_or_init(|| {
        let threads = std::thread::available_parallelism().ok()?.get().min(9);
        if threads < 2 {
            return None;
        }
        rayon::ThreadPoolBuilder::new()
            .thread_name(|n| format!("m3we-frame-{n}"))
            .num_threads(threads)
            .build()
            .ok()
    }).as_ref()
}

pub(crate) fn parallel_meshes(s: &Scene) -> bool {
    s.actors.iter()
        .filter(|a| a.accessory.is_empty() && a.model.vertices.len() >= 2048)
        .nth(1).is_some()
}

/// Enter the pool once for a multi-character pose. Both the skeleton and
/// vertex passes can then use the current worker without a second handoff
/// to the caller. A single model still uses its existing per-vertex path.
pub(crate) fn evaluate_frame<T: Send>(s: &Scene, job: impl FnOnce() -> T + Send) -> T {
    if parallel_meshes(s) && let Some(pool) = frame_pool() {
        pool.install(job)
    } else {
        job()
    }
}

/// Solver state belongs to one actor. A frame with external bindings must
/// still visit parents in order, including a parent outside the target list.
/// Check the bindings anew on every tick because they are keyframed.
pub(crate) fn walk_solvers<T: Send>(
    s: &Scene,
    frame: f32,
    targets: Option<&[usize]>,
    states: &mut [T],
    overlay: Option<&mut [Vec<Joint>]>,
    simulate: impl Fn(usize, &Actor, &mut Skeleton, &mut T, Option<&mut Vec<Joint>>) + Sync,
) -> Vec<Skeleton> {
    evaluate_actors(s, frame, targets, None, states, overlay, simulate)
}

fn evaluate_actors<T: Send>(
    s: &Scene,
    frame: f32,
    targets: Option<&[usize]>,
    preview: Option<(usize, &[Option<Joint>])>,
    states: &mut [T],
    mut overlay: Option<&mut [Vec<Joint>]>,
    simulate: impl Fn(usize, &Actor, &mut Skeleton, &mut T, Option<&mut Vec<Joint>>) + Sync,
) -> Vec<Skeleton> {
    debug_assert_eq!(states.len(), s.actors.len());
    // Both the camera dependency list and the simulation list are sorted.
    debug_assert!(targets.is_none_or(|ids| ids.windows(2).all(|p| p[0] < p[1])));
    let active = |i| targets.is_none_or(|ids| ids.binary_search(&i).is_ok());
    let independent = s.actors.iter().enumerate().filter(|(i, a)| {
        (a.model.bodies.len() >= 8 || a.model.bones.len() >= 32) && active(*i)
    }).nth(1).is_some()
        && !s.actors.iter().any(|a| parenting::links(a, frame).is_some_and(|p| !p.is_empty()));
    let Some(pool) = independent.then(frame_pool).flatten() else {
        return walk_with_pose(s, frame, targets, preview, |i, a, rig| {
            simulate(i, a, rig, &mut states[i], overlay.as_deref_mut().map(|rows| &mut rows[i]));
        });
    };
    // The indexed iterator collects at actor indices even when a shorter
    // simulation finishes first. Leave the per-actor integration order intact.
    let evaluate = |i: usize, state: &mut T, row: Option<&mut Vec<Joint>>| {
        if !active(i) {
            return Skeleton::default();
        }
        let a = &s.actors[i];
        let overrides = preview.filter(|(actor, _)| *actor == i).map_or(&[][..], |(_, p)| p);
        let mut rig = skeleton_with_pose(a, frame, Vec::new(), overrides);
        simulate(i, a, &mut rig, state, row);
        finish_skeleton(a, frame, &mut rig);
        rig
    };
    pool.install(|| match overlay {
        Some(rows) => states.par_iter_mut().zip_eq(rows.par_iter_mut()).enumerate()
            .map(|(i, (state, row))| evaluate(i, state, Some(row))).collect(),
        None => states.par_iter_mut().enumerate()
            .map(|(i, state)| evaluate(i, state, None)).collect(),
    })
}

pub(crate) fn skin(s: &Scene, frame: f32, rig: Vec<Skeleton>) -> Vec<Pose> {
    skin_meshes(s, frame, rig, None, &mut [], &[])
}

#[derive(Debug)]
struct MeshStorage {
    placement: Option<(Vec3, Quat, f32)>,
    positions: Vec<Vec3>,
    normals: Vec<Vec3>,
}

/// Rigid .x buffers retain their geometry at a matching placement. For skinned
/// characters only the allocations survive, never the evaluated vertices.
/// The editor changes revision when replacing, removing or reordering actors.
#[derive(Debug, Default)]
pub(crate) struct PlaybackMeshes {
    version: u64,
    slots: Vec<Option<MeshStorage>>,
}

impl PlaybackMeshes {
    pub(crate) fn recycle(&mut self, version: u64, poses: &mut [Pose]) {
        self.version = version;
        self.slots.resize_with(poses.len(), || None);
        // Do not retain an unbounded extra copy of a heavy project's vertex
        // arrays when its tab is inactive. Existing rigid reuse is unchanged.
        let mut remaining = (16usize << 20) / size_of::<Vec3>();
        for (slot, pose) in self.slots.iter_mut().zip(poses) {
            if pose.x_transform.is_none() {
                let count = pose.positions.capacity() + pose.normals.capacity();
                if count == 0 || count > remaining {
                    *slot = None;
                    continue;
                }
                remaining -= count;
            }
            *slot = Some(MeshStorage {
                placement: pose.x_transform,
                positions: std::mem::take(&mut pose.positions),
                normals: std::mem::take(&mut pose.normals),
            });
        }
    }

    pub(crate) fn skin(&mut self, s: &Scene, frame: f32, rig: Vec<Skeleton>, version: u64) -> Vec<Pose> {
        self.skin_preview(s,frame,rig,version,&[])
    }
    pub(crate) fn skin_preview(&mut self, s:&Scene, frame:f32, rig:Vec<Skeleton>, version:u64, gpu:&[bool])->Vec<Pose>{
        if self.version != version || self.slots.len() != s.actors.len() {
            self.slots.clear();
        }
        skin_meshes(s, frame, rig, None, &mut self.slots, gpu)
    }
}

fn skin_meshes(
    s: &Scene,
    frame: f32,
    mut rig: Vec<Skeleton>,
    isolated: Option<usize>,
    previous: &mut [Option<MeshStorage>],
    gpu: &[bool],
) -> Vec<Pose> {
    crate::gaze::apply(s, frame, &mut rig);
    let skin_actor = |i: usize, previous: Option<MeshStorage>| {
        let a = &s.actors[i];
        let m = &a.model;
        let skip_mesh = isolated.is_some_and(|actor| i != actor);
        let deferred = !skip_mesh && gpu.get(i).copied().unwrap_or(false);
        let v = if skip_mesh || deferred { &[][..] } else { m.vertices.as_slice() };
        let mut out = Pose {
            x_transform: None,
            gpu_weights: deferred.then(Vec::new),
            positions: Vec::new(),
            normals: Vec::new(),
            joints: rig[i].iter().map(|j| j.p).collect(),
            orientations: rig[i].iter().map(|j| j.q).collect(),
            materials: vec![],
            uvs: vec![],
            extra_uvs: vec![],
            uv_channels: vec![],
            opacity: 1.,
            cast: true,
        };
        let hide_all = skip_mesh || a.motion.hidden_all;
        let accessory = &a.accessory;
        if let Some((a, b, t)) = between(accessory, frame, |k| k.frame) {
            out.cast = a.shadow;
            let parent_joint = |slot: Option<(usize, usize)>| {
                slot.and_then(|(i, j)| rig.get(i)?.get(j).copied()).unwrap_or_default()
            };
            let parent = parent_joint(a.parent);
            let (local, rotation, r) = accessory_motion(a, b, t);
            let mut transform = Joint {
                p: parent.p + parent.q * local,
                q: parent.q * accessory_rotation(a.rotation, rotation, r),
            };
            // The outgoing placement avoids inverting and recomposing an
            // equivalent transform. Only snap on the exact cut frame, and
            // only while the parents and any subsequent edits still agree.
            if let Some((pos, angles)) = a.incoming
                && frame == a.frame as f32
                && let Some(i) = accessory.partition_point(|k| k.frame < a.frame).checked_sub(1)
                && accessory[i].parent != a.parent
            {
                let prior = parent_joint(accessory[i].parent);
                let at_cut = Joint { p: prior.p + prior.q * pos, q: prior.q * rotate(angles) };
                if transform.same_placement(at_cut) {
                    transform = at_cut;
                }
            }
            let Joint { p, q } = transform;
            if out.joints.is_empty() {
                out.joints.push(p)
            }
            if out.orientations.is_empty() {
                out.orientations.push(q);
            }
            let scale = 10. * (a.scale + (b.scale - a.scale) * t);
            out.x_transform = Some((p, q, scale));
            out.opacity = if hide_all || a.hidden {
                0.
            } else {
                a.opacity + (b.opacity - a.opacity) * t
            };
            if let Some(last) = previous {
                out.positions = last.positions;
                out.normals = last.normals;
                if last.placement == Some((p, q, scale))
                    && out.positions.len() == v.len() && out.normals.len() == v.len()
                {
                    return out;
                }
                out.positions.clear();
                out.normals.clear();
            }
            out.positions.reserve_exact(v.len());
            out.normals.reserve_exact(v.len());
            // X accessories use one rigid transform. Write the final
            // position and normal together instead of copying both
            // arrays to scratch space before applying that transform.
            for item in v {
                out.positions.push(p + q * (item.pos * scale));
                out.normals.push(q * item.normal);
            }
            return out;
        }
        if let Some(last) = previous {
            out.positions = last.positions;
            out.normals = last.normals;
            out.positions.clear();
            out.normals.clear();
        }
        out.positions.reserve_exact(v.len());
        out.normals.reserve_exact(v.len());
        if hide_all || a.motion
            .switches
            .iter()
            .rev()
            .find(|k| !k.parent_only && k.frame as f32 <= frame)
            .is_some_and(|k| !k.visible)
        {
            out.opacity = 0.;
            for item in v {
                out.positions.push(item.pos);
                out.normals.push(item.normal);
            }
            return out;
        }
        let sampled;
        let weights = if let Some(weights) = &rig[i].resolved_weights {
            weights
        } else {
            sampled = morph_weights(a, frame);
            &sampled
        };
        if deferred {
            out.gpu_weights = Some(weights.clone());
        }
        for (mo, &weight) in m.morphs.iter().zip(weights) {
            if weight.abs() < 1e-6 {
                continue;
            }
            if !deferred {
                if !mo.offsets.is_empty() && out.positions.is_empty() {
                    out.positions.extend(v.iter().map(|item| item.pos));
                }
                for &(idx, d) in &mo.offsets {
                    if let Some(p) = out.positions.get_mut(idx) {
                        *p += d * weight;
                    }
                }
                if mo.kind == 3 && !mo.uvs.is_empty() {
                    if out.uvs.is_empty() {
                        out.uvs = m.vertices.iter().map(|v| v.uv).collect()
                    }
                    for &(index, uv) in &mo.uvs {
                        out.uvs[index] += uv.truncate().truncate() * weight;
                    }
                }
                if (4..=7).contains(&mo.kind) && !mo.uvs.is_empty() {
                    if out.uv_channels.is_empty() {
                        out.uv_channels = if m.extra_uvs.is_empty() {
                            vec![[glam::Vec4::ZERO; 4]; m.vertices.len()]
                        } else {
                            m.extra_uvs.clone()
                        };
                    }
                    for &(index, uv) in &mo.uvs {
                        out.uv_channels[index][mo.kind as usize - 4] += uv * weight;
                    }
                }
            }
            if !mo.materials.is_empty() && out.materials.is_empty() {
                out.materials = m.materials.clone();
            }
        }
        if !out.uv_channels.is_empty() {
            out.extra_uvs = out
                .uv_channels
                .iter()
                .map(|row| row[0].truncate().truncate())
                .collect()
        }
        if !out.materials.is_empty() {
            for add in [false, true] {
                for (mo, &weight) in m.morphs.iter().zip(weights) {
                    if weight == 0. {
                        continue;
                    }
                    for delta in mo.materials.iter().filter(|d| d.add == add) {
                        if let Some(index) = delta.target {
                            apply_material(&mut out.materials[index], delta, weight);
                        } else {
                            for mat in &mut out.materials {
                                apply_material(mat, delta, weight)
                            }
                        }
                    }
                }
            }
        }
        if deferred { return out; }
        // Only active vertex morphs require random access to the bind
        // positions. The other paths can stream final values directly.
        let morphed = !out.positions.is_empty();
        let palette = SkinPalette::new(m, &rig[i]);
        // A dense PMX can dominate a frame even when it is the only actor.
        // Apply all morphs in order first. Each vertex then has independent
        // inputs and writes to the same index in both output arrays.
        if v.len() >= 16 * 1024 && let Some(pool) = frame_pool() {
            out.positions.resize(v.len(), Vec3::ZERO);
            out.normals.resize(v.len(), Vec3::ZERO);
            pool.install(|| {
                v.par_iter()
                    .zip_eq(&mut out.positions)
                    .zip_eq(&mut out.normals)
                    .with_min_len(1024)
                    .for_each(|((item, pos), normal)| {
                        let source = if morphed { *pos } else { item.pos };
                        (*pos, *normal) = palette.transform(item, source);
                    });
            });
            return out;
        }
        for (j, item) in v.iter().enumerate() {
            let source = if morphed { out.positions[j] } else { item.pos };
            let (pos, normal) = palette.transform(item, source);
            if morphed {
                out.positions[j] = pos;
            } else {
                out.positions.push(pos);
            }
            out.normals.push(normal);
        }
        out
    };
    let actors = 0..s.actors.len();
    // Rigid props usually take only a transform check. Do not dispatch a
    // stage full of those to the pool for a single character or audition.
    let parallel = isolated.is_none() && parallel_meshes(s);
    let Some(pool) = parallel.then(frame_pool).flatten() else {
        return actors.map(|i| skin_actor(i, previous.get_mut(i).and_then(Option::take))).collect();
    };
    pool.install(|| if previous.len() == s.actors.len() {
        previous.par_iter_mut().enumerate().map(|(i, p)| skin_actor(i, p.take())).collect()
    } else {
        actors.into_par_iter().map(|i| skin_actor(i, None)).collect()
    })
}
fn apply_material(mat: &mut crate::model::Material, d: &crate::model::MaterialDelta, w: f32) {
    use glam::Vec4;
    let f = |a: f32, b: f32| {
        if d.add {
            a + b * w
        } else {
            a * (1. + (b - 1.) * w)
        }
    };
    let v = |a: Vec3, b: Vec3| {
        if d.add {
            a + b * w
        } else {
            a * Vec3::ONE.lerp(b, w)
        }
    };
    let color = |a: Vec4, b: Vec4| {
        if d.add {
            a + b * w
        } else {
            a * Vec4::ONE.lerp(b, w)
        }
    };
    mat.diffuse = color(mat.diffuse, d.diffuse);
    mat.specular = v(mat.specular, d.specular);
    mat.ambient = v(mat.ambient, d.ambient);
    mat.power = f(mat.power, d.power);
    mat.edge_color = color(mat.edge_color, d.edge_color);
    mat.edge_size = f(mat.edge_size, d.edge_size);
    if d.add {
        mat.tint_add += d.tint * w;
        mat.sphere_tint_add += d.sphere_tint * w;
        mat.toon_tint_add += d.toon_tint * w;
    } else {
        mat.tint = color(mat.tint, d.tint);
        mat.sphere_tint = color(mat.sphere_tint, d.sphere_tint);
        mat.toon_tint = color(mat.toon_tint, d.toon_tint);
    }
}
// A vertex may share its four bone transforms with thousands of neighbours.
// Build bind-to-world matrices once per pose. Only QDEF needs dual parts.
struct SkinPalette<'a> {
    joints: &'a [Joint],
    transforms: Vec<(glam::Mat3, Vec3)>,
    dual: std::sync::OnceLock<Vec<Quat>>,
}

impl<'a> SkinPalette<'a> {
    fn new(m: &Model, joints: &'a [Joint]) -> Self {
        let transforms = joints.iter().zip(&m.bones).map(|(j, bone)| {
            let basis = glam::Mat3::from_quat(j.q);
            (basis, j.p - basis * bone.pos)
        }).collect();
        Self { joints, transforms, dual: Default::default() }
    }

    fn dual_parts(&self) -> &[Quat] {
        self.dual.get_or_init(|| self.transforms.iter().zip(self.joints)
            .map(|((_, t), joint)| Quat::from_xyzw(t.x, t.y, t.z, 0.) * joint.q)
            .collect())
    }

    #[inline]
    fn transform(&self, item: &crate::model::Vertex, rest: Vec3) -> (Vec3, Vec3) {
        match item.skin {
            crate::model::Skin::Linear => self.linear(item, rest),
            _ => special_skin(self, item, rest).unwrap_or_else(|| self.linear(item, rest)),
        }
    }

    #[inline]
    fn linear(&self, v: &crate::model::Vertex, rest: Vec3) -> (Vec3, Vec3) {
        let rigid = match v.weights {
            [1., 0., 0., 0.] => Some(v.bones[0]),
            [0., 1., 0., 0.] => Some(v.bones[1]),
            _ => None,
        };
        if let Some((basis, shift)) = rigid.and_then(|i| self.transforms.get(i)) {
            return (basis * rest + *shift, skin_normal(basis * v.normal, v.normal));
        }
        // PMD and PMX BDEF2 store complementary weights. Preserve the
        // exact accumulation order, including signed zero, and fall back
        // for missing bones, non-normalized weights and four-way blends.
        if let [a, b, 0., 0.] = v.weights
            && a > 0. && b > 0. && a + b == 1.
            && let Some((left, t0)) = self.transforms.get(v.bones[0])
            && let Some((right, t1)) = self.transforms.get(v.bones[1])
        {
            let pos = Vec3::ZERO + (*left * rest + *t0) * a + (*right * rest + *t1) * b;
            let normal = Vec3::ZERO + (*left * v.normal) * a + (*right * v.normal) * b;
            return (pos, skin_normal(normal, v.normal));
        }
        let mut p = Vec3::ZERO;
        let mut n = Vec3::ZERO;
        let mut total = 0.;
        for (&index, &w) in v.bones.iter().zip(&v.weights) {
            if w <= 0. || !w.is_finite() {
                continue;
            }
            let Some((basis, shift)) = self.transforms.get(index) else { continue };
            p += (basis * rest + *shift) * w;
            n += (basis * v.normal) * w;
            total += w;
        }
        (if total > 1e-6 { p / total } else { rest }, skin_normal(n, v.normal))
    }
}

#[inline]
fn skin_normal(n: Vec3, source: Vec3) -> Vec3 {
    let length = n.length_squared();
    if length > 1e-12 && length.is_finite() { n / length.sqrt() } else { source }
}

fn special_skin(
    palette: &SkinPalette<'_>,
    v: &crate::model::Vertex,
    rest: Vec3,
) -> Option<(Vec3, Vec3)> {
    let rig = palette.joints;
    let (p, q) = match v.skin {
        crate::model::Skin::Linear => return None,
        crate::model::Skin::Sdef { center, half } => {
            let t = v.weights[1];
            if t <= 0. || t >= 1. {
                return None;
            }
            let (a, b) = (v.bones[0], v.bones[1]);
            let first = rig.get(a)?;
            let second = rig.get(b)?;
            let q = first.q.slerp(second.q, t).normalize();
            let (mat_a, offset_a) = palette.transforms.get(a)?;
            let (mat_b, offset_b) = palette.transforms.get(b)?;
            let from = mat_a * (center + t * half) + *offset_a;
            let to = mat_b * (center - (1. - t) * half) + *offset_b;
            (from.lerp(to, t) + q * (rest - center), q)
        }
        crate::model::Skin::Qdef => {
            let parts = palette.dual_parts();
            let mut real = Quat::from_xyzw(0., 0., 0., 0.);
            let mut dual = real;
            let mut reference = None;
            for (&i, &weight) in v.bones.iter().zip(&v.weights) {
                if weight <= 0. {
                    continue;
                }
                let j = rig.get(i)?;
                let first = *reference.get_or_insert(j.q);
                let signed = if j.q.dot(first) < 0. { -weight } else { weight };
                real = real + j.q * signed;
                dual = dual + *parts.get(i)? * signed;
            }
            let n = real.length_squared();
            if n < 1e-12 || !n.is_finite() {
                return None;
            }
            let q = real.normalize();
            let translation = dual * real.conjugate();
            (
                q * rest + Vec3::new(translation.x, translation.y, translation.z) / n,
                q,
            )
        }
    };
    if !p.is_finite() {
        return None;
    }
    Some((p, skin_normal(q * v.normal, v.normal)))
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Bone, Material, MaterialDelta, Morph, Skin, Vertex};
    use glam::{Vec2, Vec4};

    #[test]
    #[ignore = "set M3WE_TEST_SCENE to a local multi-model scene"]
    fn paused_pose_cost_and_order() -> anyhow::Result<()> {
        use std::time::{Duration, Instant};
        let path = std::env::var_os("M3WE_TEST_SCENE").unwrap();
        let s = crate::project::read(path.as_ref())?;
        let change = [Some(Joint { p: Vec3::Y, q: Quat::IDENTITY })];
        let _ = frame_pool();
        for preview in [None, Some((0, change.as_slice()))] {
            let mut serial = Duration::ZERO;
            let mut parallel = Duration::ZERO;
            for f in 0..120 {
                let begin = Instant::now();
                let reference = walk_with_pose(&s, f as f32, None, preview, |_, _, _| {});
                serial += begin.elapsed();
                let begin = Instant::now();
                let rigs = sample_rigs(&s, f as f32, None, preview, |_, _, _| {});
                parallel += begin.elapsed();
                assert_eq!(reference.len(), rigs.len());
                for (a, b) in reference.iter().zip(&rigs) {
                    assert_eq!(a.world, b.world);
                    assert_eq!(a.local, b.local);
                    assert_eq!(a.resolved_weights, b.resolved_weights);
                }
            }
            println!("pose override {}, serial {:?}, parallel {:?}",
                preview.is_some(), serial / 120, parallel / 120);
        }
        Ok(())
    }

    #[test]
    fn playback_reuses_x_vertices_but_resamples_placement_and_opacity() {
        let mut s = blank();
        let first = AccessoryKey { opacity: 1., scale: 1., ..Default::default() };
        s.actors.push(Actor {
            model: Model {
                vertices: vec![Vertex { pos: Vec3::X, normal: Vec3::Z, ..Default::default() }],
                ..Default::default()
            },
            accessory: vec![
                first.clone(),
                AccessoryKey { frame: 5, opacity: 0.25, ..first.clone() },
                AccessoryKey { frame: 10, scale: 2., pos: Vec3::Y, ..first },
            ],
            motion: Motion::default(),
        });
        let mut cache = crate::physics::Cache::default();
        let options = crate::physics::Options::default();
        let mut poses = cache.pose(&s, 0., 1, &options, true, false);
        let buffers = (poses[0].positions.as_ptr(), poses[0].normals.as_ptr());
        for (frame, playing) in [(5., true), (7.5, true), (10., false), (9., false), (5., false), (10., true)] {
            cache.playback_meshes.recycle(1, &mut poses);
            assert!(poses[0].positions.is_empty());
            poses = cache.pose(&s, frame, 1, &options, playing, false);
            let expected = pose(&s, frame);
            let p = &poses[0];
            assert_eq!(buffers, (p.positions.as_ptr(), p.normals.as_ptr()));
            assert_eq!(p.opacity, expected[0].opacity);
            assert_eq!(p.positions, expected[0].positions);
            assert_eq!(p.normals, expected[0].normals);
        }
        cache.playback_meshes.recycle(1, &mut poses);
        s.actors[0].model.vertices[0].pos = Vec3::Z;
        let replaced = cache.pose(&s, 10., 2, &options, true, false);
        assert_eq!(replaced[0].positions[0], Vec3::Y + Vec3::Z * 20.);
    }

    #[test]
    #[ignore = "requires M3WE_TEST_SCENE with X accessories"]
    fn scrub_rigid_scene_in_both_directions() -> anyhow::Result<()> {
        let path = std::path::PathBuf::from(std::env::var_os("M3WE_TEST_SCENE").unwrap());
        let (s, settings) = crate::project::open(&path)?;
        assert!(s.actors.iter().any(|a| !a.accessory.is_empty()));
        let end = s.end.min(120);
        let mut cache = settings.cache;
        let mut previous = None;
        // Alternate cold geometry and reuse so both paths see the same keys,
        // including identical frame numbers at the direction changes.
        let mut times = [Vec::new(), Vec::new()];
        for round in 0..4 {
            for reuse in [round % 2 == 0, round % 2 != 0] {
                cache.reset();
                let mut hash = 0u64;
                let start = std::time::Instant::now();
                for f in (0..=end).chain((0..end).rev()) {
                    let mut poses = cache.pose(&s, f as f32, 1, &settings.job.physics, false, false);
                    for pose in &poses {
                        if let Some(v) = pose.positions.last() {
                            hash = hash.rotate_left(1) ^ u64::from(v.x.to_bits()) ^ u64::from(v.y.to_bits());
                        }
                    }
                    if reuse {
                        cache.playback_meshes.recycle(1, &mut poses);
                    }
                }
                times[reuse as usize].push(start.elapsed().as_secs_f64() * 1000.);
                if let Some(expected) = previous { assert_eq!(hash, expected) }
                previous = Some(hash);
            }
        }
        println!("{} paused poses per run, full ms {:?}, reused ms {:?}", end * 2 + 1, times[0], times[1]);
        Ok(())
    }

    #[test]
    fn pmx_fixed_axis_keeps_imported_rotation_and_pmd_still_constrains_it() {
        let mut s = blank();
        let mut a = Actor {
            model: Model {
                pmx: true,
                bones: vec![Bone { name: "roll".into(), axis: Some(Vec3::X), ..Default::default() }],
                vertices: vec![Vertex {
                    pos: Vec3::X, normal: Vec3::Y, weights: [1., 0., 0., 0.],
                    ..Default::default()
                }],
                hierarchy: vec![0], deform_order: vec![0], ..Default::default()
            },
            motion: Motion::default(), accessory: vec![],
        };
        a.motion.bones.insert("roll".into(), vec![BoneKey {
            rot: Quat::from_rotation_z(std::f32::consts::FRAC_PI_2), ..Default::default()
        }]);
        s.actors.push(a);
        let result = pose(&s, 0.);
        assert!(result[0].positions[0].distance(Vec3::Y) < 1e-5);
        assert!(result[0].normals[0].distance(Vec3::NEG_X) < 1e-5);
        s.actors[0].model.pmx = false;
        assert!(pose(&s, 0.)[0].positions[0].distance(Vec3::X) < 1e-5);
    }

    #[test]
    fn post_physics_grants_separate_authored_motion_from_the_pinned_world_pose() {
        let inherit = |name: &str, source: usize, local_grant: bool| Bone {
            name: name.into(), grant: Some(source), inherit_position: true,
            inherit_rotation: true, ratio: 1., local_grant, after_physics: true, ..Default::default()
        };
        let mut s = blank();
        let mut a = Actor {
            model: Model {
                pmx: true, bones: vec![
                    Bone { name: "source".into(), ..Default::default() },
                    inherit("driven", 0, false), inherit("ordinary", 1, false),
                    inherit("world", 1, true),
                ],
                hierarchy: vec![0, 1, 2, 3], deform_order: vec![0, 1, 2, 3], ..Default::default()
            },
            motion: Motion::default(), accessory: vec![],
        };
        let q = Quat::from_rotation_y(0.4);
        a.motion.bones.insert("source".into(), vec![BoneKey { pos: Vec3::Y, rot: q, ..Default::default() }]);
        s.actors.push(a);
        let fixed = Joint { p: Vec3::Z, q: Quat::from_rotation_x(0.7) };
        let rig = &walk(&s, 0., |_, _, skeleton| skeleton.pin(1, fixed))[0];
        assert_eq!((rig[1].p, rig[2].p, rig[3].p), (fixed.p, Vec3::Y, fixed.p));
        assert!(rig[2].q.dot(q).abs() > 0.99999 && rig[3].q.dot(fixed.q).abs() > 0.99999);
        let key = rig.local_pose(1, &s.actors[0], 0., &[]).unwrap();
        assert!(key.p.distance(fixed.p - Vec3::Y) < 1e-5);
        assert!((q * key.q).dot(fixed.q).abs() > 0.99999);
    }

    #[test]
    fn streamed_vertices_keep_unweighted_positions_and_active_offsets() {
        let v = Vertex {
            pos: Vec3::X,
            normal: Vec3::Y,
            weights: [0.; 4],
            ..Default::default()
        };
        let mut s = blank();
        s.actors.push(Actor {
            model: Model {
                vertices: vec![v.clone(), v],
                morphs: vec![Morph {
                    name: "shape".into(),
                    kind: 1,
                    offsets: vec![(1, Vec3::Z)],
                    ..Default::default()
                }],
                morph_order: vec![0],
                ..Default::default()
            },
            motion: Motion::default(),
            accessory: vec![],
        });
        s.actors[0].motion.faces.insert("shape".into(), vec![
            FaceKey { frame: 0, value: 0. },
            FaceKey { frame: 2, value: 1. },
        ]);
        for frame in [0., 1., 2.] {
            let result = pose(&s, frame);
            assert_eq!(result[0].positions, [Vec3::X, Vec3::X + Vec3::Z * (frame * 0.5)]);
            assert_eq!(result[0].normals, [Vec3::Y; 2]);
        }
        s.actors[0].motion.hidden_all = true;
        let hidden = pose(&s, 2.);
        assert_eq!(hidden[0].positions, [Vec3::X; 2]);
        assert_eq!(hidden[0].opacity, 0.);
    }

    #[test]
    fn dense_skin_preserves_indices_and_resets_morphs_after_buffer_reuse() {
        let mut s = blank();
        let count = 17923;
        let mut motion = Motion::default();
        motion.faces.insert("shape".into(), vec![
            FaceKey { frame: 0, value: 1. },
            FaceKey { frame: 1, value: 0. },
        ]);
        let indices = [0, 1023, 1024, count - 1];
        s.actors.push(Actor {
            model: Model {
                vertices: (0..count).map(|i| Vertex {
                    pos: Vec3::X * i as f32,
                    normal: Vec3::Y,
                    skin: if i % 2 == 0 { Skin::Qdef } else { Skin::Linear },
                    weights: [1., 0., 0., 0.],
                    bones: [0; 4],
                    ..Default::default()
                }).collect(),
                bones: vec![Bone::default()],
                morphs: vec![Morph {
                    name: "shape".into(),
                    kind: 1,
                    offsets: indices.map(|i| (i, Vec3::Z)).to_vec(),
                    ..Default::default()
                }],
                morph_order: vec![0],
                ..Default::default()
            },
            motion,
            accessory: vec![],
        });
        let mut storage = PlaybackMeshes::default();
        for f in [0., 1., 0.5] {
            let mut poses = storage.skin(&s, f, walk(&s, f, |_, _, _| {}), 1);
            for i in 0..count {
                let offset = if indices.contains(&i) { 1. - f } else { 0. };
                assert_eq!(poses[0].positions[i], Vec3::new(i as f32, 0., offset));
                assert_eq!(poses[0].normals[i], Vec3::Y);
            }
            storage.recycle(1, &mut poses);
        }
    }

    #[test]
    fn trace_key_removes_parent_grant_and_morph() {
        let model = Model {
            pmx:true,
            has_bone_morphs:true,
            hierarchy:vec![0,1],deform_order:vec![0,1],
            bones:vec![Bone{name:"parent".into(),..Default::default()},
                Bone{name:"child".into(),pos: Vec3::Y,parent:Some(0),grant:Some(0),
                    ratio:0.6,inherit_position:true,inherit_rotation:true,..Default::default()}],
            morphs:vec![Morph{name:"test".into(),kind:2,
                bone_offsets:vec![(1, Vec3::Z, Quat::from_rotation_x(0.33))],..Default::default()}],
            ..Default::default()
        };
        let mut a=Actor{model,motion:Default::default(),accessory:vec![]};
        a.motion.bones.insert("parent".into(),vec![crate::motion::BoneKey{
            pos:Vec3::X,rot:Quat::from_rotation_y(0.8),..Default::default()
        }]);
        a.motion.bones.insert("child".into(),vec![crate::motion::BoneKey{
            pos:Vec3::Y,rot:Quat::from_rotation_z(-0.1),..Default::default()
        }]);
        a.motion.faces.insert("test".into(),vec![crate::motion::FaceKey{frame:0,value:0.7}]);
        let mut rig=skeleton(&a,0.,Default::default());
        let displayed=Joint{p:Vec3::new(2.,3.,4.),q:Quat::from_rotation_z(0.55)};
        rig.pin(1,displayed);
        let traced=rig.local_pose(1,&a,0.,&morph_weights(&a,0.)).unwrap();
        let key=&mut a.motion.bones.get_mut("child").unwrap()[0];
        key.pos=traced.p;
        key.rot=traced.q;
        let rebuilt=skeleton(&a,0.,Default::default());
        assert!(rebuilt[1].p.distance(displayed.p)<1e-5);
        assert!(rebuilt[1].q.dot(displayed.q).abs()>0.99999);
    }

    #[test]
    fn pmx_group_bone_after_physics_grant_and_material_reset() {
        let color_change = |add, value| MaterialDelta {
            add,
            target: if add { Some(0) } else { None },
            diffuse: Vec4::splat(value),
            specular: Vec3::ZERO,
            ambient: Vec3::ZERO,
            power: 0.,
            edge_color: Vec4::ZERO,
            edge_size: 0.,
            tint: Vec4::splat(value),
            sphere_tint: Vec4::splat(value),
            toon_tint: Vec4::splat(value),
        };
        let model = Model {
            pmx: true,
            has_bone_morphs: true,
            hierarchy: vec![0, 1],
            deform_order: vec![0, 1],
            morph_order: vec![0],
            bones: vec![
                Bone::default(),
                Bone {
                    pos: Vec3::Y,
                    grant: Some(0),
                    inherit_position: true,
                    ratio: 0.5,
                    after_physics: true,
                    ..Default::default()
                },
            ],
            materials: vec![Material {
                diffuse: Vec4::ONE,
                ..Default::default()
            }],
            vertices: vec![Vertex {
                pos: Vec3::Y,
                bones: [1; 4],
                weights: [1., 0., 0., 0.],
                ..Default::default()
            }],
            morphs: vec![
                Morph {
                    name: "表情".into(),
                    members: vec![(1, 1.), (2, 0.5), (3, 1.), (4, 1.)],
                    ..Default::default()
                },
                Morph {
                    kind: 9,
                    members: vec![(5, 0.5)],
                    ..Default::default()
                },
                Morph {
                    kind: 3,
                    uvs: vec![(0, Vec4::Y)],
                    ..Default::default()
                },
                Morph {
                    kind: 4,
                    uvs: vec![(0, Vec4::X)],
                    ..Default::default()
                },
                Morph {
                    kind: 8,
                    materials: vec![color_change(true, 0.25), color_change(false, 0.5)],
                    ..Default::default()
                },
                Morph {
                    kind: 2,
                    bone_offsets: vec![(0, Vec3::X, Quat::IDENTITY)],
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let mut motion = Motion::default();
        motion.faces.insert(
            "表情".into(),
            vec![
                FaceKey {
                    frame: 0,
                    value: 1.,
                },
                FaceKey {
                    frame: 1,
                    value: 0.,
                },
            ],
        );
        let mut scene = blank();
        scene.actors.push(Actor {
            model,
            motion,
            accessory: vec![],
        });
        let changed = &pose(&scene, 0.)[0];
        assert_eq!(changed.joints[0], Vec3::X * 0.5);
        assert_eq!(changed.positions[0], Vec3::Y + Vec3::X * 0.25);
        assert_eq!(changed.uvs[0], Vec2::Y * 0.5);
        assert_eq!(changed.extra_uvs[0], Vec2::X);
        assert_eq!(changed.materials[0].diffuse, Vec4::splat(0.75));
        assert_eq!(changed.materials[0].toon_tint, Vec4::splat(0.5));
        assert_eq!(changed.materials[0].toon_tint_add, Vec4::splat(0.25));
        let neutral = &pose(&scene, 1.)[0];
        assert_eq!(neutral.positions[0], Vec3::Y);
        assert!(
            neutral.materials.is_empty() && neutral.uvs.is_empty() && neutral.extra_uvs.is_empty()
        );
    }

    #[test]
    fn two_bone_blends_match_general_weights_bit_for_bit() {
        let model = Model {
            bones: vec![
                Bone { pos: Vec3::X, ..Default::default() },
                Bone { pos: Vec3::Y, ..Default::default() },
            ],
            ..Default::default()
        };
        let joints = [
            Joint { p: Vec3::Z * 1.6, q: Quat::from_rotation_x(0.61) },
            Joint { p: Vec3::X * -2.7, q: Quat::from_rotation_y(-1.3) },
        ];
        let palette = SkinPalette::new(&model, &joints);
        let bits = |(p, n): (Vec3, Vec3)| {
            (p.to_array().map(f32::to_bits), n.to_array().map(f32::to_bits))
        };
        for i in 1..100 {
            let a = i as f32 / 100.;
            let mut v = Vertex {
                pos: Vec3::new(a, 2.1, -1.3),
                normal: Vec3::new(-0.3, a, 0.7),
                bones: [0, 1, 1, 0],
                weights: [a, 1. - a, 0., 0.],
                ..Default::default()
            };
            let pair = palette.linear(&v, v.pos);
            // Move the second contribution to slot three to force the
            // general loop with exactly the same two influences.
            v.weights.swap(1, 2);
            assert_eq!(bits(pair), bits(palette.linear(&v, v.pos)));
            v.bones = [0, usize::MAX, 0, 0];
            v.weights = [0.5, 0.5, 0., 0.];
            let missing = palette.linear(&v, v.pos);
            v.weights = [0.5, 0., 0., 0.];
            assert_eq!(bits(missing), bits(palette.linear(&v, v.pos)));
        }
    }

    #[test]
    fn linear_skin_preserves_bind_offsets_and_cancelling_normals() {
        let model = Model {
            bones: vec![
                Bone { pos: Vec3::X, ..Default::default() },
                Bone { pos: Vec3::Y, ..Default::default() },
            ],
            ..Default::default()
        };
        let joints = [
            Joint { p: Vec3::X + Vec3::Z, q: Quat::IDENTITY },
            Joint { p: Vec3::Y + Vec3::Z, q: Quat::from_rotation_y(std::f32::consts::PI) },
        ];
        let palette = SkinPalette::new(&model, &joints);
        let mut vertex = Vertex {
            pos: Vec3::X + Vec3::Y,
            normal: Vec3::X,
            bones: [0, 1, 0, 0],
            weights: [0.5, 0.5, 0., 0.],
            ..Default::default()
        };
        let (p, n) = palette.linear(&vertex, vertex.pos);
        assert!(p.distance(Vec3::Y + Vec3::Z) < 1e-5);
        assert_eq!(n, Vec3::X);
        vertex.weights = [0., 1., 0., 0.];
        let (p, n) = palette.linear(&vertex, vertex.pos);
        assert!(p.distance(-Vec3::X + Vec3::Y + Vec3::Z) < 1e-5);
        assert!(n.distance(-Vec3::X) < 1e-5);
    }

    #[test]
    fn pmx_sdef_and_qdef_follow_a_common_rigid_transform() {
        let model = Model {
            bones: vec![
                Bone {
                    pos: Vec3::X,
                    ..Default::default()
                },
                Bone {
                    pos: Vec3::Y,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let shift = Vec3::new(2., -4., 1.);
        let rot = Quat::from_rotation_z(1.2);
        let world = [
            Joint {
                p: shift + rot * Vec3::X,
                q: rot,
            },
            Joint {
                p: shift + rot * Vec3::Y,
                q: -rot,
            },
        ];
        for skin in [
            Skin::Sdef {
                center: Vec3::Y,
                half: Vec3::Z,
            },
            Skin::Qdef,
        ] {
            let v = Vertex {
                pos: Vec3::new(3., 2., 1.),
                normal: Vec3::Y,
                skin,
                bones: [0, 1, 0, 0],
                weights: [0.5, 0.5, 0., 0.],
                ..Default::default()
            };
            let palette = SkinPalette::new(&model, &world);
            let (point, normal) = special_skin(&palette, &v, v.pos).unwrap();
            assert!(point.distance(shift + rot * v.pos) < 1e-5);
            assert!(normal.distance(rot * v.normal) < 1e-5);
        }
    }
}
