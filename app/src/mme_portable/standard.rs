//! The built-in material stages specified in REFERENCE 1 and 4.
//! Only an omitted stage or an unmatched role selects them. A selected
//! technique with no passes suppresses that drawing operation.
use super::*;

// Keep the interpolators common to the two stages. The matrix rows here
// follow the same row-vector layout as user WORLDVIEWPROJECTION parameters.
const OUT: &str = "struct MmeSurface { float4 clip : SV_Position ; float2 uv : TEXCOORD0 ; float3 n : TEXCOORD1 ; float4 light : TEXCOORD2 ; float2 extra : TEXCOORD3 ; float2 gloss : TEXCOORD4 ; float3 eye : TEXCOORD5 ; };\n";
const VS: &str = "
MmeSurface mmeDefaultVS ( float4 p : POSITION , float3 norm : NORMAL , float2 tex : TEXCOORD0 , float2 extra : TEXCOORD1 ) {
    MmeSurface o ;
    float4 w = mul ( p , mmeWorld ) ;
    o . light = mul ( w , mmeLightVP ) ;
    o . clip = mul ( p , mmeWVP ) ;
    o . uv = tex ;
    o . extra = extra ;
    o . n = normalize ( mul ( float4 ( norm , 0.0 ) , mmeWorld ) . xyz ) ;
    o . eye = mmeData [ 1 ] . xyz - w . xyz ;
    float3 h = normalize ( normalize ( o . eye ) - mmeData [ 3 ] . xyz ) ;
    o . gloss . x = pow ( saturate ( dot ( o . n , h ) ) , max ( 0.00001 , mmeData [ 23 ] . w ) ) ;
    o . gloss . y = saturate ( dot ( o . n , - mmeData [ 3 ] . xyz ) ) ;
    return o ;
}";
const TINT: &str = "
float3 mmeTint(float3 rgb, float4 factor, float4 add, float neutral) {
    return saturate(lerp(neutral.xxx,rgb*factor.rgb+add.rgb,saturate(factor.a+add.a)));
}\n";
const COLOR: &str = "
    float4 texel = mmeBaseMap . SampleLevel ( mmeBaseMap_smp , s . uv , 0.0 ) ;
    float alpha = saturate ( texel . a * mmeData [ 21 ] . a ) ;
    clip ( alpha - 0.00001 ) ;
    float3 tex = mmeTint ( texel . rgb , mmeData [ 25 ] , mmeData [ 26 ] , 1.0 ) ;
    float3 n = s . n ;
    float visibility = 1.0 ;
    if ( mmeReceives && s . light . w > 0.0 ) {
        float3 q = s . light . xyz / s . light . w ;
        float2 coord = q . xy * float2 ( 0.5 , -0.5 ) + 0.5 ;
        if ( all ( coord >= 0.0 ) && all ( coord <= 1.0 ) ) {
            float stored = mmeShadowDepth ( mmeShadowMap , mmeShadowMap_smp , coord ) . r ;
            float contrast = mmeData [ 61 ] . w == 2.0 ? 8000.0 * coord . y : 1500.0 ;
            visibility = saturate ( 1.3 - ( q . z - stored ) * contrast ) ;
        }
    }
    float3 luminance = mmeData [ 4 ] . rgb ;
    float3 albedo = saturate ( mmeData [ 21 ] . rgb * luminance + mmeData [ 22 ] . rgb ) ;
    if ( mmeData [ 60 ] . z > 0.0 ) {
        float nl = dot ( n , - mmeData [ 3 ] . xyz ) ;
        float ramp = saturate ( 0.5 - 0.5 * nl ) ;
        float3 lit = mmeToonMap . SampleLevel ( mmeToonMap_smp , float2 ( 0.5 , ramp ) , 0.0 ) . rgb ;
        if ( mmeReceives ) {
            visibility = min ( visibility , saturate ( 3.0 * nl ) ) ;
            lit = float3 ( 1.0 , 1.0 , 1.0 ) ;
        }
        float3 toon = lerp ( mmeData [ 55 ] . rgb , lit , visibility ) ;
        albedo *= mmeTint ( toon , mmeData [ 58 ] , mmeData [ 59 ] , 1.0 ) ;
    } else {
        albedo = saturate ( mmeData [ 22 ] . rgb + mmeData [ 21 ] . rgb * ( luminance + s . gloss . y * visibility - 0.3 ) ) ;
    }
    float3 rgb = albedo * tex ;
    if ( mmeData [ 60 ] . y > 0.0 ) {
        float2 uv = mul ( float4 ( n , 0.0 ) , mmeView ) . xy * float2 ( 0.5 , -0.5 ) + 0.5 ;
        float3 reflection = mmeSphereMap . SampleLevel ( mmeSphereMap_smp , mmeSubtexture ? s . extra : uv , 0.0 ) . rgb ;
        bool add = mmeData [ 60 ] . w > 0.0 ;
        reflection = mmeTint ( reflection , mmeData [ 56 ] , mmeData [ 57 ] , add ? 0.0 : 1.0 ) ;
        rgb = add ? rgb + reflection : rgb * reflection ;
    }
    float gloss = s . gloss . x ;
    if ( mmeReceives ) {
        float3 h = normalize ( normalize ( s . eye ) - mmeData [ 3 ] . xyz ) ;
        gloss = pow ( saturate ( dot ( normalize ( n ) , h ) ) , max ( 0.00001 , mmeData [ 23 ] . w ) ) ;
    }
    float strength = mmeData [ 60 ] . z > 0.0 ? step ( 0.00001 , mmeData [ 23 ] . w ) : 0.1 ;
    rgb += mmeData [ 23 ] . rgb * gloss * visibility * luminance * strength ;
    return float4 ( saturate ( rgb ) , alpha ) ;
