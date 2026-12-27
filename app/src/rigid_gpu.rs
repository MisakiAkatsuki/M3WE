//! Prepare the same local frames, axes and inertia used by the CPU solver.
//! Independent constraints share a batch. The order of corrections on each
//! moving body is unchanged, including on the return pass.
use super::*;
use bytemuck::{Pod, Zeroable};

pub(crate) const CAPACITY: usize = 256;
const NONE: u32 = u32::MAX;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct Rigid {
    position: [f32; 4], // bind centre, inverse mass
    bind: [f32; 4],
    shape: [f32; 4],   // half extents, bounding radius
    inertia: [f32; 4], // inverse inertia, sphere/capsule radius
    modern: [f32; 4],
    material: [f32; 4], // retention at 60 Hz, friction, restitution
    rates: [f32; 4],    // retention at 30 and 120 Hz
    ids: [u32; 4],      // bone, shape, driver type, packed list of kinematic body indices
    // Pinned: simulated ancestor and pin order. Free: root link and
    // continuation (one-based). Last two lanes: skin anchor and mode.
    parent: [u32; 4],
    offset: [f32; 4], // bone offset, radius of the blended root
    root: [f32; 4], // bind-space patch centre, simulated weight
    neighbours: [[u32; 4]; 2],
    // Moving link: bind-space points and weights. Animated capsule:
    // local centre and radius in point 0, secondary height in point 1.y.
    support: [[f32; 4]; 6],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct Limit {
    ids: [u32; 4],   // pair and batch span
    arm_a: [f32; 4], // w = point joint
    arm_b: [f32; 4], // w = solve relative velocities before integration in MMD mode
    frame_a: [f32; 4],
    frame_b: [f32; 4],
    axial_a: [f32; 4],
    axial_b: [f32; 4],
    lower: [f32; 4],
    upper: [f32; 4],
    angle_min: [f32; 4],
    angle_max: [f32; 4],
    linear: [f32; 4],
    angular: [f32; 4],
}

// One frame of PMX impulse morphs per body. Local components must be
// rotated at the point of impact, when only the device knows the pose.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct Impulse {
    linear: [f32; 4], // w = active
    torque: [f32; 4], // w = stop before applying the sum
    local_linear: [f32; 4],
    local_torque: [f32; 4],
}

pub(crate) fn impulses(actor: &Actor, frames: std::ops::Range<u32>) -> Vec<Impulse> {
    let n = actor.model.bodies.len();
    let mut entries = Vec::with_capacity(n * frames.len());
    let mut sums = vec![ImpulseSum::default(); n];
    for f in frames {
        ImpulseSum::collect(actor, &scene::morph_weights(actor, f as f32), &mut sums);
        entries.extend(sums.iter().map(|v| Impulse {
            linear: v.linear.extend(v.active as u8 as f32).to_array(),
            torque: v.torque.extend(v.stop as u8 as f32).to_array(),
            local_linear: v.local_linear.extend(0.).to_array(),
            local_torque: v.local_torque.extend(0.).to_array(),
        }));
    }
    entries
}

pub(crate) struct Layout {
    pub bodies: Vec<Rigid>,
    pub limits: Vec<Limit>,
    pub bones: Vec<usize>,
    pub batches: u32,
    pub levels: u32,
}

fn attach_rim(d: &mut Rigid, anchor: usize, points: [[f32; 4]; 6]) {
    d.parent[2] = anchor as u32;
    let mut count = 0;
    for sample in points {
        if sample[3] > 0. && !d.support[..count].contains(&sample) {
            d.support[count] = sample;
            count += 1;
        }
    }
}

