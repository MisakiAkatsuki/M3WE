@group(0) @binding(0) var image: texture_2d<f32>;
@vertex fn vs(@builtin(vertex_index) i:u32) -> @builtin(position) vec4f {
    let p = vec2f(f32((i << 1u) & 2u),f32(i & 2u));
    return vec4f(2.0 * p - vec2f(1.0),0.0,1.0);
}
@fragment fn ps(@builtin(position) p:vec4f) -> @location(0) vec4f {
    let size = textureDimensions(image);
    let src = p.xy * vec2f(size) / vec2f(max(size / 2u,vec2u(1u))) - vec2f(0.5);
    let a = vec2i(floor(src));
    let b = min(a + vec2i(1),vec2i(size) - vec2i(1));
    let mixBy = fract(src);
    return store_fx(mix(
        mix(textureLoad(image,a,0),textureLoad(image,vec2i(b.x,a.y),0),mixBy.x),
        mix(textureLoad(image,vec2i(a.x,b.y),0),textureLoad(image,b,0),mixBy.x),
        mixBy.y));
}

struct BlitVertex {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
};
@vertex fn external_vs(@builtin(vertex_index) i: u32) -> BlitVertex {
    let p = vec2f(f32((i << 1u) & 2u), f32(i & 2u));
    return BlitVertex(vec4f(2.0 * p - vec2f(1.0),0.0,1.0), vec2f(p.x, 1.0-p.y));
}
@fragment fn convert_input(input: BlitVertex) -> @location(0) vec4f {
    let size = textureDimensions(image);
    let pixel = min(vec2u(input.uv*vec2f(size)),size-vec2u(1));
    return store_fx(textureLoad(image, pixel, 0));
}
