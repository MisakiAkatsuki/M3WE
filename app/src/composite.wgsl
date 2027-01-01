// Colour is graded in the same display space as MMD materials. All colour
// attachments between passes are premultiplied. Auxiliary maps never enter here.
override float_color: bool = false;
struct Params {
    // Operation, final blend + 1 (zero for intermediate passes), target, fix alpha.
    task: vec4i,
    a: vec4f, b: vec4f,
    // Opacity, radius in display pixels, output gate width and height / view.
    screen: vec4f,
    bg: vec4f, primary:vec4f, still:vec4f, plate:vec4f,
}

// Group-local counters limit contention on large flat areas of toon shading.
@group(0) @binding(6) var<storage,read_write> bins:array<atomic<u32>,384>;
var<workgroup> local_bins:array<atomic<u32>,384>;
@compute @workgroup_size(16,16)
fn histogram(@builtin(global_invocation_id) id:vec3u,@builtin(local_invocation_index) k:u32){
    if all(id.xy<textureDimensions(src)){
        let pixelColor=textureLoad(src,vec2i(id.xy),0);
        if pixelColor.a>0.{
            let v=vec3u(round(saturate(straight(pixelColor))*255.))/2u;
            atomicAdd(&local_bins[v.r],1u);
            atomicAdd(&local_bins[128u+v.g],1u);
            atomicAdd(&local_bins[256u+v.b],1u);
        }
    }
    workgroupBarrier();
    for(var i=k;i<384u;i+=256u){
        let count=atomicLoad(&local_bins[i]);
        if count>0u{atomicAdd(&bins[i],count);}
    }
}
@group(0) @binding(0) var<uniform> p:Params;
@group(0) @binding(1) var src:texture_2d<f32>;
@group(0) @binding(2) var base:texture_2d<f32>;
@group(0) @binding(3) var aux:texture_2d<f32>;
@group(0) @binding(4) var ids:texture_2d<f32>;
@group(0) @binding(5) var samp:sampler;
@group(0) @binding(7) var scene_depth:texture_depth_2d;

struct Vertex { @builtin(position) xy: vec4f, @location(0) uv: vec2f };
@vertex fn vs(@builtin(vertex_index) i:u32)->Vertex{
    let uv=vec2f(f32((i<<1u)&2u),f32(i&2u));
    return Vertex(vec4f(uv*vec2f(2.,-2.)+vec2f(-1.,1.),0.,1.),uv);
}