";
const PLOT: &str = "
    float alpha = mmeBaseMap . SampleLevel ( mmeBaseMap_smp , s . uv , 0.0 ) . a * mmeData [ 21 ] . a ;
    clip ( alpha - 0.01 ) ;
    return float4 ( s . light . z / s . light . w , 0 , 0 , 1 ) ;
";
fn bind(fx: &mut Effect, globals: &mut String, name: &str, semantic: &str, repeat: bool) {
    let key = if semantic == SHADOW {
        SHADOW.to_owned()
    } else {
        format!("$implicit:{semantic}")
    };
    let i = fx
        .samplers
        .iter()
        .position(|s| s.texture == key && !s.load_only && s.linear == [true; 2])
        .unwrap_or_else(|| {
            let i = fx.samplers.len();
            if semantic != SHADOW {
                fx.images.insert(key.clone(), semantic.to_owned());
            }
            fx.samplers.push(Sample {
                texture: key,
                linear: [true; 2],
                mip_linear: false,
                first_level: 0,
                use_levels: false,
                anisotropy: 1,
                load_only: false,
                address_w: wgpu::AddressMode::ClampToEdge,
                address: [if repeat {
                    wgpu::AddressMode::Repeat
                } else {
                    wgpu::AddressMode::ClampToEdge
                }; 2],
            });
            i
        });
    *globals += &format!(
        "[[vk::binding({},0)]] Texture2D<float4> {name};\n[[vk::binding({},0)]] SamplerState {name}_smp;\n",
        2 * i + 1,
        2 * i + 2
    );
}

