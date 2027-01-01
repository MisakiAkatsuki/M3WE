// Downsample the already MSAA-resolved render target. BGRA8Unorm loads as
// RGBA. Convert back to bytes before summing so the half-up rule is exact.
@group(0) @binding(0) var source: texture_2d<f32>;

struct Vertex {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) options: u32,
}

@vertex
fn cover(@builtin(vertex_index) i: u32, @builtin(instance_index) options: u32) -> Vertex {
    let x = select(-1.0, 3.0, i == 1u);
    let y = select(-1.0, 3.0, i == 2u);
    return Vertex(vec4<f32>(x, y, 0.0, 1.0), options);
}

@fragment fn float_scene(input: Vertex) -> @location(0) vec4f {
    let scale = i32(input.options);
    let origin = vec2i(input.position.xy) * scale;
    if scale == 1 { return textureLoad(source, origin, 0); }
    var sum = vec4f(0.);
    for (var y = 0; y < scale; y++) {
        for (var x = 0; x < scale; x++) {
            sum += textureLoad(source, origin + vec2i(x, y), 0);
        }
    }
    return sum / f32(scale * scale);
}

@fragment
fn reduce(input: Vertex) -> @location(0) vec4<f32> {
    let scale = input.options & 7u;
    let additive = (input.options & 8u) != 0u;
    let origin = vec2<u32>(input.position.xy) * scale;
    var sum = vec4<u32>(0u);
    for (var y = 0u; y < scale; y++) {
        for (var x = 0u; x < scale; x++) {
            let coord = vec2<i32>(origin + vec2<u32>(x, y));
            var p = vec4<u32>(textureLoad(source, coord, 0) * 255.0 + vec4<f32>(0.5));
            if additive {
                p.a = max(max(p.a, p.r), max(p.g, p.b));
            }
            sum += p;
        }
    }
    let count = scale * scale;
    let avg = (sum + vec4<u32>(count / 2u)) / vec4<u32>(count);
    return vec4<f32>(avg) / 255.0;
}

// Native 4x MSAA samples lie on a rotated grid. At some angles a hair
// narrower than a pixel hits two samples in every other pixel, and none
// between them. Exchange a fraction of the nearest pair across that edge.
// The exchange is symmetric, so it cannot add ink or change total colour.
@group(0) @binding(1) var colors: texture_multisampled_2d<f32>;
@group(0) @binding(2) var depths: texture_depth_multisampled_2d;

// An additive sample can be brighter than white, but can cover at most
// its own subpixel. Use the display range only to reconstruct coverage.
fn additive_coverage(c:vec4f)->f32 {
    return max(max(c.r,c.g),max(c.b,c.a));
}
@fragment fn float_coverage(input: Vertex) -> @location(0) vec4f {
    let c=textureLoad(source,vec2i(input.position.xy),0);
    return vec4f(c.rgb,additive_coverage(saturate(c)));
}
@fragment fn float_coverage_msaa(input: Vertex) -> @location(0) vec4f {
    let at=vec2i(input.position.xy);
    let a=textureLoad(colors,at,0);
    let b=textureLoad(colors,at,1);
    let c=textureLoad(colors,at,2);
    let d=textureLoad(colors,at,3);
    let bounded=(saturate(a)+saturate(b)+saturate(c)+saturate(d))*.25;
    return vec4f((a.rgb+b.rgb+c.rgb+d.rgb)*.25,additive_coverage(bounded));
}

fn contrast(d:vec3f)->f32 { return max(max(d.r,d.g),d.b); }

fn exchange(at:vec2i, to:vec2i, i:i32, own:vec4f, other:vec4f, mask:bool)->vec3f {
    let adjacent=textureLoad(colors,to,3-i);
    let delta=adjacent.rgb-own.rgb;
    if (!mask && min(own.a,adjacent.a)<1.) || contrast(abs(delta))<.01 {return vec3f(0.);}
    let across=textureLoad(colors,to,i);
    let detail=contrast(max(abs(own.rgb-other.rgb),abs(adjacent.rgb-across.rgb)));
    if detail<0.03 {return vec3f(0.);}
    let a=textureLoad(depths,at,i);
    let b=textureLoad(depths,to,3-i);
    // Preserve silhouette coverage and avoid carrying a backdrop into a
    // foreground stroke. This also works for the orthographic projection.
    if max(a,b)>=1. {return vec3f(0.);}
    let scale=max(1.e-6,min(min(a,b),1.-max(a,b)));
    let same_surface=1.-smoothstep(.022,.052,abs(a-b)/scale);
    return delta*(.38*same_surface*smoothstep(.03,.13,detail));
}

// Display-referred colors in a D3D9 8-bit render target resolve in
// linear light. Alpha still records sample coverage, not brightness.
fn fx_decode(c:vec3f)->vec3f {
    return select(c/12.92,pow((c+.055)/1.055,vec3f(2.4)),c>vec3f(.04045));
}
fn fx_samples(a:vec4f,b:vec4f,c:vec4f,d:vec4f)->vec4f {
    if all(a==b) && all(a==c) && all(a==d) {return a;}
    let l=(fx_decode(a.rgb)+fx_decode(b.rgb)+fx_decode(c.rgb)+fx_decode(d.rgb))*.25;
    let color=select(12.92*l,1.055*pow(l,vec3f(1./2.4))-.055,l>vec3f(.0031308));
    // Round in shader precision before the UNORM store. A hardware
    // conversion can lose the fraction just above a half-byte boundary.
    let rgb8=floor(color*255.+.5)/255.;
    return vec4f(rgb8,(a.a+b.a+c.a+d.a)*.25);
}

@fragment
fn fx_color(input:Vertex)->@location(0) vec4f {
    let p=vec2i(input.position.xy);
    return fx_samples(textureLoad(colors,p,0),textureLoad(colors,p,1),
                      textureLoad(colors,p,2),textureLoad(colors,p,3));
}

@fragment
fn fine_edges(input:Vertex)->@location(0) vec4f {
    let at=vec2i(input.position.xy);
    let hi=vec2i(textureDimensions(colors))-1;
    let a=textureLoad(colors,at,0);
    let b=textureLoad(colors,at,1);
    let c=textureLoad(colors,at,2);
    let d=textureLoad(colors,at,3);
    if (input.options & 2u) != 0u {return fx_samples(a,b,c,d);}
    // An opaque work view may store a selection mask in alpha. Use the
    // same opaque edge decisions as the camera without overwriting the mask.
    let sum=a+b+c+d;
    let mask=input.options!=0u;
    var shift=vec3f(0.);
    if at.y>0    {shift+=exchange(at,at-vec2i(0,1),0,a,d,mask);}
    if at.x<hi.x {shift+=exchange(at,at+vec2i(1,0),1,b,c,mask);}
    if at.x>0    {shift+=exchange(at,at-vec2i(1,0),2,c,b,mask);}
    if at.y<hi.y {shift+=exchange(at,at+vec2i(0,1),3,d,a,mask);}
    return vec4f((sum.rgb+shift)*.25,sum.a*.25);
}
