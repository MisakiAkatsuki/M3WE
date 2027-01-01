struct Camera {
    world_to_clip: mat4x4f,
    eye: vec4f, // xyz: eye, w: authored MMD edge unit in world space
    light_ray: vec4f,
    light_color: vec4f,
    right: vec4f,
    up: vec4f,
    world_to_shadow: mat4x4f,
    shadow_params: vec4f,
    matte_ids: vec4f,
    sources: array<vec4f, 7>,
    colors: array<vec4f, 7>,
    light_count: vec4u,
    // xy: effective output including overscan, z: minimum ink footprint,
    // w: output pixels per world unit at unit view depth.
    output_pixels: vec4f,
    ray_window: vec4f,
    sampling: vec2u,
    ground_projection: vec2f,
};

struct Material {
    diffuse: vec4f,
    ambient: vec4f,
    specular: vec4f,
    accessory: vec4f,
    tint:vec4f,
    sphere_tint:vec4f,
    toon_tint:vec4f,
    edge_color:vec4f,
    flags:vec4f,
    tint_add:vec4f,
    sphere_add:vec4f,
    toon_add:vec4f,
    // Close-up width multiplier, facial depth, explicit ink colour, MMD width.
    outline:vec4f,
    // Projected model shadow: edge width multiplier and edge colour alpha.
    ground:vec4f,
};

@group(0) @binding(0) var<uniform> camera: Camera;
@group(0) @binding(1) var linear_repeat: sampler;
@group(1) @binding(0) var<uniform> material: Material;
@group(1) @binding(1) var paint: texture_2d<f32>;
@group(1) @binding(2) var<uniform> stroke_origin: vec4f;
@group(1) @binding(3) var sphere_map: texture_2d<f32>;
@group(1) @binding(4) var toon: texture_2d<f32>;
@group(2) @binding(0) var shadow_map: texture_depth_2d;
@group(2) @binding(1) var shadow_compare: sampler_comparison;
@group(2) @binding(2) var distant_shadow: texture_depth_2d;
@group(2) @binding(3) var ray_result: texture_2d<u32>;

struct AtlasVertex {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
    @location(1) @interpolate(flat) plane: u32,
};
@vertex fn atlas_vertex(@builtin(vertex_index) i:u32, @builtin(instance_index) plane:u32) -> AtlasVertex {
    let uv = vec2f(f32((i<<1u)&2u), f32(i&2u));
    return AtlasVertex(vec4f(uv*vec2f(2.,-2.)+vec2f(-1.,1.),0.,1.),uv,plane);
}
// Store premultiplied paint. Transparent texels at a ribbon or leaf
// must not tint the reflected colour of their opaque neighbours.
fn atlas_tap(uv:vec2f, level:f32) -> vec4f {
    let paint_sample=textureSampleLevel(paint,linear_repeat,uv,level);
    return vec4f(paint_sample.rgb*paint_sample.a,paint_sample.a);
}
@fragment fn atlas_fragment(v:AtlasVertex) -> @location(0) vec4f {
    let texel_size=vec2f(textureDimensions(paint));
    let extent=fwidth(v.uv);
    // Ramp and sphere maps are colour inputs. Their alpha must never cut
    // holes into the silhouette or premultiply the reflected material.
    if v.plane==1u {
        return vec4f(read_ramp(v.uv.y, 0.5/f32(textureDimensions(toon).y)), 1.);
    }
    if v.plane==2u {
        let pad=vec2f(0.5)/vec2f(textureDimensions(sphere_map));
        let uv=clamp(v.uv,pad,vec2f(1.)-pad);
        return vec4f(textureSampleLevel(sphere_map,linear_repeat,uv,0.).rgb, 1.);
    }
    let ratio=max(extent.x*texel_size.x,extent.y*texel_size.y);
    if ratio<=1.001 {return atlas_tap(v.uv,0.);}
    let level=max(0.,log2(0.5*ratio));
    let delta=0.25*extent*step(vec2f(1.001),extent*texel_size);
    let other=vec2f(delta.x,-delta.y);
    return 0.25*(atlas_tap(v.uv-delta,level)+atlas_tap(v.uv+delta,level)
                +atlas_tap(v.uv-other,level)+atlas_tap(v.uv+other,level));
}

struct Vertex {
    @location(0) position: vec3f,
    @location(1) normal: vec3f,
    @location(2) uv: vec2f,
    @location(3) opacity: f32,
    @location(4) extra_uv:vec2f,
    @location(5) edge_scale:f32,
    @location(6) lip_radius:f32,
    @location(7) occlusion:f32,
};

struct Surface {
    @builtin(position) clip: vec4f,
    @location(0) position: vec3f,
    @location(1) normal: vec3f,
    @location(2) uv: vec2f,
    @location(3) opacity: f32,
    @location(4) extra_uv:vec2f,
    @location(5) cosine:f32,
    @location(6) mouth_detail:f32,
    @location(7) occlusion:f32,
    @location(8) @interpolate(flat) first_index:u32,
    @location(9) mmd_highlight:f32,
};

@vertex fn model(v: Vertex, @builtin(instance_index) first:u32) -> Surface {
    let normal = select(v.normal, unit_normal(v.normal), camera.shadow_params.z < 0.5);
    let cosine = saturate(dot(-camera.light_ray.xyz, normal));
    // MMD interpolates the reflection intensity between vertices, like the diffuse cosine.
    var highlight = 0.;
    if camera.shadow_params.z < 0.5 && material.specular.w > 0. && any(material.specular.rgb > vec3f(0.)) {
        let h = unit_normal(camera.eye.xyz - v.position) - camera.light_ray.xyz;
        highlight = pow(saturate(dot(unit_normal(v.normal), unit_normal(h))), material.specular.w);
    }
    return Surface(camera.world_to_clip * vec4f(v.position, 1), v.position, normal, v.uv, v.opacity, v.extra_uv, cosine,
        select(0.,1.,v.lip_radius!=0.), v.occlusion, first, highlight);
}

// Four rotated pairs cover both axes without a screen-space noise pattern.
// Reuse the hardware bilinear depth comparison for the sub-texel weights.
const shadows_disk = array<vec2f, 8>(
    vec2f(0.146, 0.353), vec2f(-0.146,-0.353),
    vec2f(-0.537, 0.223),vec2f(0.537,-0.223),
    vec2f(0.748, 0.310), vec2f(-0.748,-0.310),
    vec2f(-0.359, 0.866),vec2f(0.359,-0.866));