// Attach the skin contact to the current rigid layout, not a cached body
// index. Keep the model's masks and the type-2 pinned bone rule intact.
fn bind_roots(m: &Model, drivers: &[Option<usize>], bodies: &mut [Rigid]) {
    for patch in &m.root_sections {
        let Some(&Some(i)) = drivers.get(patch.bone) else { continue };
        let d = &mut bodies[i];
        if d.ids[2] != 1 || d.ids[1] != 2 || d.shape[1] <= d.inertia[3] * 2. {
            continue;
        }
        if drivers.get(patch.parent) != Some(&None) {
            continue;
        }
        let Some(anchor) = m.bodies.iter().position(|b| b.bone == Some(patch.parent) && b.mode == 0) else {
            continue;
        };
        // Keep the actual rim even if the mean section already fits the
        // capsule. A wide, asymmetric ring can overlap the shoulder while
        // both its centre and the simulated body are outside it.
        let h = d.shape[1] * 0.5;
        let distance = |p: V| {
            let v = Q::from_array(d.bind).conjugate() * (p - m.bodies[i].position);
            (v - V::Y * v.y.clamp(-h, h)).length()
        };
        let radius = patch.radius.min(0.5 * h);
        let margin = 1.25 * d.inertia[3];
        let root = radius > 1e-5 && radius.max(distance(patch.center)) > margin;
        if !root && !patch.support.iter().any(|s| s[3] > 0. && distance(V::new(s[0], s[1], s[2])) > margin) {
            continue;
        }
        attach_rim(d, anchor, patch.support);
        if !root {
            continue;
        }
        d.root = patch.center.extend(patch.weight).to_array();
        // A small margin covers the strip between neighbouring sections.
        // Cap it for broad sheets to avoid pushing a whole garment at once.
        d.offset[3] = (1.2 * radius).min(0.5 * h);
    }
}

// Use a neighbouring link as a guide only if both capsules meet at
// the child bone's pivot. Branches, sliding joints and pinned links keep
// their own authored constraints.
fn bind_strands(m: &Model, bodies: &mut [Rigid]) {
    let mut following = [None; CAPACITY];
    for joint in &m.joints {
        if !joint.supported() || joint.a == joint.b
            || (joint.kind != 2 && (joint.lower != V::ZERO || joint.upper != V::ZERO))
        {
            continue;
        }
        for (i, j) in [(joint.a, joint.b), (joint.b, joint.a)] {
            let (Some(root), Some(link)) = (bodies.get(i), bodies.get(j)) else { continue };
            if root.root[3] <= 0. || link.ids[2] != 1 || link.ids[1] != 2
                || link.shape[1] <= link.inertia[3] * 2.
            {
                continue;
            }
            let Some(bone) = m.bones.get(link.ids[0] as usize) else { continue };
            if bone.parent != Some(root.ids[0] as usize) || !joint.position.is_finite()
                || joint.position.distance_squared(bone.pos) > 1e-6
            {
                continue;
            }
            let slot = &mut following[i];
            *slot = Some(match *slot {
                None => j,
                Some(previous) if previous == j => j,
                _ => usize::MAX,
            });
        }
    }
    for (i, next) in following[..bodies.len()].iter().enumerate() {
        if let Some(j) = *next && j < bodies.len() {
            bodies[i].parent[1] = j as u32 + 1;
            bodies[j].parent[0] = i as u32;
        }
    }
}

