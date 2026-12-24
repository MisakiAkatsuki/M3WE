// Single-sample preview. Some Metal GPUs combine neighbouring fragments
// from distinct primitives. Compute each footprint on the current triangle
// so a hard UV seam or a different surface cannot widen the toon ramp.
@group(3) @binding(0) var<storage, read> face_indices:array<u32>;
@group(3) @binding(1) var<storage, read> posed:array<f32>;
@group(3) @binding(2) var<storage, read> attributes:array<f32>;

struct Corner {
    xyw: vec3f,
    normal: vec3f,
    uv: vec2f,
}
fn corner(i:u32) -> Corner {
    let p=face_indices[i];
    let at=7u*p;
    let st=6u*p;
    let clip=camera.world_to_clip * vec4f(posed[at],posed[at+1u],posed[at+2u],1.);
    return Corner(clip.xyw, vec3f(posed[at+3u],posed[at+4u],posed[at+5u]),
        vec2f(attributes[st],attributes[st+1u]));
}

// Solve for the two barycentric offsets at a neighbouring pixel centre.
// Removing q*w before the solve keeps triangles crossing the eye plane valid.
fn neighbour(b:vec3f, c:vec3f, q:vec2f, step:vec2f, reciprocal_w:f32) -> vec2f {
    let db=b.xy-(q+step)*b.z;
    let dc=c.xy-(q+step)*c.z;
    let det=(db.x*dc.y-db.y*dc.x)*reciprocal_w;
    if abs(det)<1e-14 {return vec2f(0.);}
    return vec2f(dc.y*step.x-dc.x*step.y,db.x*step.y-db.y*step.x)/det;
}

@fragment fn single_surface(v:Surface, @builtin(primitive_index) face:u32) -> @location(0) vec4f {
    let start=v.first_index+3u*face;
    let a=corner(start);
    let b=corner(start+1u);
    let c=corner(start+2u);
    let scale=vec2f(2.,-2.)/vec2f(camera.light_count.zw);
    let q=v.clip.xy*scale-vec2f(1.,-1.);
    let sign_xy=vec2f(1.)-2.*vec2f(vec2u(v.clip.xy) & vec2u(1u));
    let step=scale*sign_xy;
    let x=neighbour(b.xyw-a.xyw,c.xyw-a.xyw,q,vec2f(step.x,0.),v.clip.w);
    let y=neighbour(b.xyw-a.xyw,c.xyw-a.xyw,q,vec2f(0.,step.y),v.clip.w);
    let n=unit_normal(v.normal);
    let l=-camera.light_ray.xyz;
    let d=dot(n,l);
    let normals=mat2x3f(b.normal-a.normal,c.normal-a.normal);
    let dx=dot(unit_normal(v.normal+normals*x),l);
    let dy=dot(unit_normal(v.normal+normals*y),l);
    let footprint_d=clamp(0.5*(abs(dx-d)+abs(dy-d)),0.0001,0.16);
    let uvs=mat2x2f(b.uv-a.uv,c.uv-a.uv);
    let du=uvs*x*sign_xy.x;
    let dv=uvs*y*sign_xy.y;
    let texel=select(textureSampleGrad(paint,linear_repeat,v.uv,du,dv),vec4f(1.),material.flags.y>0.5);
    return shade_body(v,du,dv,n,l,d,footprint_d,texel);
}