// The light camera in MMD has a varying W. The receiver reads a filtered
// depth, then evaluates one visibility value (not filtered comparisons).
fn mmd_visibility(world: vec3f) -> f32 {
    let clip=camera.world_to_shadow*vec4f(world,1.);
    if clip.w<=0. || any(abs(clip.xy)>vec2f(clip.w)) {return 1.;}
    let q=clip.xyz/clip.w;
    let uv=q.xy*vec2f(.5,-.5)+.5;
    let size=vec2i(textureDimensions(shadow_map));
    let p=uv*vec2f(size)-.5;
    let f=fract(p);
    let a=clamp(vec2i(floor(p)),vec2i(0),size-1);
    let b=clamp(vec2i(floor(p))+1,vec2i(0),size-1);
    let top=mix(textureLoad(shadow_map,a,0),textureLoad(shadow_map,vec2i(b.x,a.y),0),f.x);
    let bottom=mix(textureLoad(shadow_map,vec2i(a.x,b.y),0),textureLoad(shadow_map,b,0),f.x);
    let gap=q.z-mix(top,bottom,f.y);
    let contrast=select(1500.,8000.*uv.y,camera.shadow_params.x==2.);
    return saturate(1.3-gap*contrast);
}

fn directional_light(world: vec3f, facing: f32) -> f32 {
    if camera.shadow_params.x < 0.5 { return 1.0; }
    if (camera.sampling.y & 2u)!=0u {return mmd_visibility(world);}
    let p = (camera.world_to_shadow * vec4f(world, 1.0)).xyz;
    let edge = max(abs(p.x), abs(p.y));
    // A larger stage-only volume lets distant walls shade one another
    // without projecting a roof across the foreground dancer.
    if material.accessory.x > 0.5 && textureDimensions(distant_shadow).x > 1u {
        let forward = cross(camera.right.xyz, camera.up.xyz);
        let stage_distance = (dot(world,forward) - camera.light_ray.w) * (2.0 * camera.shadow_params.y);
        let distant_z = (p.z - 0.5) / 6.0 + 0.5;
        if stage_distance > 1.1 && edge < 5.98 && distant_z > 0.0 && distant_z < 1.0 {
            let size = f32(textureDimensions(distant_shadow).x);
            let uv = p.xy * vec2f(0.5,-0.5) / 6.0 + vec2f(0.5);
            let closest = textureLoad(distant_shadow,vec2i(uv * size),0);
            let blend = saturate((stage_distance-1.1)*2.0) * (1.0-smoothstep(1.3,2.7,(distant_z-closest)*12.0));
            let slope = sqrt(saturate(1.0-facing*facing))/max(0.15,abs(facing));
            let bias = (0.85+1.45*slope)/size;
            let radius = select(0.48,0.91,camera.shadow_params.w>0.5) / size;
            let a = vec2f(radius,radius);
            let b = vec2f(radius,-radius);
            let light = 0.25 * (textureSampleCompareLevel(distant_shadow,shadow_compare,uv-a,distant_z-bias)
                + textureSampleCompareLevel(distant_shadow,shadow_compare,uv+a,distant_z-bias)
                + textureSampleCompareLevel(distant_shadow,shadow_compare,uv-b,distant_z-bias)
                + textureSampleCompareLevel(distant_shadow,shadow_compare,uv+b,distant_z-bias));
            return mix(1.0,light,blend);
        }
    }
    if edge > 0.998 || p.z >= 1.0 || p.z <= 0.0 { return 1.0; }
    let uv = p.xy * vec2f(0.5, -0.5) + vec2f(0.5);
    // Linear depth comparisons average four taps in hardware. Increase
    // the receiver offset at grazing incidence to suppress self-acne.
    let offset = camera.shadow_params.y * (0.032 + 0.12 * (1.0 - abs(facing)));
    let depth = p.z - offset;
    let texel = 1.0 / f32(textureDimensions(shadow_map).x);
    if camera.shadow_params.w > 0.5 {
        // Find blockers on both sides of an edge. A single centre sample
        // makes the penumbra jump when the blocker leaves the centre.
        var thickness = 0.0;
        let dims = vec2f(textureDimensions(shadow_map));
        for (var i = 0u; i < 4u; i++) {
            let o = shadows_disk[i] * 4.0;
            let blocker = textureLoad(shadow_map, vec2i(clamp(uv * dims + o, vec2f(0.0), dims-vec2f(1.0))), 0);
            thickness += saturate((depth - blocker) / camera.shadow_params.y * 0.58);
        }
        let penumbra = select(2.7, 3.5, camera.shadow_params.z == 1.0);
        let radius = (1.08 + 0.25 * thickness * penumbra) * texel;
        var sum = 0.0;
        for (var i = 0u; i < 8u; i++) {
            sum += textureSampleCompareLevel(shadow_map, shadow_compare, uv + shadows_disk[i] * radius, depth);
        }
        return sum * 0.125;
    }
    // Match the crisp toon response, but give a diagonal shadow a full
    // bilinear footprint. This is a continuous 3x3 tent under motion.
    let a = vec2f(0.5, 0.5) * texel;
    let b = vec2f(a.x, -a.y);
    return 0.25 * (textureSampleCompareLevel(shadow_map, shadow_compare, uv + a, depth) +
        textureSampleCompareLevel(shadow_map, shadow_compare, uv - a, depth) +
        textureSampleCompareLevel(shadow_map, shadow_compare, uv + b, depth) +
        textureSampleCompareLevel(shadow_map, shadow_compare, uv - b, depth));
}

fn read_texel(uv:vec2f)->vec4f {
    return select(textureSample(paint,linear_repeat,uv),vec4f(1),material.flags.y>0.5);
}
struct WireVertex {
    @builtin(position) clip: vec4f,
    @location(0) @interpolate(flat) variant_id: u32,
};
struct WirePixel {
    @location(0) color: vec4f,
    @builtin(frag_depth) depth: f32,
};
@vertex fn wire_vertex(v: Vertex, @builtin(instance_index) variant_id: u32) -> WireVertex {
    return WireVertex(camera.world_to_clip * vec4f(v.position, 1.), variant_id);
}
@fragment fn wire(v: WireVertex) -> WirePixel {
    // Overlay ink and standalone wire colors in straight alpha. Depth is
    // replaced *after* clipping so near-plane crossings still clip correctly.
    let selected = (v.variant_id & 1u) != 0u;
    let ink = select(vec4f(0.134, 0.173, 0.236, 0.498), vec4f(0.131, 0.153, 0.226, 0.537), selected);
    let on_dark = select(vec4f(0.750, 0.860, 0.955, 0.784), vec4f(1., 0.807, 0.465, 0.894), selected);
    let on_light = select(vec4f(0.163, 0.245, 0.355, 0.790), vec4f(0.587, 0.207, 0.041, 0.928), selected);
    let lines = select(on_dark, on_light, v.variant_id >= 4u);
    return WirePixel(select(ink, lines, v.variant_id >= 2u), 0.);
}

