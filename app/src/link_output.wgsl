// The same byte rounding as map_output, media_plate and ae_link_render.
// The binding is unfilterable to allow both BGRA8 and RGBA32F data passes.
@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var other: texture_2d<f32>;
struct Controls { mode:u32, weight:u32, near:f32, far:f32 }
@group(0) @binding(2) var<uniform> opts: Controls;

@vertex fn cover(@builtin(vertex_index) i:u32)->@builtin(position) vec4f {
    return vec4f(f32(i&1u)*4.-1., f32(i>>1u)*4.-1., 0., 1.);
}
fn bytes(p: vec4f) -> vec4u {
    let v = clamp(p,vec4f(0.),vec4f(1.))*255.;
    return vec4u(v) + select(vec4u(0),vec4u(1),fract(v) >= vec4f(0.5));
}
fn map_pixel(p:vec4f) -> vec4f {
    if opts.mode == 9u {
        let z = select(0., (opts.far-p.a)/(opts.far-opts.near), p.a>0.);
        return vec4f(vec3f(z),1.);
    }
    if p.a<=0. { return vec4f(0.); }
    switch opts.mode {
        case 10u, 11u: {return vec4f(p.xyz*0.5+0.5,1.);}
        case 12u, 13u: {
            let id = u32(select(p.y,p.x,opts.mode==12u));
            let n = (id * 0x9e3779u);
            return vec4f(vec3f(vec3u(n>>16u,n>>8u,n)&vec3u(255u))/255.,select(0.,1.,id!=0u));
        }
        case 14u: {
            let c=bytes(p);
            return vec4f(vec4u((c.rgb*c.a+vec3u(127u))/255u,c.a))/255.;
        }
        case 15u: {return vec4f(fract(p.xy),0.,1.);}
        default: {return vec4f(p.xyz/40.+0.5,1.);}
    }
}
@fragment fn finish(@builtin(position) pos:vec4f)->@location(0) vec4f {
    let xy=vec2i(pos.xy);
    let p=textureLoad(source,xy,0);
    switch opts.mode {
        case 0u: {return vec4f(p.rgb,max(max(p.r,p.g),max(p.b,p.a)));}
        case 2u, 3u: {return vec4f(p.r);}
        case 4u, 5u, 6u, 7u, 8u: {return vec4f(p.rrr,1.);}
        case 18u: {
            let a=bytes(p);
            let b=bytes(textureLoad(other,xy,0));
            return vec4f((a*opts.weight + b*(256u-opts.weight) + vec4u(128u))>>vec4u(8u))/255.;
        }
        case 19u: {
            let a=bytes(p);
            let b=bytes(textureLoad(other,xy,0));
            let sum=a.rgb + (b.rgb*(255u-a.a)+vec3u(127u))/255u;
            return vec4f(vec3f(min(sum,vec3u(255u)))/255.,1.);
        }
        default: {return vec4f(bytes(map_pixel(p)))/255.;}
    }
}