pub(super) fn compile(
    fx: &mut Effect,
    globals: &str,
    funcs: &[Tokens],
    body: Tokens,
    name: &str,
    target: &str,
    role: Role,
    mesh: bool,
) -> Result<Pass> {
    let need_vs = assignments(body, "VertexShader").is_none();
    let need_ps = assignments(body, "PixelShader").is_none();
    if !need_vs && !need_ps {
        let pass = shader(globals, funcs, body, name, target, role, false, mesh)?;
        return Ok(inherit_surface(pass, body, mesh, role));
    }
    let mut defs = String::from(globals);
    defs += OUT;
    for (uniform, start) in [
        ("mmeWVP", 13),
        ("mmeWorld", 31),
        ("mmeLightVP", 62),
        ("mmeView", 35),
    ] {
        defs += &format!(
            "static float4x4 {uniform}=float4x4(mmeData[{start}],mmeData[{}],mmeData[{}],mmeData[{}]);\n",
            start + 1,
            start + 2,
            start + 3
        );
    }
    let mut merged = body.to_vec();
    let mut functions = funcs.to_vec();
    let vertex = if !mesh {
        "MmeSurface mmeDefaultVS ( float4 p : POSITION , float2 uv : TEXCOORD0 ) { MmeSurface v = ( MmeSurface ) 0 ; v . clip = p ; v . uv = uv ; return v ; }".to_owned()
    } else if role == Role::ZPlot {
        // Match the Light WORLDVIEWPROJECTION semantic. Composing inside
        // the vertex expression can reassociate the projection and move
        // interpolated shadow depths across a quantization boundary.
        defs += "static float4x4 mmeLightWVP=mul(mmeWorld,mmeLightVP);\n";
        VS.replace("mul ( w , mmeLightVP )", "mul ( p , mmeLightWVP )")
            .replace("mul ( p , mmeWVP )", "o . light")
    } else {
        VS.to_owned()
    };
    let vert = lex(&vertex);
    if need_vs {
        functions.push(&vert);
        merged.extend(lex("VertexShader = compile vs_3_0 mmeDefaultVS ( ) ;"));
    }
    let pixel = match role {
        Role::Edge => "return mmeData [ 24 ] ;".into(),
        Role::Ground => format!("return mmeData [ {GROUND} ] ;"),
        Role::ZPlot => PLOT.to_owned(),
        Role::Object => COLOR.to_owned(),
    };
    let pixel = format!("float4 mmeDefaultPS ( MmeSurface s ) : COLOR0 {{ {pixel} }}");
    let fragment = lex(&pixel);
    if need_ps {
        if matches!(role, Role::Object | Role::ZPlot) {
            bind(fx, &mut defs, "mmeBaseMap", "MATERIALTEXTURE", true);
        }
        if role == Role::Object {
            defs += TINT;
            defs += &format!(
                "static bool mmeSubtexture=mmeData[{FLAGS}].x!=0;\nstatic bool mmeReceives=mmeData[{FLAGS}].z!=0;\n"
            );
            bind(fx, &mut defs, "mmeSphereMap", "MATERIALSPHEREMAP", false);
            bind(fx, &mut defs, "mmeToonMap", "MATERIALTOONTEXTURE", false);
            bind(fx, &mut defs, "mmeShadowMap", SHADOW, false);
        }
        functions.push(&fragment);
        merged.extend(lex("PixelShader = compile ps_3_0 mmeDefaultPS ( ) ;"));
    }
    if role == Role::ZPlot && assignments(body, "AlphaBlendEnable").is_none() {
        merged.extend(lex("AlphaBlendEnable = false ;"));
    }
    let bridge = mesh && !need_vs && need_ps && matches!(role, Role::Object | Role::ZPlot);
    if bridge {
        defs += &VS.replace("mmeDefaultVS", "mmeSurfaceInput");
    }
    let pass = shader(&defs, &functions, &merged, name, target, role, bridge, mesh)?;
    Ok(inherit_surface(pass, body, mesh, role))
}