// PMX texture-factor alpha controls how strongly the map affects the surface.
// Texture transparency, used for cutouts and mattes, remains independent.
fn tint(rgb:vec3f,factor:vec4f,add:vec4f,neutral:f32)->vec3f {
    return saturate(mix(vec3f(neutral),rgb*factor.rgb+add.rgb,saturate(factor.a+add.a)));
}
fn matte_color(alpha: f32) -> vec4f {
    let is_actor = camera.matte_ids.xyz == vec3f(material.accessory.y);
    return vec4f(select(vec3f(0.0), vec3f(1.0), is_actor), alpha);
}

// The receiver decides which channel is white. All visible objects still
// participate in coverage and depth, including those outside the mask.
fn shadow_channels(receiver: f32, actor: f32) -> vec3f {
    let ids = camera.matte_ids.xyz;
    return select(vec3f(0), vec3f(1), (ids == vec3f(receiver)) | (ids == vec3f(actor)));
}
fn floor_color() -> vec3f {
    if camera.matte_ids.w > 0.5 { return shadow_channels(1.0,1.0); }
    return vec3f(camera.right.w);
}

// At full resolution this is a separable 1:2:1 kernel. Each of the four
// light strata contributes exactly one quarter on a continuous surface.
fn resolve_weight(offset:vec2f)->f32 {
    let w=saturate(vec2f(1.5)-abs(offset));
    return w.x*w.y;
}
fn ray_sample(v:Surface, z:f32, gradient:vec2f) -> vec4u {
    let dims=textureDimensions(ray_result);
    let scale=vec2f(dims)/vec2f(camera.light_count.zw)*camera.ray_window.xy;
    let coord=v.clip.xy*scale+camera.ray_window.zw*vec2f(dims);
    if any(coord<vec2f(0.)) || any(coord>=vec2f(dims)) {
        return vec4u(0u,0u,0xffffffffu,0xffffffffu);
    }
    let px=min(vec2i(coord),vec2i(dims)-1);
    let delta=coord-(vec2f(px)+0.5);
    let data=textureLoad(ray_result,px,0);
    // Predict the depth at each ray centre. On a grazing surface (notably
    // the stage floor) the depth may change rapidly even within one pixel.
    let slope=gradient/scale;
    let tolerance=max(0.008,0.0008*abs(z));
    let plane=z-dot(delta,slope);
    // Match the one-based actor as well as view depth. This keeps the
    // floor reflection out of a foot even if the two surfaces touch.
    let actor=u32(material.accessory.y)&0xffffu;
    let center_z=unpack2x16float(data.y&0x7fffu).x;
    let valid=(data.y>>16u)==actor && data.y!=0xffffffffu && center_z>0. &&
        abs(center_z-plane)<=tolerance+0.05*abs(plane-z);
    let soft=(camera.light_count.y&8u)!=0u;
    let reduced=any(dims!=camera.light_count.zw) || any(camera.ray_window.xy!=vec2f(1.));
    let glossy=(data.y&0x8000u)!=0u;
    if valid && !soft && !reduced && !glossy {return data;}
    var wsum=0.;
    var reflected_weight=0.;
    var first=vec4f(0.);
    var second=vec4f(0.);
    var reflection=vec4f(0.);
    for(var y=-1;y<=1;y++){
        for(var x=-1;x<=1;x++){
            let at=px+vec2i(x,y);
            if any(at<vec2i(0)) || any(at>=vec2i(dims)) {continue;}
            let tap=textureLoad(ray_result,at,0);
            if (tap.y>>16u)!=actor || tap.y==0xffffffffu {continue;}
            if valid && ((tap.y^data.y)&0x8000u)!=0u {continue;}
            let depth=unpack2x16float(tap.y&0x7fffu).x;
            let offset=vec2f(f32(x),f32(y))-delta;
            let dz=dot(slope,offset);
            if depth<=0. || abs(depth-z-dz)>tolerance+0.05*abs(dz) {continue;}
            let weight=resolve_weight(offset);
            wsum+=weight;
            first+=unpack4x8unorm(tap.z)*weight;
            second+=unpack4x8unorm(tap.w)*weight;
            // Treat missed reflection rays as zero coverage, not black hits.
            let r=unpack4x8unorm(tap.x);
            // The light strata need the whole neighbourhood. Reflection
            // rays have already integrated a pixel footprint, so using the
            // same wide kernel twice would soften fine rails during playback.
            // Retain a small contribution from the other diagonal pair.
            let tent=saturate(1.-abs(offset));
            let mirror_weight=select(weight,mix(weight,4.*tent.x*tent.y,0.78),reduced);
            reflection+=vec4f(r.rgb*r.a,r.a)*mirror_weight;
            reflected_weight+=mirror_weight;
        }
    }
    if wsum<1e-5 {return vec4u(0u,0u,0xffffffffu,0xffffffffu);}
    var resolved=reflection/max(1.e-6,reflected_weight);
    if valid && glossy && !reduced && f32(camera.light_count.w)<=1.5*camera.output_pixels.y {
        // Native-size offline mirrors already integrate four positions
        // within a pixel. Preserve detail in railings and specular lights.
        let center=unpack4x8unorm(data.x);
        resolved=mix(vec4f(center.rgb*center.a,center.a),resolved,0.38);
    }
    let color=resolved.rgb/max(resolved.a,1e-5);
    let mirror=pack4x8unorm(vec4f(color,resolved.a));
    if valid && !soft && !reduced {return vec4u(mirror,data.yzw);}
    return vec4u(mirror,data.y,pack4x8unorm(first/wsum),pack4x8unorm(second/wsum));
}
fn light_visibility(ray:vec4u,index:u32) -> f32 {
    let packed = select(ray.z,ray.w,index>=4u);
    return f32((packed >> ((index%4u)*8u)) & 255u)/255.0;
}
fn key_visibility(ray:vec4u,p:vec3f,d:f32) -> f32 {
    if (camera.light_count.y & 2u) != 0u {return light_visibility(ray,0u);}
    return directional_light(p,d);
}
fn shadow_coverage(ray:vec4u,p:vec3f,d:f32) -> f32 {
    let key=key_visibility(ray,p,d);
    if (camera.light_count.y & 2u) == 0u {return 1.-key;}
    // Combine only the contribution of lights that can actually cast.
    let luma=vec3f(0.2126,0.7152,0.0722);
    var weight=max(0.,dot(camera.light_color.rgb,luma));
    var lost=weight*(1.-key);
    for(var i=0u;i<camera.light_count.x;i++){
        let source=camera.sources[i];
        if source.w>2.5 {continue;}
        var energy=max(0.,dot(camera.colors[i].rgb,luma));
        if source.w>1.5 {
            let delta=source.xyz-p;
            energy/=1.+0.01*dot(delta,delta);
        }
        weight+=energy;
        lost+=energy*(1.-light_visibility(ray,i+1u));
    }
    return lost/max(weight,0.00001);
}
struct RayPlane {
    @location(0) color:vec4f,
    @builtin(frag_depth) depth:f32,
};
@fragment fn ray_floor(v:AtlasVertex) -> RayPlane {
    let dims = textureDimensions(ray_result);
    let uv=v.position.xy/vec2f(camera.light_count.zw)*camera.ray_window.xy+camera.ray_window.zw;
    if any(uv<vec2f(0.)) || any(uv>=vec2f(1.)) {discard;}
    let coord=uv*vec2f(dims);
    let px=min(vec2i(coord),vec2i(dims)-1);
    let data=textureLoad(ray_result,px,0);
    if data.y!=0xffffffffu { discard; }
    let p=camera.world_to_clip*vec4f(bitcast<f32>(data.z),0.,bitcast<f32>(data.w),1.);
    var coverage=bitcast<f32>(data.x);
    if (camera.light_count.y & 8u)!=0u || any(dims!=camera.light_count.zw) || any(camera.ray_window.xy!=vec2f(1.)) {
        var total=0.;
        var sum=0.;
        for(var y=-1;y<=1;y++){
            for(var x=-1;x<=1;x++){
                let at=px+vec2i(x,y);
                if any(at<vec2i(0)) || any(at>=vec2i(dims)) {continue;}
                let tap=textureLoad(ray_result,at,0);
                if tap.y!=0xffffffffu {continue;}
                let weight=resolve_weight(vec2f(at)+0.5-coord);
                total+=weight;
                sum+=bitcast<f32>(tap.x)*weight;
            }
        }
        coverage=sum/max(total,1e-5);
    }
    let density=coverage*camera.up.w;
    if density<=0. || p.w<=0. || p.z>p.w || p.z<0. {discard;}
    return RayPlane(vec4f(floor_color(),density),p.z/p.w);
}
fn surface_color(base:vec3f,alpha:f32,ray:vec4u) -> vec4f {
    let reflected = unpack4x8unorm(ray.x);
    return vec4f(mix(base,reflected.rgb,reflected.a),alpha);
}
fn read_ramp(y: f32, pad: f32) -> vec3f {
    return textureSampleLevel(toon,linear_repeat,vec2f(0.5,clamp(y,pad,1.0-pad)),0.0).rgb;
}

