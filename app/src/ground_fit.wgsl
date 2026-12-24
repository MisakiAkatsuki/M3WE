// Same packed, seven-float vertex stream as skin.wgsl and Vertex::layout.
// A bit per vertex marks membership of any currently casting material.
struct Region {
    lo: vec4f,
    hi: vec4f,
}
struct FloorSpace {
    bounds: vec4f,
    plane: vec4f,
}
@group(0) @binding(0) var<storage, read> vertices: array<f32>;
@group(0) @binding(1) var<storage, read> active_bits: array<u32>;
@group(0) @binding(2) var<uniform> light: vec4f;
@group(0) @binding(3) var<storage, read_write> partials: array<Region>;
@group(0) @binding(4) var<storage, read_write> projection: FloorSpace;
var<workgroup> regions: array<Region, 128>;

fn empty_region() -> Region {
    return Region(vec4f(3.402823e38), vec4f(-3.402823e38));
}

fn merge(a: Region, b: Region) -> Region {
    return Region(min(a.lo, b.lo), max(a.hi, b.hi));
}

fn reduce(i: u32, value: Region) {
    regions[i] = value;
    for (var distance = 64u; distance > 0u; distance >>= 1u) {
        workgroupBarrier();
        if (i < distance) {
            regions[i] = merge(regions[i], regions[i + distance]);
        }
    }
}

// The first dispatch handles up to 128 groups of interleaved vertex blocks.
// No storage atomics or synchronization across workgroups are required.
@compute @workgroup_size(128)
fn project(@builtin(global_invocation_id) global: vec3u, @builtin(local_invocation_index) i: u32,
           @builtin(workgroup_id) group: vec3u, @builtin(num_workgroups) groups: vec3u) {
    var r = empty_region();
    for (var j = global.x; j < arrayLength(&vertices) / 7u; j += groups.x * 128u) {
        if (active_bits[j >> 5u] & (1u << (j & 31u))) != 0u {
            let base = 7u * j;
            let h = max(vertices[base + 1u], 0.0);
            let projected = vec2f(vertices[base], vertices[base + 2u]) + light.xy * h;
            let p = vec4f(projected, h, 1.);
            r = merge(r, Region(p, p));
        }
    }
    reduce(i, r);
    if i == 0u {
        partials[group.x] = regions[0];
    }
}

// One more group produces the uniform buffer read directly by the floor passes.
@compute @workgroup_size(128)
fn finish(@builtin(local_invocation_index) i: u32) {
    var r = empty_region();
    if i < arrayLength(&partials) {
        r = partials[i];
    }
    reduce(i, r);
    if i == 0u {
        let lo = regions[0].lo;
        let hi = regions[0].hi;
        let size = hi.xy - lo.xy;
        let width = max(size.x, size.y) * 1.12;
        if lo.w == 1. && width >= 0.00001 && width < 3.402823e38 && hi.z < 3.402823e38 {
            projection.bounds = vec4f(lo.xy + size * .5, width, hi.z + .01);
            projection.plane = vec4f(light.z, light.w / width, 0., 0.);
        } else {
            // Zero area produces no floor fragments for a collapsed caster.
            projection.bounds = vec4f(0., 0., 0., 1.);
            projection.plane = vec4f(0.);
        }
    }
}