pub(crate) fn layout(m: &Model) -> Result<Option<Layout>> {
    if (m.joints.is_empty() && m.impulses.is_empty()) || m.bodies.len() > CAPACITY {
        return Ok(None);
    }
    let options = Options::default();
    let particles: Vec<_> = m
        .bodies
        .iter()
        .map(|b| Particle::new(b, m, &options))
        .collect();
    let mut available = vec![0; m.bodies.len()];
    let mut bins = Vec::<Vec<Limit>>::new();
    for (i, j) in m.joints.iter().enumerate() {
        let Some(c) = Constraint::bind(i, j, m, &particles) else {
            continue;
        };
        let [a, b] = [j.a, j.b];
        if particles[a].inv_mass + particles[b].inv_mass <= 0. {
            continue;
        }
        let batch = available[a].max(available[b]);
        if batch >= CAPACITY {
            return Ok(None);
        }
        if batch == bins.len() {
            bins.push(Vec::new());
        }
        for k in [a, b] {
            if particles[k].inv_mass > 0. {
                available[k] = batch + 1;
            }
        }
        let k = if j.kind == 0 { 1. } else { 0. };
        bins[batch].push(Limit {
            ids: [a as u32, b as u32, 0, 0],
            arm_a: c.arm_a.extend((j.kind == 2) as u32 as f32).to_array(),
            arm_b: c.arm_b.extend(u8::from(c.free) as f32).to_array(),
            frame_a: c.frame_a.to_array(),
            frame_b: c.frame_b.to_array(),
            axial_a: c.axial_a.extend(0.).to_array(),
            axial_b: c.axial_b.extend(0.).to_array(),
            lower: j.lower.extend(0.).to_array(),
            upper: j.upper.extend(0.).to_array(),
            angle_min: j.angle_min.extend(0.).to_array(),
            angle_max: j.angle_max.extend(0.).to_array(),
            linear: (j.linear_spring * k).extend(0.).to_array(),
            angular: (j.angular_spring * k).extend(0.).to_array(),
        });
    }
    if bins.is_empty() && m.impulses.is_empty() {
        return Ok(None);
    }
    // The rigid clock has one u32 for both counts. Each is at most CAPACITY.
    // The upper half skips the velocity loop on entirely bone-aligned rigs.
    let motion = bins.iter().rposition(|bin| bin.iter().any(|c| c.arm_b[3] != 0.))
        .map_or(0, |i| i as u32 + 1);
    let batches = bins.len() as u32 | (motion << 16);
    let spans: Vec<_> = bins.iter().map(|b| b.len() as u32).collect();
    let mut limits: Vec<_> = bins.into_iter().flatten().collect();
    // An impulse-only model can have no joints. Bind a valid empty slot
    // while keeping the iteration count at zero.
    if limits.is_empty() {
        limits.push(Limit::zeroed());
    }
    let mut base = 0;
    // The first N records also index the N batches. Every batch has at
    // least one joint, so the offset table fits in the unused pair lanes.
    for (entry, span) in limits.iter_mut().zip(spans) {
        entry.ids[2] = base;
        entry.ids[3] = span;
        base += span;
    }
    let mut drivers = vec![None; m.bones.len()];
    for (i, (p, b)) in particles.iter().zip(&m.bodies).enumerate() {
        if let Some(bone) = b.bone.filter(|_| p.inv_mass > 0.) {
            drivers[bone] = Some(i);
        }
    }
    let bones = drivers
        .iter()
        .enumerate()
        .filter_map(|(i, d)| d.map(|_| i))
        .collect::<Vec<_>>();
    if bones.is_empty() {
        return Ok(None);
    }
    let mut ancestors = vec![None; m.bones.len()];
    let mut parents = vec![(NONE, 0u32); m.bodies.len()];
    let mut levels = 0u32;
    for bone in sorted_bones(m) {
        let up = m.bones[bone].parent.and_then(|p| ancestors[p]);
        if let Some(i) = drivers[bone] {
            if m.bodies[i].mode == 2 {
                let level = up.map_or(0, |id: usize| parents[id].1 + 1);
                parents[i] = (up.map_or(NONE, |id| id as u32), level);
                levels = levels.max(level + 1);
            }
        }
        ancestors[bone] = drivers[bone].or(up);
    }
    let xpbd = Options {
        modern: true,
        ..options
    };
    // Auxiliary contact passes only need the bodies driven by animation.
    // Store their indices in the fourth ID lane of the first records, in
    // model order. Masks are still checked per pair by the shader.
    let mut kinematic = particles.iter().enumerate().filter_map(|(index, body)| {
        (body.inv_mass == 0.).then_some(index as u32)
    });
    let mut bodies: Vec<_> = particles
        .iter()
        .zip(&m.bodies)
        .enumerate()
        .map(|(i, (p, d))| {
            let modern = Particle::new(d, m, &xpbd);
            let mode = if d.bone.is_some_and(|n| drivers[n] == Some(i)) {
                d.mode as u32
            } else {
                0
            };
            // Group masks are immutable, so reject impossible pairs before upload.
            let mut neighbours = [[0u32; 4]; 2];
            if p.inv_mass > 0. && d.group < 16 {
                for (j, other) in m.bodies.iter().enumerate() {
                    if i != j
                        && other.group < 16
                        && d.mask & (1 << other.group) != 0
                        && other.mask & (1 << d.group) != 0
                    {
                        neighbours[j / 128][j / 32 % 4] |= 1 << (j % 32);
                    }
                }
            }
            Rigid {
                neighbours,
                position: d.position.extend(p.inv_mass).to_array(),
                bind: p.bind.to_array(),
                shape: p.size.extend(p.reach).to_array(),
                inertia: p.inertia.extend(p.radius).to_array(),
                modern: modern.inertia.extend(p.radius).to_array(),
                material: [
                    decay_per_tick(d.linear_drag, 60),
                    decay_per_tick(d.angular_drag, 60),
                    d.friction,
                    d.restitution,
                ],
                rates: [
                    decay_per_tick(d.linear_drag, 30),
                    decay_per_tick(d.angular_drag, 30),
                    decay_per_tick(d.linear_drag, 120),
                    decay_per_tick(d.angular_drag, 120),
                ],
                ids: [
                    d.bone.map_or(NONE, |id| id as u32),
                    p.shape as u32,
                    mode,
                    kinematic.next().unwrap_or(NONE),
                ],
                parent: [parents[i].0, parents[i].1, NONE, d.mode as u32],
                offset: p.offset.extend(0.).to_array(),
                root: [0.; 4],
                support: [[0.; 4]; 6],
            }
        })
        .collect();
    // Only moving bodies use the six rim points. An animated limb
    // can reuse this space without increasing the per-frame buffers.
    for surface in &m.limb_surfaces {
        if let Some(d) = bodies.get_mut(surface.body)
            && d.ids[1] == 2 && d.ids[2] == 0 && d.position[3] == 0. {
            d.support[0] = surface.center.extend(surface.radius).to_array();
            d.support[1][1] = surface.height;
        }
    }
    bind_roots(m, &drivers, &mut bodies);
    bind_strands(m, &mut bodies);
    // The first free link after a corrected attachment can share
    // vertices with it. Its parent is already resolved in phase zero.
    for patch in &m.root_sections {
        let Some(&Some(i)) = drivers.get(patch.bone) else { continue };
        let Some(&Some(parent)) = drivers.get(patch.parent) else { continue };
        let d = &mut bodies[i];
        if d.parent[0] == parent as u32 && d.ids[2] == 1 && d.root[3] == 0. {
            attach_rim(d, parent, patch.support);
        }
    }
    Ok(Some(Layout {
        bodies,
        limits,
        bones,
        batches,
        levels,
    }))
}