fn unit_normal(n:vec3f) -> vec3f {
    return n * inverseSqrt(max(dot(n,n),1e-12));
}
fn apply_sphere(diffuse:vec3f, mode:f32, n:vec3f, extra_uv:vec2f) -> vec3f {
    if mode <= 0.0 { return diffuse; }
    // Sphere maps follow the view-space normal, independently of the
    // diffuse UVs. Clamp within the edge texels of the reflection map.
    let direction = vec2f(dot(n, camera.right.xyz), -dot(n, camera.up.xyz));
    let pad = vec2f(0.5) / vec2f(textureDimensions(sphere_map));
    let uv = clamp(direction * 0.5 + vec2f(0.5), pad, vec2f(1.0) - pad);
    let sample_color = textureSampleLevel(sphere_map, linear_repeat, select(uv,extra_uv,mode>2.5), 0.0).rgb;
    let additive = mode > 1.5 && mode < 2.5;
    let reflection = tint(sample_color,material.sphere_tint,material.sphere_add,select(1.0,0.0,additive));
    return select(diffuse * reflection, diffuse + reflection, additive);
}
@fragment fn shade(v: Surface) -> @location(0) vec4f {
    // Derivatives must be taken before any alpha or material divergence.
    let du = dpdx(v.uv);
    let dv = dpdy(v.uv);
    let n = unit_normal(v.normal);
    let l = -camera.light_ray.xyz;
    let d = dot(n, l);
    let footprint_d = clamp(0.5 * fwidth(d), 0.0001, 0.16);
    return shade_body(v,du,dv,n,l,d,footprint_d,read_texel(v.uv));
}
fn shade_body(v:Surface,du:vec2f,dv:vec2f,n:vec3f,l:vec3f,d:f32,footprint_d:f32,texel:vec4f) -> vec4f {
    var view_z=0.;
    var gradient=vec2f(0.);
    if camera.light_count.y!=0u {
        view_z=dot(v.position-camera.eye.xyz,cross(camera.right.xyz,camera.up.xyz));
        gradient=vec2f(dpdx(view_z),dpdy(view_z));
    }
    let style = camera.shadow_params.z;
    // Match the live renderer's cutoff, including a single 8-bit alpha
    // level. Matte and beauty passes must cover the same pixels.
    let alpha = saturate(texel.a * material.diffuse.a * v.opacity);
    if alpha < 0.003 { discard; }
    var ray = vec4u(0u,0u,0xffffffffu,0xffffffffu);
    if camera.light_count.y != 0u {ray=ray_sample(v,view_z,gradient);}
    if camera.matte_ids.w > 0.5 {
        let receiver = select(2.0,1.0,abs(material.accessory.x) > 0.5);
        if material.ambient.w < 0.0 || material.accessory.w < 0.5 { return vec4f(0,0,0,alpha); }
        let coverage = shadow_coverage(ray,v.position,d);
        return vec4f(shadow_channels(receiver,material.accessory.y+2.0) * saturate(coverage),alpha);
    }
    if camera.matte_ids.x > 0.0 {
        return matte_color(alpha);
    }
    let mode = material.ambient.w;
    if mode < 0.0 {
        let color = material.ambient.rgb + material.diffuse.rgb * (camera.light_color.rgb + vec3f(v.cosine - 0.3));
        return surface_color(texel.rgb * saturate(color), alpha,ray);
    }
    // Minifying the lip crease pulls unrelated skin colors across the UV
    // seam. Restore the original bilinear color only around mouth vertices.
    // Keep coverage identical to the shadow, matte and outline passes.
    var paint_color = texel.rgb;
    // A live switch can retain all mips while the sampler uses only level
    // zero. Match a fresh base-level upload in that case.
    if camera.sampling.x == 0u && v.mouth_detail > 0.0 && material.flags.y < 0.5 && textureNumLevels(paint) > 1u {
        // Integrate a single screen pixel, not an isotropic atlas mip.
        // A lone level-zero tap can miss the centre of a thin lip at distance.
        let dims = vec2f(textureDimensions(paint));
        let footprint = max(length(du * dims), length(dv * dims));
        var detail: vec4f;
        if footprint > 1.0 {
            let shift = 0.25 * smoothstep(1.0, 2.0, footprint);
            let a = (du + dv) * shift;
            let b = (du - dv) * shift;
            detail = 0.25 * (
                textureSampleLevel(paint, linear_repeat, v.uv + a, 0.0) +
                textureSampleLevel(paint, linear_repeat, v.uv - a, 0.0) +
                textureSampleLevel(paint, linear_repeat, v.uv + b, 0.0) +
                textureSampleLevel(paint, linear_repeat, v.uv - b, 0.0));
        } else {
            detail = textureSampleLevel(paint, linear_repeat, v.uv, 0.0);
        }
        paint_color = mix(paint_color, detail.rgb, saturate(v.mouth_detail) * detail.a);
    }
    let texture_color = select(tint(paint_color, material.tint, material.tint_add, 1.0),vec3f(1),material.flags.y>0.5);
    // The main directional source drives the toon ramp. Extra lights
    // contribute diffuse fill with their own DXR visibility.
    var fill = vec3f(0.);
    for (var i = 0u; i < camera.light_count.x; i++) {
        let source = camera.sources[i];
        var factor = 1.0;
        if source.w < 1.5 {
            factor = saturate(dot(n, -source.xyz) * inverseSqrt(max(dot(source.xyz, source.xyz), 0.000001)));
        } else if source.w < 2.5 {
            let delta = source.xyz - v.position;
            let dist2 = max(dot(delta, delta), 0.000001);
            factor = saturate(dot(n, delta) * inverseSqrt(dist2)) / (1.0 + dist2 * 0.01);
        }
        if (camera.light_count.y & 2u) != 0u && material.accessory.w>0.5 {
            factor*=light_visibility(ray,i+1u);
        }
        fill += camera.colors[i].rgb * factor;
    }
    let eye = normalize(camera.eye.xyz - v.position);
    let h = eye + l;
    let half_vector = h * inverseSqrt(max(dot(h,h),1e-12));
    let object_ss = (camera.sampling.y & 2u)!=0u && material.accessory.w>0.5;
    // Reflection coordinates come from the transformed normal at each
    // vertex. Renormalizing it here bends the highlights on long triangles.
    let sphere_normal = select(n, v.normal, style<0.5);
    var visibility = select(1.0, key_visibility(ray,v.position,d), material.accessory.w>0.5);
    if object_ss && material.flags.w>0.5 {
        visibility = min(visibility, saturate(3.*dot(v.normal,l)));
    }
    var highlight = v.mmd_highlight;
    if style > 0.5 || object_ss {
        highlight = pow(saturate(dot(n, half_vector)), max(0.00001, material.specular.w));
    }
    var shine = material.specular.rgb * highlight * visibility * camera.light_color.rgb * step(0.00001,material.specular.w);
    if material.flags.w < 0.5 && material.accessory.x > 0.5 {
        // In the live X pass the interpolated cosine is independent of RGB.
        // Keep the emissive term and clamp only after adding the light.
        // Preserve animated additive lamps and screens. Only light the
        // opaque diffuse part of a stage; do not tint emissive terms.
        var shape = v.cosine * visibility - 0.3;
        if style>0.5 && material.diffuse.a>=0.999 {
            if style<1.5 {shape = mix(shape,smoothstep(-0.38,0.94,d)*visibility*0.81-0.20,0.55);}
            else {shape = mix(shape,saturate(d)*visibility*0.98-0.39+0.12*n.y,0.76);}
        }
        let direct = camera.light_color.rgb + fill + vec3f(shape);
        let color = material.ambient.rgb + material.diffuse.rgb * direct;
        let base = apply_sphere(saturate(color) * texture_color,mode,sphere_normal,v.extra_uv);
        return surface_color(saturate(base + shine), alpha,ray);
    }
    let band = smoothstep(0.13-footprint_d,0.13+footprint_d,d);
    var shade_color = vec3f(0.6,0.63,0.72);
    var lit = mix(shade_color,vec3f(1),band);
    if material.flags.x>0.5 {
        let pad = 0.5 / f32(textureDimensions(toon).y);
        let y = 0.5 - 0.5 * select(d, dot(v.normal,l), style<0.5);
        // The self-shadow pass blends the lit surface with the dark end
        // of the toon ramp once. A second ramp lookup would darken the rim.
        lit = select(read_ramp(y,pad),vec3f(1.),object_ss);
        if style>0.5 && 0.5 * footprint_d > pad {
            lit = 0.5 * lit + 0.25 * (read_ramp(y-footprint_d/3.0,pad)+read_ramp(y+footprint_d/3.0,pad));
        }
        // Filter colours, not ramp coordinates. Feeding fractional shadow
        // coverage into a two-colour ramp collapses PCF back to a hard step.
        shade_color = read_ramp(1.0,pad);
    }
    let ramp = tint(mix(shade_color,lit,visibility),material.toon_tint,material.toon_add,1.0);
    let albedo = saturate(material.diffuse.rgb * camera.light_color.rgb + material.ambient.rgb);
    var diffuse = albedo * texture_color * ramp;
    if material.flags.w < 0.5 {
        let direct = vec3f(0.17) + camera.light_color.rgb * (0.5 + max(d,0.0)*visibility);
        diffuse = saturate(material.ambient.rgb + material.diffuse.rgb * direct) * texture_color;
    }
    if style > 0.5 {
        let falloff = 1.0 - saturate(abs(dot(n,eye)));
        let rim_light = falloff * falloff * saturate(d + 0.4) * visibility;
        let bounce = albedo * texture_color;
        if style < 1.5 {
            // Broad fill, retaining a hint of the artist's painted shadow.
            let wrapped = smoothstep(-0.40,0.78,d) * (0.23 + 0.77 * visibility);
            let key = mix(vec3f(0.84,0.85,0.91), vec3f(1.07,1.045,1.016),wrapped);
            diffuse = mix(diffuse,bounce*key,0.76);
            shine = shine*0.68 + bounce * (0.16 * rim_light);
        } else {
            // Diffuse irradiance and a broad grazing lobe. Keep authored
            // metallic sphere maps, emissive elements and local lights.
            let sky = saturate(n.y*0.5 + 0.5);
            // The PMD colours are display-referred. A linear-light factor
            // here otherwise over-darkens the eye sockets and jaw.
            let ambient = mix(vec3f(0.54,0.48,0.49),vec3f(0.73,0.765,0.835),sky);
            let irradiance = saturate((d + 0.16)/1.16) * visibility;
            let key = material.diffuse.rgb * camera.light_color.rgb * texture_color;
            let lit_surface = bounce * ambient + key * irradiance * 0.66;
            diffuse = mix(diffuse,lit_surface,0.92);
            let gloss = pow(saturate(dot(n,half_vector)),32.0) * irradiance;
            shine = shine*0.86 + camera.light_color.rgb * (bounce*0.18*rim_light + vec3f(0.11*gloss));
        }
    }
    diffuse += material.diffuse.rgb * texture_color * fill;
    diffuse *= 1.0 - 0.38 * saturate(v.occlusion);
    diffuse = apply_sphere(diffuse,mode,sphere_normal,v.extra_uv);
    return surface_color(saturate(diffuse + shine), alpha,ray);
}

