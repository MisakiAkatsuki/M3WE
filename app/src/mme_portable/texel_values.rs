//! TEXTUREVALUE is a read-only array captured at frame start. A single
//! declaration can be used for geometry with several differently sized
//! materials, or for an inherited target whose owner sets the actual size.
use super::*;

fn length(t: Tokens, values: &HashMap<String, f32>) -> Result<usize> {
    let parts: Vec<_> = t
        .iter()
        .map(|s| {
            values
                .get(*s)
                .map(|n| n.to_string())
                .unwrap_or_else(|| s.to_string())
        })
        .collect();
    let n = num(&parts.iter().map(String::as_str).collect::<Vec<_>>())?;
    ensure!(
        n >= 1. && n < 4294967296. && n.fract() == 0.,
        "TEXTUREVALUE の要素数は正の整数で指定してください"
    );
    Ok(n as usize)
}

pub(super) fn declare(
    t: Tokens,
    values: &HashMap<String, f32>,
    fx: &mut Effect,
    globals: &mut String,
) -> Result<()> {
    let ["float4", array, tail @ ..] = t else {
        bail!("TEXTUREVALUE は float4 の配列で指定してください")
    };
    let mut dims = tail;
    let mut shape = Vec::new();
    while let Some(&"[") = dims.first() {
        let end = dims
            .iter()
            .position(|s| *s == "]")
            .context("TEXTUREVALUE の寸法がありません")?;
        ensure!(shape.len() < 2, "TEXTUREVALUE は1次元または2次元の配列です");
        shape.push(length(&dims[1..end], values)?);
        dims = &dims[end + 1..];
    }
    ensure!(
        !shape.is_empty() && dims.first() == Some(&":"),
        "TEXTUREVALUE の配列を確認してください"
    );
    let target = value(inside(dims, "<", ">")?, "TextureName");
    ensure!(!target.is_empty(), "TEXTUREVALUE に TextureName が必要です");
    let index = fx.samplers.len();
    fx.semantics.insert("TEXTUREVALUE".into());
    // Resolve the source by name after scanning every declaration. Query
    // dimensions in the shader, so arrays do not need to open image files
    // again, and the 1D stride also works with DIB and DDS resources.
    let read = format!("mmeRead{index}");
    *globals += &format!(
        "[[vk::binding({},0)]] Texture2D<float4> {read};\n",
        1 + 2 * index
    );
    let id = fx.arrays.len();
    if shape.len() == 2 {
        *globals += &format!(
            "float4 mmeElement{id}(uint y,uint x) {{ return mmeChannels{index}({read}.Load(int3(x,y,0))); }}\n"
        );
    } else {
        *globals += &format!(
            "float4 mmeElement{id}(uint n) {{ uint w,h; {read}.GetDimensions(w,h); w=max(w,1u); return mmeChannels{index}({read}.Load(int3(n%w,n/w,0))); }}\n"
        );
    }
    register(fx, globals, "float4", array, shape);
    fx.samplers.push(Sample {
        texture: target,
        linear: [false; 2],
        mip_linear: false,
        first_level: 0,
        use_levels: false,
        anisotropy: 1,
        load_only: true,
        address: [wgpu::AddressMode::ClampToEdge; 2],
        address_w: wgpu::AddressMode::ClampToEdge,
    });
    Ok(())
}
// Keep the translated code independent of array length. Indexed uses read
// just the requested texel. Only callers passing an array by value need to
// materialize it, in which case use loops rather than a list of initializers.
pub(super) struct Array {
    ty: &'static str,
    name: String,
    dims: Vec<usize>,
}
pub(super) fn register(
    fx: &mut Effect,
    globals: &mut String,
    ty: &'static str,
    name: &str,
    dims: Vec<usize>,
) {
    let id = fx.arrays.len();
    fx.arrays.push(Array {
        ty,
        name: name.into(),
        dims,
    });
    *globals += &format!("mmeArrayDeclaration{id}\n");
}
pub(super) fn lower(code: &mut String, fx: &Effect) -> Result<()> {
    if fx.arrays.is_empty() {
        return Ok(());
    }
    let mut tokens = lex(code);
    let names: Vec<_> = (0..fx.arrays.len())
        .map(|i| format!("mmeElement{i}"))
        .collect();
    let mut decls = Vec::new();
    for (id, Array { ty, name, dims }) in fx.arrays.iter().enumerate() {
        let mut whole = false;
        for i in 0..tokens.len() {
            if tokens[i] != name || i != 0 && tokens[i - 1] == "." {
                continue;
            }
            let mut pos = i + 1;
            let mut axes = Vec::new();
            for _ in dims {
                if tokens.get(pos) != Some(&"[") {
                    break;
                }
                let len = inside(&tokens[pos..], "[", "]")?.len();
                axes.push((pos, pos + len + 1));
                pos += len + 2;
            }
            if axes.len() != dims.len() {
                whole = true;
                continue;
            }
            tokens[i] = &names[id];
            for (axis, (open, close)) in axes.iter().copied().enumerate() {
                tokens[open] = if axis == 0 { "(" } else { "" };
                tokens[close] = if axis + 1 == dims.len() { ")" } else { "," };
            }
        }
        let mut decl = String::new();
        if whole {
            let (shape, init) = if let [rows, cols] = dims.as_slice() {
                (
                    format!("[{rows}][{cols}]"),
                    format!(
                        "for(uint y=0;y<{rows}u;y++) for(uint x=0;x<{cols}u;x++) a[y][x]=mmeElement{id}(y,x);"
                    ),
                )
            } else {
                let n = dims[0];
                (
                    format!("[{n}]"),
                    format!("for(uint x=0;x<{n}u;x++) a[x]=mmeElement{id}(x);"),
                )
            };
            decl = format!(
                "typedef {ty} mmeArray{id}{shape}; mmeArray{id} mmeLoadArray{id}() {{mmeArray{id} a; {init} return a;}} static mmeArray{id} {name}=mmeLoadArray{id}();"
            );
        }
        decls.push(decl);
    }
    for t in &mut tokens {
        if let Some(id) = t
            .strip_prefix("mmeArrayDeclaration")
            .and_then(|s| s.parse::<usize>().ok())
            && let Some(d) = decls.get(id)
        {
            *t = d
        }
    }
    *code = tokens.join(" ");
    Ok(())
}