/// Independent CPU narrow-phase measurement on the final GPU bone poses.
/// This checks the transforms used to skin the model, including pinning.
#[cfg(test)]
pub(crate) fn hair_penetration(m: &Model, pose: &[Joint], o: &Options) -> Option<f32> {
    let particles: Vec<_> = m.bodies.iter().map(|body| {
        let mut p = Particle::new(body, m, o);
        p.state.world = p.pose(body, pose);
        if p.shape == 2 {
            p.segment = p.state.world.q * V::Y * (0.5 * p.size.y);
        }
        p
    }).collect();
    let mut max_depth = None;
    for (d, p) in m.bodies.iter().zip(&particles) {
        let Some(id) = d.bone else { continue };
        let is_hair = |name: &str| name.contains('髪') || name.contains("テール");
        if p.inv_mass == 0. || p.shape == 1 || d.group >= 16
            || !(is_hair(&d.name) || is_hair(&m.bones[id].name))
        {
            continue;
        }
        for (other, q) in m.bodies.iter().zip(&particles) {
            if q.inv_mass > 0. || other.group >= 16
                || d.mask & (1 << other.group) == 0 || other.mask & (1 << d.group) == 0
            {
                continue;
            }
            let peak = max_depth.get_or_insert(0f32);
            let r = p.reach + q.reach;
            if p.state.world.p.distance_squared(q.state.world.p) <= r * r {
                *peak = peak.max(separate(p, q).length());
            }
        }
    }
    max_depth
}