// The map pass intentionally samples one visible surface at the output
// pixel centre. Outlines, floor decals and antialiasing must not invent
// intermediate object identifiers, UVs, or a depth between two surfaces.
struct MapVertex {
    @builtin(position) clip:vec4f,
    @location(0) position:vec3f,
    @location(1) normal:vec3f,
    @location(2) uv:vec2f,
    @location(3) opacity:f32,
    @location(4) @interpolate(flat) kind:u32,
    @location(5) @interpolate(flat) slot:u32,
};
@vertex fn map_vertex(v:Vertex, @builtin(instance_index) id:u32)->MapVertex{
    let kind=id >> 24u;
    var clip=camera.world_to_clip * vec4f(v.position,1);
    var opacity=v.opacity;
    // Back-face instances share the object ID. Only the second instance
    // fills the unexpanded interior of an open surface such as a cuff.
    let slot = id & 0xffffffu;
    if kind==7u || kind==8u {
        let edge=outline_vertex(v,select(slot&1u,2u,kind==8u));
        clip=edge.clip;
        opacity*=edge.coverage;
    }
    return MapVertex(clip,v.position,v.normal,v.uv,opacity,min(kind,7u),select(slot,slot>>1u,kind==7u));
}
@vertex fn map_interior(v:Vertex, @builtin(instance_index) id:u32)->MapVertex{
    // The stencil already tests the expanded ink. Sample the actual wall,
    // without displacing its position or filling across a lip morph.
    let clip=camera.world_to_clip*vec4f(v.position,1.);
    let covered=v.edge_scale>0. && v.lip_radius==0.;
    let opacity=select(0.,v.opacity*material.edge_color.a,covered);
    return MapVertex(clip,v.position,-v.normal,v.uv,opacity,id>>24u,id&0xffffffu);
}
@fragment fn map_fragment(v: MapVertex)->@location(0) vec4f{
    let texel=read_texel(v.uv);
    var alpha=saturate(texel.a*material.diffuse.a*v.opacity);
    if v.kind==7u {alpha*=material.edge_color.a;}
    if alpha<0.003 { discard; }
    let n=v.normal*inverseSqrt(max(dot(v.normal,v.normal),0.00000001));
    let forward=cross(camera.right.xyz,camera.up.xyz);
    if v.kind==6u || v.kind==7u {
        // RG identifies the nearest item, B stores its own opacity. A
        // accumulates foreground coverage under partially covered ink.
        // An outline on top of hair must not reveal the blurred backdrop.
        return vec4f(f32(v.slot & 255u)/255., f32((v.slot>>8u)&255u)/255.,
            select(alpha,0.,v.kind==7u && material.accessory.x==0.),
            select(alpha,0.,material.accessory.x!=0.));
    }
    if v.kind==0u {
        let normal=vec3f(dot(n,camera.right.xyz),dot(n,camera.up.xyz),dot(n,-forward));
        return vec4f(normal, dot(v.position-camera.eye.xyz,forward));
    }
    if v.kind==1u {return vec4f(material.accessory.y,f32(v.slot),0,1);}
    if v.kind==2u {return vec4f(v.position,1);}
    if v.kind==3u {return vec4f(v.uv,0,1);}
    if v.kind==4u {return vec4f(n,1);}
    let color=select(tint(texel.rgb,material.tint,material.tint_add,1.),vec3f(1),material.flags.y>0.5);
    return vec4f(saturate(color*material.diffuse.rgb),alpha);
}