// Setting either shader stage does not reset the object's blend and depth
// states. This also holds when a child material draws into an offscreen map.
fn inherit_surface(mut pass: Pass, body: Tokens, mesh: bool, role: Role) -> Pass {
    if mesh
        && role != Role::ZPlot
        && [
            "AlphaBlendEnable",
            "SrcBlend",
            "DestBlend",
            "BlendOp",
            "SeparateAlphaBlendEnable",
            "SrcBlendAlpha",
            "DestBlendAlpha",
            "BlendOpAlpha",
        ]
        .iter()
        .all(|key| assignments(body, key).is_none())
    {
        // The host surface blends opacity once. Squaring the incoming alpha
        // would punch holes in an opaque offscreen image under a shadow.
        if assignments(body, "PixelShader").is_none()
            && let Some(blend) = pass.blend.as_mut()
        {
            blend.alpha = wgpu::BlendState::ALPHA_BLENDING.alpha;
        }
        if role != Role::Object {
            return pass;
        }
        let mut blend = wgpu::BlendState::ALPHA_BLENDING;
        blend.color.dst_factor = wgpu::BlendFactor::One;
        pass.additive = Some(AdditiveState {
            blend,
            zwrite: pass.zwrite && assignments(body, "ZWriteEnable").is_some(),
        });
    }
    pass
}

// A custom vertex stage can return POSITION alone. D3D9 supplies the
// remaining material data to the default pixel stage. A WebGPU pipeline
// needs matching interstage locations: fill them from the vertex stream,
// then override any explicitly returned varyings. The shader's clip
// position (including its half-pixel correction) must survive intact.
pub(super) fn vertex_output(
    result: &str,
    globals: &str,
    role: Role,
    attributes: &mut Vec<wgpu::VertexAttribute>,
    keep: &mut Vec<String>,
) -> Result<String> {
    ensure!(
        result != "void",
        "既定のピクセルシェーダーには頂点位置を返してください"
    );
    for (slot, name) in ["mmeInputPos", "mmeInputUv", "mmeInputNorm", "mmeInputExtra"]
        .into_iter()
        .enumerate()
    {
        let i = attributes.len();
        keep.push(format!("float4 {name} : TEXCOORD{i}"));
        attributes.push(wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x4,
            offset: 16 * slot as u64,
            shader_location: i as u32,
        });
    }
    let mut code="MmeSurface mmeFilled=mmeSurfaceInput(mmeInputPos,mmeInputNorm.xyz,mmeInputUv.xy,mmeInputExtra.xy);".to_string();
    if matches!(result, "float4" | "half4") {
        code += "mmeFilled.clip=mmeVertexOut;";
    } else {
        let fields = globals
            .split_once(&format!("struct {result} {{"))
            .and_then(|(_, rest)| rest.split_once('}'))
            .context("頂点の出力が不明です")?
            .0;
        let mut clip = false;
        for field in fields.split(';') {
            let Some((left, sem)) = field.split_once(':') else {
                continue;
            };
            let mut parts = left.split_whitespace().rev();
            let Some(name) = parts.next() else { continue };
            let kind = parts.next().unwrap_or("");
            let (dst, size) = match sem.trim().to_ascii_uppercase().as_str() {
                "POSITION" | "POSITION0" | "SV_POSITION" | "SV_POSITION0" => {
                    clip = true;
                    ("clip", 4)
                }
                "TEXCOORD" | "TEXCOORD0" => ("uv", 2),
                "TEXCOORD1" | "NORMAL" | "NORMAL0" => ("n", 3),
                "TEXCOORD2" => ("light", 4),
                "TEXCOORD3" => ("extra", 2),
                "TEXCOORD4" => ("gloss", 2),
                _ => continue,
            };
            let count = match kind {
                "float" | "half" => 1,
                "float2" | "half2" => 2,
                "float3" | "half3" => 3,
                "float4" | "half4" => 4,
                _ => continue,
            };
            let swizzle = &"xyzw"[..size.min(count)];
            let src = if count == 1 {
                String::new()
            } else {
                format!(".{swizzle}")
            };
            code += &format!("mmeFilled.{dst}.{swizzle}=mmeVertexOut.{name}{src};");
        }
        ensure!(clip, "頂点の出力に POSITION がありません");
    }
    if role == Role::ZPlot {
        code += "mmeFilled.light=mmeFilled.clip;";
    }
    code += "return mmeFilled;";
    Ok(code)
}

