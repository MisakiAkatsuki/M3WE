//! Keep the D3D9 color layout independent of the backing wgpu texture.
//! A short texture read in D3D9 fills missing components with ones
//! (except alpha-only images). A WebGPU sample normally fills RGB with 0.
use super::*;
use wgpu::TextureFormat as Format;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) struct Color {
    pub name: &'static str,
    pub gpu: Format,
    read: &'static str,
    // Non-zero values specify the quantizer for a render surface. A negative
    // value selects signed normalized storage. Zero preserves the component.
    pub bits: [i8; 4],
}

impl Color {
    pub const SCREEN: Self = Self::new("A8R8G8B8", Format::Bgra8Unorm, "v", [0; 4]);
    pub const FLOAT_SCREEN: Self = Self::new("A16B16G16R16F", Format::Rgba16Float, "v", [0; 4]);
    pub fn floating(self) -> bool {
        // Packed integer formats can also use a float backing texture.
        !self.pack() && matches!(self.gpu, Format::Rgba16Float | Format::Rgba32Float
            | Format::Rg16Float | Format::Rg32Float | Format::R16Float | Format::R32Float)
    }
    const fn new(name: &'static str, gpu: Format, read: &'static str, bits: [i8; 4]) -> Self {
        Self {
            name,
            gpu,
            read,
            bits,
        }
    }
    pub fn parse(name: &str) -> Result<Self> {
        use Format::*;
        const RGB: &str = "float4(v.rgb,1.0)";
        const R: &str = "float4(v.r,1.0,1.0,1.0)";
        const RG: &str = "float4(v.rg,1.0,1.0)";
        const L: &str = "float4(v.rrr,1.0)";
        const LA: &str = "v.rrra";
        const ZERO: [i8; 4] = [0; 4];
        macro_rules! layouts {
            ($($id:literal => $storage:ident, $read:expr, $bits:expr;)+) => {
                match asset::format_name(name) {
                    "" => Self::SCREEN,
                    $( $id => Self::new($id,$storage,$read,$bits), )+
                    _=>anyhow::bail!("未対応の画像形式 {name}"),
                }
            }
        }
        Ok(layouts! {
            "A8R8G8B8"=>Bgra8Unorm,"v",ZERO;
            "X8R8G8B8"=>Bgra8Unorm,RGB,ZERO;
            "A8B8G8R8"=>Rgba8Unorm,"v",ZERO;
            "X8B8G8R8"=>Rgba8Unorm,RGB,ZERO;
            "R8G8B8"=>Rgba8Unorm,RGB,ZERO;
            "A2B10G10R10"=>Rgb10a2Unorm,"v",ZERO;
            "A2R10G10B10"=>Rgb10a2Unorm,"v",ZERO;
            "R16F"=>R16Float,R,ZERO;
            "G16R16F"=>Rg16Float,RG,ZERO;
            "A16B16G16R16F"=>Rgba16Float,"v",ZERO;
            "R32F"=>R32Float,R,ZERO;
            "G32R32F"=>Rg32Float,RG,ZERO;
            "A32B32G32R32F"=>Rgba32Float,"v",ZERO;
            "A8"=>Rgba8Unorm,"float4(0.0,0.0,0.0,v.a)",ZERO;
            "L8"=>R8Unorm,L,ZERO;
            "A8L8"=>Rgba8Unorm,LA,ZERO;
            "L16"=>R32Float,L,[16,0,0,0];
            "G16R16"=>Rg32Float,RG,[16,16,0,0];
            "A16B16G16R16"=>Rgba32Float,"v",[16;4];
            "R5G6B5"=>Rgba16Float,RGB,[5,6,5,0];
            "R3G3B2"=>Rgba16Float,RGB,[3,3,2,0];
            "A8R3G3B2"=>Rgba16Float,"v",[3,3,2,8];
            "X1R5G5B5"=>Rgba16Float,RGB,[5,5,5,0];
            "A1R5G5B5"=>Rgba16Float,"v",[5,5,5,1];
            "A4R4G4B4"=>Rgba16Float,"v",[4;4];
            "X4R4G4B4"=>Rgba16Float,RGB,[4,4,4,0];
            "A4L4"=>Rgba16Float,LA,[4,0,0,4];
            "V8U8"=>Rg16Float,RG,[-8,-8,0,0];
            "V16U16"=>Rg32Float,RG,[-16,-16,0,0];
            "Q8W8V8U8"=>Rgba16Float,"v",[-8;4];
            "Q16W16V16U16"=>Rgba32Float,"v",[-16;4];
            "A2W10V10U10"=>Rgba16Float,"v",[-10,-10,-10,2];
            "L6V5U5"=>Rgba16Float,RGB,[-5,-5,6,0];
            "X8L8V8U8"=>Rgba16Float,RGB,[-8,-8,8,0];
            "CXV8U8"=>Rg16Float,"float4(v.xy,sqrt(saturate(1.0-dot(v.xy,v.xy))),1.0)",[-8,-8,0,0];
        })
    }
    pub fn pack(&self) -> bool {
        self.bits != [0; 4]
    }
    pub fn has_alpha(&self) -> bool {
        matches!(
            self.name,
            "A8R8G8B8"
                | "A8B8G8R8"
                | "A2B10G10R10"
                | "A2R10G10B10"
                | "A8"
                | "A8L8"
                | "A4L4"
                | "A8R3G3B2"
                | "A1R5G5B5"
                | "A4R4G4B4"
                | "A16B16G16R16"
                | "A16B16G16R16F"
                | "A32B32G32R32F"
                | "Q8W8V8U8"
                | "Q16W16V16U16"
                | "A2W10V10U10"
        )
    }
}