struct Silhouette {
    @builtin(position) clip: vec4f,
    @location(0) uv: vec2f,
    @location(1) opacity: f32,
};

@vertex fn cast_shadow(v: Vertex) -> Silhouette {
    var p=camera.world_to_shadow*vec4f(v.position,1.);
    if (camera.sampling.y & 2u)!=0u {
        p+=vec4f(vec2f(1.,-1.)*p.w*camera.shadow_params.y,0.,0.);
    }
    return Silhouette(p,v.uv,v.opacity);
}

@fragment fn cutout(v: Silhouette) {
    let a = read_texel(v.uv).a * material.diffuse.a * v.opacity;
    if a < 0.45 { discard; }
}

@fragment fn mmd_cutout(v: Silhouette) {
    if read_texel(v.uv).a * material.diffuse.a * v.opacity < 0.01 { discard; }
}

struct FarShadow {
    @builtin(position) clip: vec4f,
    @location(0) uv: vec2f,
    @location(1) opacity: f32,
    @location(2) facing: f32,
};
@vertex fn cast_distant(v: Vertex) -> FarShadow {
    let p = camera.world_to_shadow * vec4f(v.position, 1.0);
    let q = vec4f(p.xy / 6.0, (p.z - 0.5) / 6.0 + 0.5, 1.0);
    return FarShadow(q, v.uv, v.opacity, saturate(dot(-camera.light_ray.xyz, v.normal)));
}
@fragment fn cutout_distant(v: FarShadow) {
    let a = read_texel(v.uv).a * material.diffuse.a * v.opacity;
    if v.facing < 0.001 || a < 0.45 { discard; }
}

