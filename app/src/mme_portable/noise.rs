//! The legacy HLSL noise intrinsic is also available to FX preshaders.
//! Rebuild the periodic gradient field from the classic C random sequence.
//! Reference values measured with D3DXFillTextureTX and an MME screen pass.
use std::{fmt::Write, sync::OnceLock};

fn grid() -> [([i32; 3], usize); 256] {
    let mut state = 1u32;
    let mut next = || {
        state = state.wrapping_mul(214013).wrapping_add(2531011);
        (state >> 16) as i32 & 32767
    };
    let gradients: [[i32; 3]; 256] = std::array::from_fn(|_| {
        loop {
            let g = [(); 3].map(|_| next() % 512 - 256);
            let r2 = g.iter().map(|v| v * v).sum::<i32>();
            if r2 > 0 && r2 <= 256 * 256 {
                break g;
            }
        }
    });
    // The legacy shuffle includes a zero sentinel and visits even indices.
    // Shuffling all 256 slots produces a different field at integer borders.
    let mut permutation: [usize; 257] = std::array::from_fn(|i| i & 255);
    for i in (2..=256).rev().step_by(2) {
        permutation.swap(i, next() as usize & 255);
    }
    std::array::from_fn(|i| (gradients[i], permutation[i]))
}

pub(super) fn prelude() -> &'static str {
    static SOURCE: OnceLock<String> = OnceLock::new();
    SOURCE.get_or_init(|| {
        let mut s = String::from("static const int4 mmeNoiseGrid[256] = {\n");
        for ([x, y, z], p) in grid() {
            writeln!(s, "int4({x},{y},{z},{p}),").unwrap();
        }
        s.push_str(
            r#"};
float mmeNoiseLine(int n, float3 d, float t) {
    float3 a = normalize((float3)mmeNoiseGrid[n & 255].xyz);
    float3 b = normalize((float3)mmeNoiseGrid[(n + 1) & 255].xyz);
    return lerp(dot(a, d), dot(b, d - float3(0,0,1)), t);
}
float mmeNoisePlane(int x, int2 yz, float3 d, float2 t) {
    int n = mmeNoiseGrid[x & 255].w + yz.x;
    float a = mmeNoiseLine(mmeNoiseGrid[n & 255].w + yz.y, d, t.y);
    float b = mmeNoiseLine(mmeNoiseGrid[(n + 1) & 255].w + yz.y, d - float3(0,1,0), t.y);
    return lerp(a, b, t.x);
}
float mmeD3dxNoise(float3 v) {
    float3 p = v + 10000.0;
    int3 i = (int3)p;
    float3 d = p - (float3)i;
    float3 t = d * d * (3.0 - 2.0 * d);
    float a = mmeNoisePlane(i.x, i.yz, d, t.yz);
    float b = mmeNoisePlane(i.x + 1, i.yz, d - float3(1,0,0), t.yz);
    return lerp(a, b, t.x) * 1.5;
}
float mmeD3dxNoise(float v)  { return mmeD3dxNoise(float3(v,0,0)); }
float mmeD3dxNoise(float2 v) { return mmeD3dxNoise(float3(v,0)); }
float mmeD3dxNoise(float4 v) { return mmeD3dxNoise(v.xyz); }
"#,
        );
        s
    })
}