// The main draw already owns four colour/depth samples per pixel. After
// resolving the beauty image, rasterise the matte there and keep actor
// numbers discrete. Averaging RG as colours can select a different model.
@group(0) @binding(8) var object_samples:texture_multisampled_2d<f32>;
@group(0) @binding(9) var depth_samples:texture_depth_multisampled_2d;
struct ResolvedId {
    @location(0) id:vec4f,
    @builtin(frag_depth) depth:f32,
};
// A thin foreground outline can lie on its own opaque mesh. A zero
// blue component marks that case: use the accumulated foreground opacity.
// Resolve each sample independently before reducing the discrete IDs.
fn surface_id(t:vec4f)->vec4f {
    return vec4f(t.rg,select(t.b,t.a,t.b==0.),t.a);
}
// The expanded hull is shifted in depth to keep it behind the visible
// skin. Its silhouette still belongs to the lens plane of that skin.
// Test the adjacent samples of that model only. Leave an isolated stroke on its own plane.
fn contour_depth(at:vec2i, id:vec2f, z:f32)->f32 {
    let tolerance=0.025*min(z,1.-z)+5.e-7;
    var best=1.;
    let hi=vec2i(textureDimensions(depth_samples))-1;
    var neighbours=array<vec2i,4>(vec2i(0,1),vec2i(-1,0),vec2i(0,-1),vec2i(1,0));
    // Test all four orientations. The nearest sample of a neighbour can
    // still be part of the strip, even if that pixel also contains skin.
    // Extend the search only where the stroke is wider than one pixel.
    for (var ring=1;ring<=2;ring++) {
        for (var i=0;i<4;i++) {
            let p=clamp(at+ring*neighbours[i],vec2i(0),hi);
            for (var side=0;side<2;side++) {
                let sample_index=select(i,3-i,side==1);
                let tap=textureLoad(object_samples,p,sample_index);
                if tap.b>0. && all(tap.rg==id) {
                    let surface=textureLoad(depth_samples,p,sample_index);
                    if abs(surface-z)<=tolerance {best=min(best,surface);}
                }
            }
        }
        if best<1. {break;}
    }
    return min(z,best);
}
@fragment fn resolve_ids(v:Vertex)->ResolvedId {
    let at=vec2i(v.xy.xy);
    let a0=textureLoad(object_samples,at,0);
    let b0=textureLoad(object_samples,at,1);
    let c0=textureLoad(object_samples,at,2);
    let d0=textureLoad(object_samples,at,3);
    let a=surface_id(a0);
    let b=surface_id(b0);
    let c=surface_id(c0);
    let d=surface_id(d0);
    let ink=vec4<bool>(a0.b==0. && a0.a>0.,b0.b==0. && b0.a>0.,
                       c0.b==0. && c0.a>0.,d0.b==0. && d0.a>0.);
    let z=vec4f(textureLoad(depth_samples,at,0),textureLoad(depth_samples,at,1),
                textureLoad(depth_samples,at,2),textureLoad(depth_samples,at,3));
    let foreground=0.25*(a.a+b.a+c.a+d.a);
    // A fully covered surface is the common path. Use the median pair
    // for depth; a lone sample in the distance must not move the focus.
    if all(a.rg==b.rg)&&all(a.rg==c.rg)&&all(a.rg==d.rg) {
        let lo=min(z.xy,z.zw);
        let hi=max(z.xy,z.zw);
        var middle=0.5*(max(lo.x,lo.y)+min(hi.x,hi.y));
        if any(ink) {middle=contour_depth(at,a.rg,middle);}
        return ResolvedId(vec4f(a.rg,0.25*(a.b+b.b+c.b+d.b),foreground),middle);
    }
    var taps=array<vec4f,4>(a,b,c,d);
    // At a silhouette, favour a visible foreground model over the set.
    // Break a tie between models by covered area, then by view depth.
    var best=vec4f(0.);
    var score=-1.;
    var depth=1.;
    var stroke=false;
    for(var i=0u;i<4u;i++){
        let t=taps[i];
        var area=0.;
        for(var j=0u;j<4u;j++){
            area+=select(0.,taps[j].b,all(t.rg==taps[j].rg));
        }
        let rank=area+select(0.,5.,t.a>0.);
        if rank>score || (rank==score && z[i]<depth) {
            best=vec4f(t.rg,area*0.25,foreground);
            score=rank;
            depth=z[i];
            stroke=ink[i];
        }
    }
    if stroke {depth=contour_depth(at,best.rg,depth);}
    return ResolvedId(best,depth);
}

