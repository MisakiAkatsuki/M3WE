// All indices refer to immutable bind-pose data. Each invocation writes one
// posed vertex and, when needed, its UV stream. No floating point atomics.
struct BindVertex {
    p: vec4f, n: vec4f,
    bone: vec4u, weight: vec4f,
    center: vec4f, radius: vec4f,
    uv: vec4f, span: vec4u,
}
struct Bone {
    x: vec4f, y: vec4f, z: vec4f, q: vec4f, pivot: vec4f,
}
struct Params {
    count: u32, bones: u32, opacity: f32, scale: f32,
}
@group(0) @binding(0) var<storage,read> rest: array<BindVertex>;
@group(0) @binding(1) var<storage,read> palette: array<Bone>;
@group(0) @binding(2) var<storage,read> weights: array<f32>;
@group(0) @binding(3) var<storage,read> offsets: array<vec4u>;
@group(0) @binding(4) var<storage,read_write> vertex: array<f32>;
@group(0) @binding(5) var<storage,read_write> surface: array<f32>;
@group(0) @binding(6) var<uniform> params: Params;

fn translation(b:Bone)->vec3f { return vec3f(b.x.w,b.y.w,b.z.w); }
fn rotate(b:Bone,v:vec3f)->vec3f { return b.x.xyz*v.x+b.y.xyz*v.y+b.z.xyz*v.z; }
fn product(a:vec4f,b:vec4f)->vec4f {
    return vec4f(a.w*b.xyz+b.w*a.xyz+cross(a.xyz,b.xyz),a.w*b.w-dot(a.xyz,b.xyz));
}
fn apply(q:vec4f,v:vec3f)->vec3f{
    return v+2.*cross(q.xyz,cross(q.xyz,v)+q.w*v);
}
fn blend(a:vec4f,other:vec4f,t:f32)->vec4f {
    let b=select(other,-other,dot(a,other)<0.);
    let d=clamp(dot(a,b),0.,1.);
    if d>0.99999 {return normalize(mix(a,b,t));}
    let angle=acos(d);
    return normalize(a*sin((1.-t)*angle)+b*sin(t*angle));
}
struct Output {pos:vec3f, normal:vec3f}
fn deform(v:BindVertex,p:vec3f)->Output {
    let n=v.n.xyz;
    if v.span.z==3u {
        let b=palette[0];
        return Output(rotate(b,p*params.scale)+translation(b),rotate(b,n));
    }
    let t=v.weight.y;
    if v.span.z==1u && t>0. && t<1. && all(v.bone.xy<vec2u(params.bones)) {
        let a=palette[v.bone.x];
        let b=palette[v.bone.y];
        let q=blend(a.q,b.q,t);
        let l=rotate(a,v.center.xyz+t*v.radius.xyz)+translation(a);
        let r=rotate(b,v.center.xyz-(1.-t)*v.radius.xyz)+translation(b);
        return Output(mix(l,r,t)+apply(q,p-v.center.xyz),apply(q,n));
    }
    if v.span.z==2u {
        var reference=vec4f(0.);
        var real=vec4f(0.);
        var dual=vec4f(0.);
        var started=false;
        for(var i=0u;i<4u;i++) {
            let w=v.weight[i];
            if w<=0.{continue;}
            if v.bone[i]>=params.bones{real=vec4f(0.);break;}
            let b=palette[v.bone[i]];
            if !started{reference=b.q;started=true;}
            let k=select(w,-w,dot(reference,b.q)<0.);
            real+=b.q*k;
            // Derive the same full translation for keyed and simulated bones.
            dual+=product(vec4f(translation(b),0.),b.q)*k;
        }
        let squared=dot(real,real);
        if squared>=1e-12 {
            let q=normalize(real);
            let shift=product(dual,vec4f(-real.xyz,real.w)).xyz/squared;
            return Output(apply(q,p)+shift,apply(q,n));
        }
    }
    var sumP=vec3f(0.);
    var sumN=vec3f(0.);
    var total=0.;
    for(var i=0u;i<4u;i++) {
        let w=v.weight[i];
        if w>0. && v.bone[i]<params.bones {
            let b=palette[v.bone[i]];
            sumP+=(rotate(b,p)+translation(b))*w;
            sumN+=rotate(b,n)*w;
            total+=w;
        }
    }
    if total>1e-6{return Output(sumP/total,sumN);}
    return Output(p,sumN);
}
@compute @workgroup_size(128)
fn skin(@builtin(global_invocation_id) index:vec3u){
    let i=index.x;
    if i>=params.count{return;}
    let v=rest[i];
    var p=v.p.xyz;
    var uv=v.uv;
    for(var k=v.span.x;k<v.span.y;k++){
        let delta=bitcast<vec4f>(offsets[k]);
        let lookup=offsets[k].w;
        let w=weights[lookup & 0x3fffffffu];
        if abs(w)<1e-6{continue;}
        switch lookup>>30u {
            case 0u:{p+=delta.xyz*w;}
            case 1u:{uv=vec4f(uv.xy+delta.xy*w,uv.zw);}
            default:{uv=vec4f(uv.xy,uv.zw+delta.xy*w);}
        }
    }
    let point=deform(v,p);
    var normal=point.normal;
    if v.span.z!=3u {
        let squared=dot(normal,normal);
        if squared>1e-12 && squared<3.402823e38{normal/=sqrt(squared);}else{normal=v.n.xyz;}
    }
    let at=i*7u;
    vertex[at]=point.pos.x;
    vertex[at+1u]=point.pos.y;
    vertex[at+2u]=point.pos.z;
    vertex[at+3u]=normal.x;
    vertex[at+4u]=normal.y;
    vertex[at+5u]=normal.z;
    vertex[at+6u]=params.opacity;
    if v.span.w!=0u {
        let s=i*6u;
        surface[s]=uv.x;
        surface[s+1u]=uv.y;
        surface[s+2u]=uv.z;
        surface[s+3u]=uv.w;
    }
}