pub(super) fn validate(fx: &Effect) -> Result<()> {
    for sample in &fx.samplers {
        let name = &sample.texture;
        ensure!(
            !fx.depths.contains_key(name) && !fx.inactive_depths.contains(name),
            "深度ステンシルの内容は参照できません"
        );
        if !sample.load_only {
            continue;
        }
        if let Some(map) = fx.maps.get(name) {
            ensure!(
                map.view == wgpu::TextureViewDimension::D2,
                "TEXTUREVALUE は2D画像に対応しています"
            );
        } else {
            ensure!(
                fx.textures.contains_key(name)
                    || fx.resources.contains_key(name)
                    || fx.animations.contains_key(name)
                    || fx.images.contains_key(name)
                    || fx.imported_animations.contains(name),
                "TEXTUREVALUE の参照先がありません {name}"
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn parse(s: &str) -> Result<Effect> {
        let input = format!("{s}\ntechnique Plain {{ pass Draw {{ }} }}");
        Effect::parse(
            &input,
            &Options {
                w: 1024,
                h: 768,
                ..Default::default()
            },
        )
    }

    #[test]
    fn texture_rules_disabled_depth_is_not_a_renderable_surface() -> Result<()> {
        let depth = "texture2D z : RenderDepthStencilTarget < int Width = 0 ; int Height = 0 ; > ;";
        let fx = parse(depth)?;
        assert!(fx.inactive_depths.contains("z") && !fx.depths.contains_key("z"));
        assert!(parse(&format!("shared {depth}")).is_err());
        assert!(parse(&depth.replace("Height = 0", "Height = 1")).is_err());
        Ok(())
    }

    #[test]
    fn texture_rules_reject_conflicting_declarations() {
        for (decl, reason) in [
            (
                r#"texture2D a < string ResourceType = "CUBE" ; > ;"#,
                "ResourceType",
            ),
            (
                "texture a < int Width = 8 ; int2 Dimensions = { 8 , 8 } ; > ;",
                "Dimensions",
            ),
            (
                "texture a < float2 ViewportRatio = { 1 , 1 } ; int Height = 2 ; > ;",
                "Dimensions",
            ),
            (
                "texture3D a < float2 ViewportRatio = { 1 , 1 } ; int3 Dimensions = { 8 , 8 , 2 } ; > ;",
                "Dimensions",
            ),
            ("texture a < int Depth = 4 ; > ;", "Depth"),
            ("textureCUBE a : RENDERCOLORTARGET ;", "RENDERCOLORTARGET"),
            (
                "texture a : RENDERCOLORTARGET < int Levels = 2 ; > ;",
                "MipLevels",
            ),
            (
                "texture a : OFFSCREENRENDERTARGET < int MipLevels = 3 ; > ;",
                "MipLevels",
            ),
            (
                "texture z : RENDERDEPTHSTENCILTARGET ; sampler p = sampler_state { Texture = < z > ; } ;",
                "深度",
            ),
            (
                r#"float4 rows [ 4 ] : TEXTUREVALUE < string TextureName = "z" ; > ; texture z : RENDERDEPTHSTENCILTARGET ;"#,
                "深度",
            ),
            ("float4 rows [ 8 ] : TEXTUREVALUE < > ;", "TextureName"),
            (
                r#"float4 rows [ 1 ] : TEXTUREVALUE < string TextureName = "a" ; > ; texture3D a ;"#,
                "2D",
            ),
            (
                r#"float4 rows [ 0 ] : TEXTUREVALUE < string TextureName = "a" ; > ; texture2D a ;"#,
                "要素数",
            ),
            (
                r#"float4 rows [ 15 ] [ 18 ] [ 2 ] : TEXTUREVALUE < string TextureName = "a" ; > ; texture2D a ;"#,
                "1次元または2次元",
            ),
        ] {
            let e = parse(decl).err().unwrap_or_else(|| panic!("{decl}"));
            assert!(format!("{e:#}").contains(reason), "{decl} => {e:#}");
        }
    }

    #[test]
    fn texture_rules_forward_names_and_extent() -> Result<()> {
        let fx = parse(
            r#"
        static const int side = 16 ;
        float4 span [ 257 ] : TEXTUREVALUE < string TextureName = "image" ; > ;
        float4 large [ 15 ] [ 18 ] : TEXTUREVALUE < string TextureName = "image" ; > ;
        float4 pixels [ side * side ] : TEXTUREVALUE < string TextureName = "image" ; > ;
        float4 mat [ 4 ] [ 4 ] : TEXTUREVALUE < string TextureName = "base" ; > ;
        texture2D base : MATERIALTEXTURE ;
        texture image < int2 Dimensions = { 16 , 16 } ; > ;
        texture2D farZ : RENDERDEPTHSTENCILTARGET < float2 ViewportRatio = { 2.0 , 2.0 } ; string Format = "D24S8" ; > ;
        texture nearZ : RENDERDEPTHSTENCILTARGET < int3 Dimensions = { 2048 , 1536 , 1 } ; > ;
        texture2D first : OFFSCREENRENDERTARGET < int Width = 32 ; int Height = 8 ; int Levels = 0 ; float ClearDepth = 0.25 ; > ;
        texture2D next : OFFSCREENRENDERTARGET ;
        "#,
        )?;
        assert_eq!(fx.depths["farZ"], (2048, 1536, channels::Depth::DEFAULT));
        assert_eq!(fx.depths["nearZ"], fx.depths["farZ"]);
        assert_eq!(fx.levels["first"], 6);
        assert_eq!(fx.levels["next"], 1);
        assert_eq!(fx.scenes[0].clear_depth, 0.25);
        assert!(!fx.scenes[1].antialias);
        assert_eq!(fx.scenes[1].clear_depth, 1.);
        assert!(fx.samplers[..2].iter().all(|s| s.load_only));
        Ok(())
    }

    #[test]
    fn texture_rules_light_annotations() {
        for (ty, name, obj) in [
            ("float3", "TOONCOLOR", "Light"),
            ("float", "SPECULARPOWER", "Light"),
            ("float4", "EMISSIVE", "Light"),
            ("float3", "AMBIENT", "Camera"),
            ("float3", "POSITION", "Geometry"),
            ("float3", "SPECULARPOWER", "Geometry"),
            ("float2", "SPECULAR", "Geometry"),
            ("float", "EDGECOLOR", "Geometry"),
        ] {
            let decl = format!(r#"{ty} subject : {name} < string Object = "{obj}" ; > ;"#);
            let e = parse(&decl).err().unwrap_or_else(|| panic!("{decl}"));
            assert!(e.to_string().contains(name), "{decl} => {e:#}");
        }
    }
}