fn luminance(c:vec3f)->f32{return dot(c,vec3f(0.2126,0.7152,0.0722));}
// Floating-point targets carry light above display white into the FX chain.
// Coverage, unlike radiance, is always a fraction.
fn rgb_range(c:vec3f)->vec3f {
    if float_color {return c;}
    return saturate(c);
}
fn corrected_alpha(c:vec4f,fix:bool)->f32 {
    return saturate(select(c.a,max(c.a,max(c.r,max(c.g,c.b))),fix));
}
fn straight(c:vec4f)->vec3f {
    return rgb_range(c.rgb/max(c.a,0.00001));
}
fn amount(pos:vec2i,actor:i32)->f32{
    if actor == -1 {return 1.;}
    let id=surface_id(textureLoad(ids,pos,0));
    let index=i32(round(id.r*255.))+256*i32(round(id.g*255.))-1;
    // The nearest surface and the foreground behind a translucent
    // contour have separate coverages. Keep the stored ID unfiltered.
    if actor == -2 {return 1.-id.a;}
    return select(0.,id.b,index==actor);
}
// p.b = focus distance, depth falloff, exclusion mode, projection mode.
// Positive values are in front of the focal plane. Only that side
// spreads over nearby pixels; an out-of-focus wall stays behind a face.
fn signed_blur(pos:vec2i)->f32 {
    let z=textureLoad(scene_depth,pos,0);
    let near=p.bg.x;
    let far=p.bg.y;
    let distance=select(near*far/(near*z+far*(1.-z)),mix(near,far,z),p.b.w>1.5);
    let delta=p.b.x-distance;
    return sign(delta)*smoothstep(0.,max(p.b.y,0.1),abs(delta));
}
fn defocus(pos:vec2i)->f32{
    if p.b.w<0.5 {return 1.;}
    // In the last transparent pass the horizontal filter has already
    // reconstructed the radius, including samples outside the silhouette.
    if p.bg.z>1.5 {return textureLoad(ids,pos,0).g;}
    let signed_radius=signed_blur(pos);
    let local=abs(signed_radius);
    if p.bg.z<0.5 {return local;}
    let uv=(vec2f(pos)+0.5)/(2.*vec2f(textureDimensions(ids)));
    let reach=textureSampleLevel(ids,samp,uv,0.);
    // Transparent air has no focus distance of its own. Use the visible
    // surface nearby, keeping the silhouette of an in-focus face sharp.
    if p.bg.w>0.5 && textureLoad(scene_depth,pos,0)>=1. {
        return saturate(reach.g/max(reach.b,1./255.));
    }
    // At a depth step the average contains half of the near radius.
    let covered=max(local,min(1.,2.*reach.r-max(0.,signed_radius)));
    if p.bg.w>0.5 {return covered;}
    // The radius jumps at a depth edge even when *both* sides are well
    // out of focus. Join their footprints without pulling sharp details
    // into the blur (including the point of focus on the far surface).
    let mix_radius=smoothstep(1.,2.5,local*p.a.x)*smoothstep(0.05,0.5,reach.b);
    return mix(covered,saturate(reach.g/max(reach.b,1./255.)),mix_radius);
}
fn blur_mask(pos:vec2i)->f32{
    if p.b.z>2.5 {return amount(pos,p.task.z);}
    if p.b.z>1.5 {return 1.-amount(pos,i32(p.a.z));}
    if p.b.z>0.5 {return amount(pos,-2);}
    return 1.;
}
fn visible_blur_mask(pos:vec2i,alpha:f32)->f32 {
    let coverage=blur_mask(pos);
    // A partially covered foreground pixel may have only clear air
    // behind it. There is no background colour to replace in that case.
    if p.primary.z>0.5 && alpha<0.999 && alpha<=1.-coverage+1.5/255. {return 0.;}
    return coverage;
}
// Partially covered pixels already contain the foreground. Estimate the
// unfiltered colour on the selected side, so only its contribution changes.
// The bounds follow from c = coverage * selected + (1 - coverage) * other.
fn boundary_source(pos:vec2i, c:vec3f, coverage:f32, radius:f32)->vec4f {
    let hi=vec2i(textureDimensions(src))-1;
    var sum=vec4f(0.);
    var total=0.;
    for(var y=-1;y<=1;y++){
        for(var x=-1;x<=1;x++){
            if x==0 && y==0 {continue;}
            let at=clamp(pos+vec2i(x,y),vec2i(0),hi);
            if blur_mask(at)<0.999 {continue;}
            let value=textureLoad(src,at,0);
            let w=select(0.5,1.,x==0 || y==0)*value.a;
            sum+=w*vec4f(straight(value),defocus(at));
            total+=w;
        }
    }
    if total<1e-4 {return vec4f(c,radius);}
    let sample=sum/total;
    let lo=max(vec3f(0.),(c-(1.-coverage))/coverage);
    let hi_color=min(vec3f(1.),c/coverage);
    // Only bounded channels constrain the range of a mixed foreground.
    return vec4f(select(c,clamp(sample.rgb,min(lo,hi_color),hi_color),lo<=hi_color),sample.a);
}