// s0 is a clamped, single-level light-space depth map. Hardware bilinear
// filtering can round each contribution differently. Gather the same four
// texels at their common corner, then mix with 8 fractional bits per axis.
// GatherRed returns bottom-left, bottom-right, top-right, top-left.
const SHADOW_READ: &str = r#"
float4 mmeShadowDepth(Texture2D<float4> image, SamplerState state, float2 uv) {
    uint width, height;
    image.GetDimensions(width, height);
    float2 size = float2(width, height);
    float2 texel = saturate(uv) * size - 0.5;
    float2 weight = floor(frac(texel) * 256.0 + 0.5) / 256.0;
    float4 d = image.GatherRed(state, (floor(texel) + 1.0) / size);
    float depth = lerp(lerp(d.w, d.z, weight.x), lerp(d.x, d.y, weight.x), weight.y);
    return float4(depth, 0.0, 0.0, 1.0);
}
"#;

// Specialize only after all declarations and shared imports have been
// resolved. TextureValue, tex2D, explicit LOD, bias, gradients and projected
// samples use the same swizzle, before border and sRGB conversions.
pub(super) fn prelude(effect: &effect::Effect) -> String {
    let mut code = String::new();
    if effect.samplers.iter().any(|s| s.texture == effect::SHADOW) {
        code.push_str(SHADOW_READ);
    }
    for (i, s) in effect.samplers.iter().enumerate() {
        code += &effect.uv_prelude(i,s);
        let layout = effect
            .textures
            .get(&s.texture)
            .map(|t| t.color)
            .or_else(|| effect.maps.get(&s.texture).map(|t| t.color));
        let read = layout.map_or("v", |l| l.read);
        code.push_str(&format!(
            "float4 mmeChannels{i}(float4 v){{return {read};}}\n"
        ));
    }
    code
}

// The D3D surface type belongs to the declaration, not the allocation.
// Two shared depth surfaces with different stencil widths must not alias
// merely because the adapter happens to provide the same backing format.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) struct Depth {
    pub name: &'static str,
    pub stencil: u32,
    storage: Format,
}
impl Depth {
    pub const DEFAULT: Self = Self::new("D24S8", Format::Depth24PlusStencil8, 255);
    const fn new(name: &'static str, storage: Format, stencil: u32) -> Self {
        Self {
            name,
            storage,
            stencil,
        }
    }
    pub fn parse(name: &str) -> Result<Self> {
        use Format::*;
        Ok(match asset::format_name(name) {
            "" | "D24S8" => Self::DEFAULT,
            "D15S1" => Self::new("D15S1", Depth24PlusStencil8, 1),
            "D24X4S4" => Self::new("D24X4S4", Depth24PlusStencil8, 15),
            "D24FS8" => Self::new("D24FS8", Depth32FloatStencil8, 255),
            "D24X8" => Self::new("D24X8", Depth24Plus, 0),
            "D16" => Self::new("D16", Depth16Unorm, 0),
            "D16_LOCKABLE" => Self::new("D16_LOCKABLE", Depth16Unorm, 0),
            "D32" => Self::new("D32", Depth32Float, 0),
            "D32F_LOCKABLE" => Self::new("D32F_LOCKABLE", Depth32Float, 0),
            "D32_LOCKABLE" => Self::new("D32_LOCKABLE", Depth32Float, 0),
            "S8_LOCKABLE" => Self::new("S8_LOCKABLE", Stencil8, 255),
            _ => bail!("未対応の深度形式 {name}"),
        })
    }
    pub fn gpu(self, device: &wgpu::Device) -> Format {
        if self.storage == Format::Depth32FloatStencil8
            && !device
                .features()
                .contains(wgpu::Features::DEPTH32FLOAT_STENCIL8)
        {
            Format::Depth24PlusStencil8
        } else {
            self.storage
        }
    }
    pub fn stencil_state(self, mut s: wgpu::StencilState) -> wgpu::StencilState {
        s.read_mask &= self.stencil;
        s.write_mask &= self.stencil;
        s
    }
    // Apply identical rounding to a clear and to incoming fragment depths.
    // 20e4 stores unsigned depth with 20 fraction bits and exponent bias 15.
    pub fn clear(self, z: f32) -> f32 {
        let z = z.clamp(0., 1.);
        match self.name {
            "D15S1" => (z * 32767.).round_ties_even() / 32767.,
            "D24FS8" if z < 1. / 16384. => (z * 17179869184.).round_ties_even() / 17179869184.,
            "D24FS8" => {
                let b = z.to_bits();
                f32::from_bits((b + 3 + ((b >> 3) & 1)) & !7)
            }
            _ => z,
        }
    }
    pub fn fragment(self) -> Option<&'static str> {
        match self.name {
            "D15S1" => Some("return round(z*32767.0)/32767.0;"),
            "D24FS8" => Some(
                "
                if z < 0.00006103515625 {
                    return round(z*17179869184.0)/17179869184.0;
                }
                let b=bitcast<u32>(z);
                return bitcast<f32>((b+3u+((b>>3u)&1u))&0xfffffff8u);
            ",
            ),
            _ => None,
        }
    }
}