// The declared passes remain separately addressable. The generic steps
// only participate in selection when *no* explicit technique matches.
pub(super) fn complete(fx: &mut Effect) -> Result<()> {
    let globals = format!("[[vk::binding(0,0)]] cbuffer FrameData {{float4 mmeData[{ROWS}];}};\n");
    let mut object = None;
    for (label, role) in [
        ("object", Role::Object),
        ("object_ss", Role::Object),
        ("edge", Role::Edge),
        ("shadow", Role::Ground),
        ("zplot", Role::ZPlot),
    ] {
        if fx.variants.iter().any(|v| {
            (v.role == label || v.role.is_empty() && label == "object")
                && v.subsets.is_empty()
                && (role != Role::Object || v.flags.iter().all(Option::is_none))
        }) {
            continue;
        }
        let index = if let (Role::Object, Some(i)) = (role, object) {
            i
        } else {
            let mut pass = compile(fx, &globals, &[], &[], label, "", role, true)?;
            pass.mesh = true;
            let i = fx.steps.len();
            fx.steps.push(Step::Draw(fx.passes.len()));
            fx.passes.push(pass);
            if role == Role::Object {
                object = Some(i);
            }
            i
        };
        fx.defaults.insert(label, index..index + 1);
    }
    Ok(())
}

pub fn material() -> Result<Effect> {
    let mut fx = Effect {
        material: true,
        ..Effect::default()
    };
    complete(&mut fx)?;
    Ok(fx)
}

#[test]
fn standard_colour_inherits_additive_unless_overridden() -> Result<()> {
    let build = |source: &str, role| {
        let globals =
            format!("[[vk::binding(0,0)]] cbuffer FrameData {{float4 mmeData[{ROWS}];}};\n");
        compile(
            &mut Effect::default(),
            &globals,
            &[],
            &lex(source),
            "Main",
            "",
            role,
            true,
        )
    };
    let p = build("", Role::Object)?;
    for role in [Role::Object, Role::Ground, Role::Edge] {
        assert_eq!(
            build("", role)?.blend.unwrap().alpha,
            wgpu::BlendState::ALPHA_BLENDING.alpha
        );
    }
    assert_eq!(
        build("SrcBlend = SRCALPHA ;", Role::Object)?
            .blend
            .unwrap()
            .alpha
            .src_factor,
        wgpu::BlendFactor::SrcAlpha
    );
    let add = p.additive.unwrap();
    assert!(!add.zwrite);
    assert_eq!(add.blend.color.src_factor, wgpu::BlendFactor::SrcAlpha);
    assert_eq!(add.blend.color.dst_factor, wgpu::BlendFactor::One);
    assert_eq!(add.blend.alpha, wgpu::BlendState::ALPHA_BLENDING.alpha);
    assert_eq!(
        p.blend.unwrap().color.dst_factor,
        wgpu::BlendFactor::OneMinusSrcAlpha
    );
    assert!(
        build("ZWriteEnable = true ;", Role::Object)?
            .additive
            .unwrap()
            .zwrite
    );
    for state in [
        "AlphaBlendEnable = false ;",
        "DestBlend = ZERO ;",
        "BlendOp = MAX ;",
    ] {
        assert!(build(state, Role::Object)?.additive.is_none());
    }
    assert!(build("", Role::ZPlot)?.additive.is_none());
    let mut fx = Effect::default();
    let v = lex("float4 V ( float4 p : POSITION ) : POSITION { return p ; }");
    let f = lex("float4 F ( ) : COLOR0 { return float4 ( 1 , 0 , 0 , 1 ) ; }");
    for (state, inherited) in [("", true), ("AlphaBlendEnable = false ;", false)] {
        let source = format!(
            "VertexShader = compile vs_3_0 V ( ) ; PixelShader = compile ps_3_0 F ( ) ; {state}"
        );
        let body = lex(&source);
        let p = compile(
            &mut fx,
            "",
            &[v.as_slice(), f.as_slice()],
            &body,
            "Draw",
            "aux",
            Role::Object,
            true,
        )?;
        assert_eq!(p.additive.is_some(), inherited);
    }
    Ok(())
}
