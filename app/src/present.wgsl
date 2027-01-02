struct Vertex { @builtin(position) position: vec4f, @location(0) uv: vec2f };
struct Info {
    bg: vec4f, flags: vec4u, color: vec4u, eye: vec4f, right: vec4f, up:vec4f, forward:vec4f,
    primary: vec4f, still: vec4f, plate:vec4f, gate:vec4f,
};
@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var texSampler: sampler;
@group(0) @binding(2) var<uniform> info: Info;
@group(0) @binding(3) var primary: texture_2d<f32>;
@group(0) @binding(4) var still: texture_2d<f32>;
@vertex fn vs(@builtin(vertex_index) i:u32) -> Vertex {
    let uv=vec2f(f32((i<<1u)&2u), f32(i&2u));
    return Vertex(vec4f(uv*vec2f(2.,-2.)+vec2f(-1.,1.),0.,1.),uv);
}
fn linear(c:vec3f) -> vec3f {
    return select(pow((c+0.055)/1.055,vec3f(2.4)),c/12.92,c<=vec3f(0.04045));
}
// SDR surface fallback. P3 has the sRGB transfer curve and D65 white.
// Convert its linear primaries before clipping to the available gamut.
fn displayColor(code:vec3f, profile:u32, srgbTarget:bool)->vec3f {
    if profile==0u {return select(code,linear(code),srgbTarget);}
    var rgb:vec3f;
    if profile==1u {
        let p=linear(code);
        rgb=vec3f(
            dot(vec3f(1.22494018,-0.22494018,0.),p),
            dot(vec3f(-0.04205695,1.04205695,0.),p),
            dot(vec3f(-0.01963755,-0.07863605,1.09827360),p));
    }else{
        // Rec.709 uses sRGB primaries with a different signal curve.
        rgb=select(pow((code+0.099)/1.099,vec3f(1./0.45)),code/4.5,code<vec3f(0.081));
    }
    rgb=clamp(rgb,vec3f(0.),vec3f(1.));
    if srgbTarget {return rgb;}
    return select(1.055*pow(rgb,vec3f(1./2.4))-0.055,12.92*rgb,rgb<=vec3f(0.0031308));
}

fn plane(uv:vec2f,base:vec3f)->vec3f {
    let xy=uv*vec2(2.,-2.)+vec2(-1.,1.);
    let delta=xy.x*info.right.xyz+xy.y*info.up.xyz;
    let origin=info.eye.xyz+delta*(1.-info.eye.w);
    let ray=info.forward.xyz+delta*info.eye.w;
    let t=-origin.y/select(ray.y,0.000001,abs(ray.y)<0.000001);
    let p=origin.xz+ray.xz*t;
    let fw=max(fwidth(p),vec2f(0.0001));
    let a=abs(fract(p-0.5)-0.5)/fw;
    let b=abs(fract(p*0.1-0.5)-0.5)*10./fw;
    let minor=1.-smoothstep(0.16,0.85,min(a.x,a.y));
    let major=1.-smoothstep(0.2,0.9,min(b.x,b.y));
    let faded=(1.-smoothstep(80.,330.,t))*(1.-smoothstep(0.4,2.,max(fw.x,fw.y)));
    let weight=(0.12*minor+0.10*major)*faded;
    var color=mix(base,select(vec3f(0.95),vec3f(0.06),info.flags.w!=0u),weight);
    color=mix(color,vec3f(0.88,0.3,0.32),0.68*faded*(1.-smoothstep(0.15,1.,abs(p.y)/fw.y)));
    color=mix(color,vec3f(0.22,0.57,0.97),0.68*faded*(1.-smoothstep(0.15,1.,abs(p.x)/fw.x)));
    return select(base,color,t>0.&&abs(ray.y)>0.00001);
}
fn layer(uv:vec2f,coords:vec4f,img:texture_2d<f32>,opacity:f32)->vec4f{
    if opacity<=0.{return vec4f(0.);}
    let st=(uv-coords.xy)*coords.zw+vec2f(0.5);
    if any(st<vec2f(0.))||any(st>vec2f(1.)){return vec4f(0.);}
    return textureSampleLevel(img,texSampler,st,0.)*opacity;
}
@fragment fn fs(v:Vertex) -> @location(0) vec4f {
    let uv=select(v.uv,(v.uv-vec2f(0.5))*info.gate.xy+vec2f(0.5),info.color.y==1u);
    let px=textureSample(source,texSampler,uv);
    if info.color.y==2u {return vec4f(displayColor(px.rgb,info.color.x,info.flags.x!=0u),1.);}
    let alpha=saturate(select(px.a,max(px.a,max(max(px.r,px.g),px.b)),info.flags.y!=0u));
    var bg=info.bg.rgb;
    if info.plate.x>0. || info.plate.y>0. {
        let a=layer(uv,info.primary,primary,info.plate.x);
        let b=layer(uv,info.still,still,info.plate.y);
        let both=select(a+b*(1.-a.a),b+a*(1.-b.a),info.plate.z>0.);
        bg=both.rgb+bg*(1.-both.a);
    }
    if info.color.y==1u && info.color.z!=0u {return vec4f(bg,1.);}
    if info.flags.z!=0u {bg=plane(uv,bg);}
    let composed=px.rgb+bg*(1.-alpha);
    if info.color.y==1u { return vec4f(composed,1.); }
    var col=clamp(composed,vec3f(0.),vec3f(1.));
    if any(abs(2.*v.uv-vec2f(1.))>info.gate.xy) {
        let mask=select(vec3f(0.11),vec3f(0.89),info.flags.w!=0u);
        col=select(col*0.8,mask,info.gate.z>0.);
    }
    return vec4f(displayColor(col,info.color.x,info.flags.x!=0u),1.);
}