// Use the same expansion for beauty, actor IDs and mattes. For subpixel
// widths, use a footprint wide enough to cover a raster sample at a shallow
// angle and compensate with opacity. Model widths retain the inverted hull.
struct OutlineVertex { clip:vec4f, coverage:f32 };
fn stroke_unit() -> f32 {
    return select(camera.eye.w, distance(camera.eye.xyz, stroke_origin.xyz) * camera.ground_projection.x, stroke_origin.w>0.);
}
fn outline_vertex(v:Vertex,layer:u32)->OutlineVertex {
    let contour=layer==2u;
    let added_contour=contour && material.flags.z<0.;
    let edge_scale=select(v.edge_scale,1.,material.flags.z!=0. && v.edge_scale<=0.);
    let center=camera.world_to_clip*vec4f(v.position,1.);
    if edge_scale<=0. || center.w<=0. { return OutlineVertex(center,0.); }
    let normal=camera.world_to_clip*vec4f(v.normal,0.);
    let output_per_world=camera.output_pixels.w/center.w;
    // The supplemental contour at a moving jaw crosses a steep depth
    // discontinuity. Spread its coverage over at least one raster pixel.
    let moving=v.lip_radius!=0.;
    let inset=contour && moving;
    let floor_width=1.25*camera.output_pixels.y/max(1.,f32(camera.light_count.w));
    let min_width=select(camera.output_pixels.z,floor_width,inset);
    let style=camera.shadow_params.z;
    let style_scale=select(1.,select(0.77,0.42,style>1.5),style>0.5);
    let fixed_width=material.accessory.z<0.;
    let face=material.outline.y>0.;
    let base_width=0.026;
    let world_width=select(base_width*style_scale*material.accessory.z,
                           stroke_unit()*material.outline.w,material.outline.w>0.);
    let model_width=world_width*min(edge_scale,100.);
    // The two sides of a closed mouth can be closer than a pixel. Preserve
    // the authored extrusion on lip morphs so the inner wall cannot poke
    // through the painted line when the camera pulls back.
    if !fixed_width && contour && !added_contour && !moving {
        return OutlineVertex(center,0.);
    }
    if !fixed_width && layer==0u && moving && !face {
        var lip=camera.world_to_clip*vec4f(v.position+v.normal*model_width,1.);
        lip.z+=5e-6*lip.w;
        return OutlineVertex(lip,1.);
    }
    var model_px=model_width*output_per_world;
    if material.outline.x>0. {
        // A height-based shell can grow past the nose and lips in close-ups.
        // Limit a unit face stroke to 1/1000 of the output height before
        // applying the material, vertex and user scales, independent of MSAA.
        let pen=camera.output_pixels.y*0.001*material.outline.x;
        model_px=min(model_px,pen*min(edge_scale,100.));
    }
    let pixels=select(model_px,-material.accessory.z,fixed_width);
    if layer==1u {
        // A subpixel width changes the coverage of the strip outside the
        // silhouette, not of the unexpanded back face inside an open mesh.
        // Do not turn the closed lips or a disabled stroke into a solid cap.
        if pixels<=0. || moving || (!fixed_width && pixels>=min_width) {
            return OutlineVertex(center,0.);
        }
        if fixed_width && pixels>=min_width {
            return OutlineVertex(vec4f(0.,0.,-1.,1.),0.);
        }
        var inner=center;
        inner.z+=2.e-7*center.w;
        return OutlineVertex(inner,1.);
    }
    let extent=max(pixels,min_width);
    var width=select(extent,max(min_width,0.85*extent),contour);
    var coverage=pixels/extent;
    if moving {
        // Fade the supplementary hull only at tight bends, in output
        // pixels. Export supersampling must not change this decision.
        let radius=abs(v.lip_radius)*output_per_world;
        let room=smoothstep(3.85,6.1,radius);
        width=min(width,0.30*radius)*room;
        coverage*=room;
    }
    let forward=cross(camera.right.xyz,camera.up.xyz);
    let dz=camera.world_to_clip*vec4f(forward,0.);
    if added_contour {
        // Only add a silhouette to an unlined, one-sided sheet. Extruding
        // front-facing vertices would draw seams inside a layered face.
        var view=forward;
        if abs(dz.w)>0.5 { view=normalize(v.position-camera.eye.xyz); }
        let silhouette=1.-smoothstep(0.35,0.60,abs(dot(v.normal,view)));
        width*=silhouette;
        coverage*=silhouette;
    }
    var clip=center;
    var setback=0.55;
    if fixed_width || contour {
        // A normal pointing down the sight line has no stable screen direction.
        // Fade out its displacement instead of growing a spike at the pole.
        let tangent=(normal.xy-center.xy*(normal.w/center.w))*camera.output_pixels.xy;
        let floor_length=1.3*camera.output_pixels.w;
        let unit=tangent*inverseSqrt(max(dot(tangent,tangent),floor_length*floor_length));
        clip=vec4f(center.xy+unit*(2.*width*center.w)/camera.output_pixels.xy,center.zw);
        // Preserve the dark inside of open sleeves. A front-facing contour
        // with a larger setback fills only the gap between the projected
        // silhouette and the next surface (e.g. a chin over the neck).
        setback=0.65+width*select(1.1,2.85,contour);
        if added_contour {
            // Keep a model-space gap behind the painted surface. Fading
            // the line or zooming in on a fixed-width outline must not
            // pull it through overlapping pieces of the same face.
            let pen=-material.flags.z*base_width*output_per_world;
            setback=max(setback,4.*max(pen,extent));
        }
    } else {
        clip+=normal*(width/output_per_world);
        // Smooth normals at a tight crease can point into the camera and
        // pull a rear-facing triangle out through the visible surface.
        setback+=1.7*width*saturate(-dot(v.normal,forward));
    }
    if face {
        // At a fixed output width a moving jaw must still clear the neck.
        // Creases in front of it still need the full depth allowance.
        let depth=select(material.outline.y*output_per_world,0.,fixed_width && v.lip_radius<0.);
        setback=max(setback,max(depth,4.*extent));
    }
    // Convert locally to clip depth, including orthographic views. A
    // constant depth bias can bury the entire line at a distance.
    let slope=abs(dz.z-dz.w*(center.z/center.w));
    let guard=select(2.e-7,5.e-6,moving);
    clip.z+=max(guard*center.w,slope*(setback/output_per_world));
    return OutlineVertex(clip,coverage);
}
@vertex fn rim(v:Vertex, @builtin(instance_index) layer:u32)->Silhouette {
    let edge=outline_vertex(v,layer);
    return Silhouette(edge.clip,v.uv,v.opacity*material.edge_color.a*edge.coverage);
}

@fragment fn ink(v: Silhouette) -> @location(0) vec4f {
    let color = read_texel(v.uv);
    let a = color.a * material.diffuse.a * v.opacity;
    if a < 0.003 { discard; }
    if camera.matte_ids.w > 0.5 { return vec4f(0,0,0,a); }
    if camera.matte_ids.x > 0.0 {
        return matte_color(a);
    }
    if material.outline.z>0.5 { return vec4f(material.edge_color.rgb,a); }
    let ink_tint = select(0.0,select(0.29,0.39,camera.shadow_params.z>1.5),camera.shadow_params.z>0.5);
    let base = saturate(color.rgb * material.diffuse.rgb);
    return vec4f(mix(material.edge_color.rgb,base,ink_tint), a);
}

