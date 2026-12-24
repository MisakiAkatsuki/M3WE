// Local ambient occlusion against the actual deformed triangles of one model.
// The topology is sorted at upload. Leaves start at params.leaves and store up
// to 8 triangles. Each dispatch refits one level of a complete binary tree.
struct Params {
    vertices: u32,
    triangles: u32,
    leaves: u32,
    distance: f32,
}
struct Bounds {
    low: vec3f,
    high: vec3f,
}
@group(0) @binding(0) var<storage, read> shape: array<f32>;
@group(0) @binding(1) var<storage, read> indices: array<vec4u>;
@group(0) @binding(2) var<storage, read_write> tree: array<Bounds>;
@group(0) @binding(3) var<storage, read_write> shade: array<f32>;
@group(0) @binding(4) var<uniform> params: Params;

fn read3(i:u32) -> vec3f {
    return vec3f(shape[i], shape[i+1u], shape[i+2u]);
}
fn position(i:u32) -> vec3f {
    return read3(i*7u);
}
fn merge_children(i:u32) {
    let a = tree[2u*i];
    let b = tree[2u*i+1u];
    tree[i] = Bounds(min(a.low,b.low),max(a.high,b.high));
}

@compute @workgroup_size(64)
fn refit(@builtin(global_invocation_id) tid:vec3u, @builtin(num_workgroups) groups:vec3u) {
    let base = groups.x * 64u;
    let i = base + tid.x;
    if base < params.leaves {
        merge_children(i);
        return;
    }
    var low = vec3f(1e30);
    var high = vec3f(-1e30);
    let start = tid.x * 8u;
    for (var k=start; k<min(start+8u,params.triangles); k++) {
        let ids = indices[k];
        let a = position(ids.x);
        let b = position(ids.y);
        let c = position(ids.z);
        low = min(low,min(a,min(b,c)));
        high = max(high,max(a,max(b,c)));
    }
    tree[i] = Bounds(low,high);
}

// The final 63 nodes fit in a single workgroup.
@compute @workgroup_size(64)
fn root_bounds(@builtin(local_invocation_index) lane:u32) {
    for (var base=32u; base>0u; base=base>>1u) {
        if lane<base { merge_children(base+lane); }
        storageBarrier();
    }
}

fn trace(origin:vec3f, ray:vec3f, vertex:u32, bias:f32) -> f32 {
    let inv = select(vec3f(-1.),vec3f(1.),ray>=vec3f(0.)) / max(abs(ray),vec3f(1e-8));
    var nearest = params.distance;
    var node = 1u;
    // The visit bound protects the live preview from pathological coincident
    // geometry. Missing the rest of this ray can only reduce the darkening.
    for (var visits=0u; visits<256u; visits++) {
        let bb = tree[node];
        let s = (bb.low-origin)*inv;
        let t = (bb.high-origin)*inv;
        let lo = min(s,t);
        let hi = max(s,t);
        let enter = max(max(lo.x,lo.y),max(lo.z,bias));
        let leave = min(min(hi.x,hi.y),min(hi.z,nearest));
        if enter<=leave && bb.low.x<=bb.high.x {
            if node<params.leaves {
                node *= 2u;
                continue;
            }
            let start=(node-params.leaves)*8u;
            for (var k=start; k<min(start+8u,params.triangles); k++) {
                let ids = indices[k].xyz;
                if any(ids==vec3u(vertex)) { continue; }
                let a = position(ids.x);
                let e1 = position(ids.y)-a;
                let e2 = position(ids.z)-a;
                let p = cross(ray,e2);
                let det = dot(e1,p);
                if abs(det)<1e-10 { continue; }
                let q = origin-a;
                let u = dot(q,p)/det;
                if u<0.0 || u>1.0 { continue; }
                let n = cross(q,e1);
                let v = dot(ray,n)/det;
                if v<0.0 || u+v>1.0 { continue; }
                let hit = dot(e2,n)/det;
                if hit>bias { nearest=min(nearest,hit); }
            }
        }
        // Advance to the next unvisited right sibling without a private stack.
        while (node&1u)!=0u { node = node>>1u; }
        if node==0u { break; }
        node++;
    }
    return 1.-smoothstep(bias,params.distance,nearest);
}

@compute @workgroup_size(64)
fn ambient(@builtin(global_invocation_id) tid:vec3u) {
    let i=tid.x;
    if i>=params.vertices { return; }
    let raw=read3(i*7u+3u);
    if dot(raw,raw)<1e-8 { shade[i]=0.; return; }
    let n=normalize(raw);
    let bias=params.distance*0.022;
    let start=position(i)+n*bias;
    // Deterministic samples. Time and camera position never enter the ray set.
    let axis=select(vec3f(0.,1.,0.),vec3f(1.,0.,0.),abs(n.y)>0.85);
    let x=normalize(cross(axis,n));
    let y=cross(n,x);
    let a=trace(start, n*0.8+x*0.6, i,bias);
    let b=trace(start, n*0.8-x*0.6, i,bias);
    let c=trace(start, n*0.6+y*0.8, i,bias);
    let d=trace(start, n*0.6-y*0.8, i,bias);
    shade[i]=(a+b+c+d)*0.25;
}