fn grade(input_rgb:vec3f)->vec3f{
    if all(p.a==vec4f(0.)) && all(p.b.xy==vec2f(0.)) {return input_rgb;}
    let c=saturate(input_rgb);
    let ev=exp2(p.a.x*0.7);
    let v=select(c*ev,1.-pow(1.-c,vec3f(ev)),ev>1.)+(input_rgb-c)*ev;
    let m=4.*c*(1.-c)*(0.0044*p.a.w*(1.-c)+0.0039*p.a.z*c);
    let t=(0.12+min(c,1.-c)*0.7)*p.b.y*0.0053;
    let rgb=(v+m-0.45)*exp2(p.a.y*0.011)+0.45+t*vec3f(1.,0.14,-1.);
    return mix(vec3f(luminance(rgb)),rgb,1.+p.b.x*0.01);
}
fn slope(x:f32,y:f32)->f32{
    if x*y<=0.{return 0.;}
    return 2.*x*y/(x+y);
}
fn curve(v:f32)->f32{
    if v<0. || v>1. {return v;}
    let c=p.a.xyz*0.01;
    let d=vec4f(c.x,c.y-c.x,c.z-c.y,1.-c.z);
    let s=vec3f(slope(d.x,d.y),slope(d.y,d.z),slope(d.z,d.w));
    let i=min(3u,u32(v*4.));
    let t=v*4.-f32(i);
    let q=t*t;
    return ((2.*t-3.)*q+1.)*vec4f(0.,c)[i]+((t-2.)*q+t)*vec4f(d.x,s)[i]+
        ((3.-2.*t)*q)*vec4f(c,1.)[i]+(t-1.)*q*vec4f(s,d.w)[i];
}
fn lut1(c:vec3f,a:vec3f,b:vec3f,d:vec3f,e:vec3f,f:vec3f)->vec3f{
    let x=c*255.;
    return (a+(b-a)*saturate(x/64.)+(d-b)*saturate((x-64.)/64.)+
        (e-d)*saturate((x-128.)/64.)+(f-e)*saturate((x-192.)/63.))/255.;
}
// RGB24 stops are exactly representable in the effect's f32 uniform slots.
fn stop_rgb(x:f32)->vec3f {return unpack4x8unorm(u32(x)).bgr;}
fn look(input_rgb:vec3f,pos:vec2i,uv:vec2f)->vec3f {
    let style=i32(p.a.y);
    let frame=(uv-0.5)/p.screen.zw+0.5;
    var c=input_rgb;
    if style==17||style==18 {
        let shift=select(0.27,0.40,style==18);
        let delta=vec2f(p.screen.z/960.,0.);
        c.r=mix(c.r,straight(textureSampleLevel(src,samp,uv-delta,0.)).r,shift);
        c.b=mix(c.b,straight(textureSampleLevel(src,samp,uv+delta,0.)).b,shift);
    }
    let l=luminance(c);
    var m=0.;
    if p.bg.y>0.5 {m=1.-amount(pos,-2);}
    var t=l;
    var sat=p.bg.x;
    switch style {
      case 6: {t=mix(l*0.91,l+0.1*(1.-l),m); sat*=0.34+m*0.72;}
      case 8: {t=mix(l,round(l*5.)/5.,0.73);}
      case 12: {t=l*(0.86+0.13*m+0.14*smoothstep(0.859,0.992,l));}
      case 15: {t=mix(l*(0.6+0.4*smoothstep(0.808,0.992,l)),l,m); sat*=0.48+0.54*m;}
      case 16: {t=smoothstep(0.094,0.902,l);}
      default: {}
    }
    let x=saturate(t)*5.;
    var out=stop_rgb(p.a.z);
    out=mix(out,stop_rgb(p.a.w),saturate(x));
    out=mix(out,stop_rgb(p.b.x),saturate(x-1.));
    out=mix(out,stop_rgb(p.b.y),saturate(x-2.));
    out=mix(out,stop_rgb(p.b.z),saturate(x-3.));
    out=mix(out,stop_rgb(p.b.w),saturate(x-4.));
    out+=(c-vec3f(l))*sat;
    switch style {
      case 4: {out=mix(out,c,0.37);}
      case 6: {out=mix(out,c+vec3f(14.,8.,3.)/255.,m*0.7);}
      case 7: {out+=vec3f(23.,8.,-13.)/255.*m*smoothstep(-8./255.,52./255.,c.r-c.b);}
      case 13: {out+=vec3f(14.,5.,-21.)/255.*smoothstep(0.73,1.,l);}
      case 14: {out=mix(out,c+vec3f(13.,6.,3.)/255.,m*0.44);}
      case 15: {
        out=mix(out,vec3f(dot(c.rg,vec2f(0.99,0.05)),c.g*1.09,c.b*1.13),m*vec3f(0.92,0.95,0.95));
        out=mix(out,vec3f(226.,249.,255.)/255.,smoothstep(0.784,0.992,l)*(1.-m));
      }
      case 17: {out+=vec3f(12.,0.,0.)/255.+vec3f(0.,27.,-14.)/255.*saturate((c.b-c.r)*1.96);}
      case 18: {out+=vec3f(70.,16.,0.)/255.*exp(-max(0.,frame.x)*14.);}
      default: {}
    }
    return saturate(out);
}
fn lut(c:vec3f)->vec3f{
    switch i32(p.a.y){
      case 1:{return lut1(c,vec3f(2,3,17),vec3f(45,65,90),vec3f(114,148,159),vec3f(188,212,222),vec3f(247,253,255));}
      case 2:{return lut1(c,vec3f(12,5,28),vec3f(85,43,70),vec3f(170,104,116),vec3f(230,176,160),vec3f(255,247,206));}
      case 3:{return lut1(c,vec3f(32,30,44),vec3f(94,89,103),vec3f(153,145,151),vec3f(209,201,194),vec3f(250,247,232));}
      default:{return lut1(c,vec3f(13,14,25),vec3f(62,55,62),vec3f(140,129,124),vec3f(204,192,177),vec3f(249,245,227));}
    }
}
fn blend(a:vec3f,b:vec3f,mode:i32)->vec3f{
    switch mode {
      case 1: {return a+b-a*b;}
      case 2: {return rgb_range(a+b);}
      case 3: {return a*b;}
      case 4,6: {return select(2.*a*b,1.-2.*(1.-a)*(1.-b),select(a,b,mode==6)>=vec3f(0.5));}
      case 5: {
        let k=select(((16.*a-12.)*a+4.)*a,sqrt(max(a,vec3f(0.))),a>vec3f(0.25));
        return a+(2.*b-1.)*select(a*(1.-a),k-a,b>=vec3f(0.5));
      }
      case 7: {return max(a,b);}
      case 8: {return min(a,b);}
      case 9: {return abs(a-b);}
      default: {return b;}
    }
}
fn pixel(img:texture_2d<f32>,uv:vec2f,bright:bool)->vec4f{
    let x=textureSampleLevel(img,samp,uv,0.);
    if !bright{return x;}
    let t=p.a.x*0.01;
    return x*saturate((luminance(straight(x))-t+0.012)/max(0.02,1.-t));
}
// Keep the original highlight response for glow.
fn diffuse(img:texture_2d<f32>,uv:vec2f,delta:vec2f,bright:bool)->vec4f{
    var c=pixel(img,uv,bright);
    var sum=1.;
    for(var i=1;i<=6;i++){
        let x=f32(i);
        let w=exp(-x*x*0.098);
        c+=w*(pixel(img,uv+delta*x,bright)+pixel(img,uv-delta*x,bright));
        sum+=2.*w;
    }
    return c/sum;
}
// Integrate adjacent texels as a single bilinear fetch with their Gaussian
// centroid. Spacing thirteen taps farther apart leaves visible copies of thin
// lights and railings. Keep the original sigma, in pixels of the rendering.
fn lens_blur(img:texture_2d<f32>, uv:vec2f, axis:vec2f, spacing:f32)->vec4f {
    var c=textureSampleLevel(img,samp,uv,0.);
    let sigma=spacing*inverseSqrt(0.196);
    if sigma<0.28 { return c; }
    let pairs=min(48,i32(ceil(1.5*sigma)));
    let stride=max(1.,1.5*sigma/48.);
    let k=(-0.5*stride*stride)/(sigma*sigma);
    var sum=1.;
    for(var i=0;i<pairs;i++){
        let x=vec2f(f32(2*i+1),f32(2*i+2));
        let ab=exp(k*x*x);
        let w=ab.x+ab.y;
        let offset=axis*(stride*dot(ab,x)/max(1e-12,w));
        c+=w*(textureSampleLevel(img,samp,uv+offset,0.)+textureSampleLevel(img,samp,uv-offset,0.));
        sum+=2.*w;
    }
    return c/sum;
}
fn layer(uv:vec2f,coords:vec4f,img:texture_2d<f32>,opacity:f32)->vec4f{
    let st=(uv-coords.xy)*coords.zw+vec2f(0.5);
    if opacity<=0.||any(st<vec2f(0.))||any(st>vec2f(1.)){return vec4f(0.);}
    return textureSampleLevel(img,samp,st,0.)*opacity;
}
fn noise(v:vec2f)->f32{
    let xy=vec2u(floor(max(v,vec2f(0.))/p.a.y));
    var k=1u+xy.x+xy.y*65537u;
    k=(k^(k>>16u))*0x45d9f3bu;
    k=(k^(k>>16u))*0x45d9f3bu;
    return f32(k)/4294967296.-0.5;
}
// Integer coordinates and a scene-frame seed keep a paused pattern stable.
fn randomChannel(n:u32)->f32{
    let s=n*747796405u+2891336453u;
    let t=((s>>((s>>28u)+4u))^s)*277803737u;
    return f32((t>>22u)^t)/4294967296.-0.5;
}
fn digitalNoise(uv:vec2f,dim:vec2f)->vec3f{
    // Size is measured in pixels at 1080 lines, independent of overscan and supersampling.
    let gate=dim*p.screen.zw;
    let xy=bitcast<vec2u>(vec2i(floor(((uv-0.5)*dim+gate*0.5)*(1080./(gate.y*p.a.y)))));
    let n=xy.x+xy.y*65537u+u32(p.a.z)*0x9e3779b9u+u32(p.b.x)*0x85ebca6bu;
    let r=randomChannel(n);
    if p.a.w<0.5 { return vec3f(r); }
    return vec3f(r,randomChannel(n^0x68bc21ebu),randomChannel(n^0x02e5be93u));
}
@fragment fn fs(v:Vertex)->@location(0) vec4f{
    let pos=vec2i(v.xy.xy);
    let uv=v.uv;
    let op=p.task.x;
    if op==22 {
        let raw=textureSampleLevel(src,samp,(uv-0.5)*p.screen.zw+0.5,0.);
        return vec4f(raw.rgb,corrected_alpha(raw,p.task.w==1));
    }
    if op==23 {return vec4f(0.);}
    if op==12 {return vec4f(vec3f(amount(pos,p.task.z)),1.);}
    let orig=textureLoad(src,pos,0);
    if op==0{return orig;}
    // Both branches are premultiplied and use the very same input image.
    if op==15{return mix(orig,textureLoad(base,pos,0),p.screen.x);}
    let dim=vec2f(textureDimensions(src));
    let step=p.screen.y*dim.y*p.screen.w/3920.;
    if op==18 {
        let hi=vec2i(textureDimensions(scene_depth))-1;
        let b=2*pos;
        let near=vec4f(signed_blur(b),signed_blur(min(hi,b+vec2i(1,0))),
            signed_blur(min(hi,b+vec2i(0,1))),signed_blur(min(hi,b+vec2i(1))));
        // Retain sharp in-focus detail, even with very small lens offsets.
        let weight=smoothstep(vec4f(0.08),vec4f(0.30),near);
        let front=dot(near,weight)*0.25;
        if p.bg.w>0.5 {
            let alpha=vec4f(textureLoad(src,b,0).a,textureLoad(src,min(hi,b+vec2i(1,0)),0).a,
                textureLoad(src,min(hi,b+vec2i(0,1)),0).a,textureLoad(src,min(hi,b+vec2i(1)),0).a);
            return vec4f(front,0.25*dot(abs(near),alpha),0.25*dot(vec4f(1.),alpha),1.);
        }
        // Only out-of-focus samples take part in the common radius.
        // Accumulate their mass separately to avoid a sharp background
        // contracting the silhouette of a defocused foreground.
        let radii=abs(near);
        let soft=smoothstep(vec4f(1.),vec4f(2.5),radii*p.a.x);
        return vec4f(front,0.25*dot(radii,soft),0.25*dot(vec4f(1.),soft),1.);
    }
    if op==19 || op==20 {
        let axis=select(vec2f(0.,1./dim.y),vec2f(1./dim.x,0.),op==19);
        return lens_blur(src,uv,axis,step*0.90);
    }
    if op==17 {
        var weight=visible_blur_mask(pos,orig.a);
        if p.b.z>0.5 {
            // Keep antialiased edge colours out of the background filter.
            let hi=vec2i(dim)-1;
            weight=min(weight,blur_mask(min(hi,pos+vec2i(1,0))));
            weight=min(weight,blur_mask(min(hi,pos+vec2i(0,1))));
            weight=min(weight,blur_mask(max(vec2i(0),pos-vec2i(1,0))));
            weight=min(weight,blur_mask(max(vec2i(0),pos-vec2i(0,1))));
        }
        return orig * (weight*defocus(pos));
    }
    if op==21 {
        let r=defocus(pos);
        let row=lens_blur(src,uv,vec2f(1./dim.x,0.),step*r);
        let a=corrected_alpha(row,p.task.w!=0);
        return vec4f(a,r,0.,1.);
    }
    if op==10 {return lens_blur(src,uv,vec2f(1./dim.x,0.),step*defocus(pos));}
    if op==11 {return diffuse(src,uv,vec2f(step/dim.x,0.),true);}
    let alpha=corrected_alpha(orig,p.task.w!=0);
    if op==16{
        let frame=(uv-0.5)/p.screen.zw+0.5;
        let d=frame*p.b.xy-p.a.xy;
        let local=vec2f(dot(d,p.a.zw),dot(d,vec2f(-p.a.w,p.a.z)));
        let q=(local*p.screen.y+p.b.zw)/vec2f(textureDimensions(aux));
        let mask=textureSampleLevel(aux,samp,q,0.).rgb;
        if any(q<vec2f(0.))||any(q>=vec2f(1.))||any(frame<vec2f(0.))||any(frame>vec2f(1.)){return orig;}
        let ink=saturate(mask.r+mask.g);
        let a=(ink+mask.b*p.bg.w*(1.-ink))*p.screen.x;
        if a<=0.0{return orig;}
        let color=(mask.r*p.bg.rgb+mask.g*p.primary.rgb)*p.screen.x;
        let over=blend(straight(vec4f(orig.rgb,alpha)),color/max(a,0.00001),p.task.y);
        return vec4f(orig.rgb*(1.-a)+color*(1.-alpha)+over*(alpha*a),alpha+a*(1.-alpha));
    }
    if op==13{
        let a=layer(uv,p.primary,base,p.plate.x);
        let b=layer(uv,p.still,aux,p.plate.y);
        let both=select(a+b*(1.-a.a),b+a*(1.-b.a),p.plate.z>0.);
        let coverage=select(alpha+both.a*(1.-alpha),1.,p.bg.w>0.5);
        return vec4f(rgb_range(orig.rgb+(both.rgb+p.bg.rgb*(1.-both.a))*(1.-alpha)),coverage);
    }
    let c=straight(vec4f(orig.rgb,alpha));
    var f=c;
    var output_alpha=alpha;
    switch op{
      case 1:{f=grade(c);}
      case 2:{f=vec3f(curve(c.r),curve(c.g),curve(c.b));}
      case 3:{
        let mid=p.a.y*0.01;
        let y=luminance(c);
        let s=select(0.5*y/mid,0.5+0.5*(y-mid)/(1.-mid),y>mid);
        f=mix(c,mix(vec3f(p.a.zw,p.b.x),p.b.yzw,s),p.a.x*0.01);
      }
      case 4:{
        let box=diffuse(aux,uv,vec2f(0.,step/dim.y),false);
        let g=box.rgb*p.a.z*0.01;
        f=select(c+(1.-saturate(c))*g,g,p.a.w>0.5);
      }
      case 5,9:{
        let coverage=visible_blur_mask(pos,alpha);
        if coverage>0. && step>0.12 && p.a.y>0. {
            var local=vec4f(c,defocus(pos));
            if coverage<0.999 && alpha>=0.999 {
                local=boundary_source(pos,c,coverage,local.a);
            }
            let radius=local.a;
            if step*radius>0.12 {
                let box=lens_blur(aux,uv,vec2f(0.,1./dim.y),step*radius);
                // A layer targeting an actor or the stage applies coverage
                // at its final blend. Applying it twice leaves a bright rim.
                let strength=p.a.y*0.01*min(1.,p.a.x*radius*2.);
                let weight=select(1.,coverage,p.task.z == -1);
                if box.a>0.0001 {
                    if p.bg.w>0.5 {
                        var blurred=box.a;
                        if p.bg.z>1.5 {
                            blurred=lens_blur(ids,uv,vec2f(0.,1./dim.y),step*radius).r;
                        }
                        output_alpha=mix(alpha,blurred,strength);
                        let premul=mix(orig.rgb,straight(box)*blurred,strength);
                        f=premul/max(output_alpha,1e-5);
                    } else {
                        f=c+(straight(box)-local.rgb)*(strength*weight);
                    }
                }
            }
        }
      }
      case 6:{
        let q=(uv*2.-1.)/p.screen.zw;
        if p.b.w<0.5 {
            let start=0.95-0.009*p.a.y;
            f=c*(1.-p.a.x*0.01*smoothstep(start,start+0.1+0.008*p.a.z,dot(q,q)*0.65));
        } else {
            let d=abs(q-(p.b.xy*0.02-1.));
            let aspect=(dim.x*p.screen.z)/(dim.y*p.screen.w);
            let circle=length(d*max(vec2f(aspect,1./aspect),vec2f(1.)));
            let shape=select(max(d.x,d.y),circle,p.a.w>0.);
            let distance=mix(length(d),shape,abs(p.a.w)*0.01);
            let fade=0.04+p.a.z*0.0102;
            let start=0.16+p.a.y*0.0116-0.2*fade;
            let guard=select(1.,1.-p.b.z*0.01*smoothstep(0.83,1.,luminance(c)),p.a.x<0.);
            f=mix(c,p.bg.rgb,abs(p.a.x)*0.01*guard*smoothstep(start,start+fade,distance));
        }
      }
      case 7:{f=c+noise(((uv-0.5)/p.screen.zw+0.5)*vec2f(dim.x*p.screen.z/(dim.y*p.screen.w),1.)*540./max(1.,p.a.y))*p.a.x*0.00384;}
      case 8:{
        let bounded=saturate(c);
        let extra=c-bounded;
        if p.a.y>=4. {f=mix(c,look(bounded,pos,uv)+extra,p.a.x*0.01);}
        else {f=mix(c,lut(bounded)+extra,p.a.x*0.01);}
      }
      case 14:{f=c+digitalNoise(uv,dim)*(p.a.x*0.01);}
      default:{}
    }
    // A normal layer can contain an out-of-range colour *difference* at
    // a mixed pixel. Clamp only after its coverage is accounted for.
    if p.task.y!=1 {f=rgb_range(f);}
    if p.task.y>0{
        let a=textureLoad(base,pos,0);
        let mixAmount=p.screen.x*amount(pos,p.task.z);
        if mixAmount<=0.{return a;}
        if p.primary.x>0.5 {
            // Account for layer opacity in premultiplied space even when
            // the last effect in the stack is a colour correction.
            let base_alpha=corrected_alpha(a,p.primary.y>0.5);
            let backdrop=vec4f(a.rgb,base_alpha);
            let top=mix(f,blend(straight(backdrop),f,p.task.y-1),base_alpha);
            return mix(backdrop,vec4f(rgb_range(top)*output_alpha,output_alpha),mixAmount);
        }
        let original=straight(vec4f(a.rgb,alpha));
        f=mix(original,blend(original,f,p.task.y-1),mixAmount);
    }
    return vec4f(rgb_range(f)*output_alpha,output_alpha);
}