fn mmd_ground() -> bool {
    return camera.shadow_params.z < 0.5 && camera.shadow_params.w < 0.5 && material.accessory.x <= 0.;
}

// Expand the posed silhouette before projecting along the light.
// Use stencil to shade overlapping projections only once per pixel.
@vertex fn project_ground(v: Vertex) -> Silhouette {
    let ray = camera.light_ray.xyz;
    var pos = v.position;
    var height = 0.003;
    if mmd_ground() {
        pos += v.normal * (stroke_unit() * material.ground.x * clamp(v.edge_scale, 0., 100.));
        height = camera.ground_projection.y;
    }
    let projected = pos + ray * (pos.y / max(0.05, -ray.y));
    var clip = camera.world_to_clip * vec4f(projected.x, height, projected.z, 1);
    if mmd_ground() && (camera.sampling.y & 1u)==0u {
        // Only add the half pixel here if the camera did not already do so.
        clip += vec4f(vec2f(1., -1.) * clip.w / camera.output_pixels.xy, 0., 0.);
    }
    return Silhouette(clip, v.uv, v.opacity);
}

@fragment fn shade_ground(v: Silhouette) -> @location(0) vec4f {
    // In MMD even transparent paint casts the model's edge silhouette.
    if mmd_ground() {
        return vec4f(floor_color(), camera.up.w * material.ground.y * v.opacity);
    }
    let model = camera.shadow_params.z < 0.5 && material.accessory.x <= 0.;
    let a = read_texel(v.uv).a * select(material.diffuse.a, 1., model) * v.opacity;
    if a < 0.1 { discard; }
    return vec4f(floor_color(), camera.up.w * a);
}

// Modern ground shadows use a local XZ patch per actor. Camera motion does
// not change its resolution or the penumbra. The patch stores center XZ,
// width and the maximum height used by the nearest-blocker depth test.
struct FloorSpace {
    bounds: vec4f,
    plane: vec4f,
};
@group(1) @binding(6) var<uniform> floor_patch: FloorSpace;
@group(1) @binding(7) var floor_mask: texture_2d<f32>;
@group(1) @binding(8) var floor_linear: sampler;
struct GroundVertex {
    @builtin(position) pos: vec4f,
    @location(0) data: vec2f,
};

// The caster pass binds the actual surface at group 1. The blur and
// composite passes only need the patch, bound there instead.
@group(2) @binding(6) var<uniform> caster_patch: FloorSpace;
struct FloorCaster {
    @builtin(position) pos: vec4f,
    @location(0) data: vec2f,
    @location(1) uv: vec2f,
};
@vertex fn floor_blocker(v: Vertex) -> FloorCaster {
    let h = max(0.0, v.position.y);
    let xz = v.position.xz + camera.light_ray.xz * (h / max(0.1, -camera.light_ray.y));
    let xy = (xz - caster_patch.bounds.xy) * vec2f(2., -2.) / max(caster_patch.bounds.z, .00001);
    return FloorCaster(vec4f(xy, h / caster_patch.bounds.w, 1.), vec2f(h, v.opacity), v.uv);
}
@fragment fn floor_weights(v: FloorCaster) -> @location(0) vec2f {
    // A cut-out must not write depth where another surface can cast.
    let opacity = saturate(read_texel(v.uv).a * material.diffuse.a * v.data.y);
    if opacity < 0.003 { discard; }
    let height = saturate(v.data.x * caster_patch.plane.y);
    return vec2f(1. - height, height) * opacity;
}

@vertex fn floor_filter(@builtin(vertex_index) i: u32) -> GroundVertex {
    let uv = vec2f(f32((i << 1u) & 2u), f32(i & 2u));
    return GroundVertex(vec4f(uv * vec2f(2., -2.) + vec2f(-1., 1.), 0., 1.), uv);
}
fn filter_floor(uv: vec2f, axis: vec2f, first: bool) -> vec2f {
    // Adjacent taps at half-pixel offsets share a hardware-linear sample.
    let d = axis / vec2f(textureDimensions(floor_mask));
    let center = textureSampleLevel(floor_mask, floor_linear, uv, 0.).rg;
    let inner = textureSampleLevel(floor_mask, floor_linear, uv - d * 1.5, 0.).g
              + textureSampleLevel(floor_mask, floor_linear, uv + d * 1.5, 0.).g;
    let outer = textureSampleLevel(floor_mask, floor_linear, uv - d * 3.5, 0.).g
              + textureSampleLevel(floor_mask, floor_linear, uv + d * 3.5, 0.).g
              + textureSampleLevel(floor_mask, floor_linear, uv - d * 5.5, 0.).g
              + textureSampleLevel(floor_mask, floor_linear, uv + d * 5.5, 0.).g;
    var contact = center.r;
    if first {
        contact = (contact + textureSampleLevel(floor_mask, floor_linear, uv - d, 0.).r
                           + textureSampleLevel(floor_mask, floor_linear, uv + d, 0.).r) / 3.;
    }
    return vec2f(contact, (center.g + 2. * (inner + outer)) / 13.);
}
@fragment fn floor_first_x(v: GroundVertex) -> @location(0) vec2f {
    return filter_floor(v.data, vec2f(1., 0.), true);
}
@fragment fn floor_first_z(v: GroundVertex) -> @location(0) vec2f {
    return filter_floor(v.data, vec2f(0., 1.), true);
}
@fragment fn floor_second_x(v: GroundVertex) -> @location(0) vec2f {
    return filter_floor(v.data, vec2f(1., 0.), false);
}
@fragment fn floor_second_z(v: GroundVertex) -> @location(0) vec2f {
    return filter_floor(v.data, vec2f(0., 1.), false);
}
@vertex fn floor_quad(@builtin(vertex_index) i: u32) -> GroundVertex {
    let uv = vec2f(select(0., 1., i == 1u || i == 2u || i == 4u),
                   select(0., 1., i == 2u || i >= 4u));
    let xz = floor_patch.bounds.xy + (uv - 0.5) * floor_patch.bounds.z;
    return GroundVertex(camera.world_to_clip * vec4f(xz.x, floor_patch.plane.x, xz.y, 1.), uv);
}
@fragment fn floor_soft(v: GroundVertex) -> @location(0) vec4f {
    let weights = textureSampleLevel(floor_mask, floor_linear, v.data, 0.).rg;
    let opacity = camera.up.w * saturate(weights.r + weights.g);
    return vec4f(floor_color(), opacity);
}
