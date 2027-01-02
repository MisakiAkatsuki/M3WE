//! Decode the Effects framework outside HLSL. Slang has already expanded
//! macros and separated tokens. Quoted annotation values may contain spaces.
use super::*;
use std::collections::BTreeMap;
#[path = "script.rs"]
mod script;
#[path = "standard.rs"]
pub(super) mod standard;
#[path = "texel_values.rs"]
mod texel_values;
#[path = "narrow.rs"]
mod narrow;
#[path = "noise.rs"]
mod noise;
pub use script::{ColorValue, DepthValue, Step};
pub(super) use script::subsets;

pub(super) type Tokens<'a> = &'a [&'a str];
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Role {
    #[default]
    Object,
    Edge,
    Ground,
    ZPlot,
}

// The scene's additive flag can change while a compiled effect is in use.
// A standard pixel stage inherits it unless the pass supplied its own blend.
#[derive(Clone, Copy)]
pub(super) struct AdditiveState {
    pub blend: wgpu::BlendState,
    pub zwrite: bool,
}

pub struct Pass {
    pub(super) candidate: Option<std::sync::Arc<Candidate>>,
    pub role: Role,
    pub cull: Option<Option<wgpu::Face>>,
    pub fill: wgpu::PolygonMode,
    pub sample_mask: u32,
    pub zwrite: bool,
    pub compare: wgpu::CompareFunction,
    pub masks: [wgpu::ColorWrites; 4],
    pub blend: Option<wgpu::BlendState>,
    pub(super) additive: Option<AdditiveState>,
    pub target: String,
    pub extra: Vec<String>,
    pub name: String,
    pub vs: String,
    pub ps: String,
    pub source: String,
    pub vertices: Vec<wgpu::VertexAttribute>,
    pub mesh: bool,
    pub depth: String,
    pub stencil: wgpu::StencilState,
    pub reference: u32,
    pub bias: wgpu::DepthBiasState,
    pub blend_factor: wgpu::Color,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Texture {
    pub w: u32,
    pub h: u32,
    pub(super) color: channels::Color,
}
pub struct Sample {
    pub texture: String,
    pub linear: [bool; 2],
    pub mip_linear: bool,
    pub first_level: u32,
    pub use_levels: bool,
    pub anisotropy: u16,
    pub load_only: bool,
    pub address: [wgpu::AddressMode; 2],
    pub address_w: wgpu::AddressMode,
}
impl Sample {
    pub(super) fn filtering(&self) -> bool {
        !self.load_only && (self.anisotropy > 1 || self.mip_linear || self.linear.contains(&true))
    }
    pub fn source(&self, targets: &HashMap<String, playback::Target>) -> String {
        if self.load_only {
            let previous = format!("$frame:{}", self.texture);
            if targets.contains_key(&previous) {
                return previous;
            }
        }
        self.texture.clone()
    }
    pub(super) fn sampler(&self, device: &wgpu::Device) -> wgpu::Sampler {
        use wgpu::FilterMode;
        let [u, v] = self.address;
        let [min_filter, mag_filter] = self.linear.map(|f| {
            if f || self.anisotropy > 1 {
                FilterMode::Linear
            } else {
                FilterMode::Nearest
            }
        });
        device.create_sampler(&wgpu::SamplerDescriptor {
            address_mode_u: u,
            address_mode_v: v,
            address_mode_w: self.address_w,
            min_filter,
            mag_filter,
            mipmap_filter: if self.mip_linear || self.anisotropy > 1 {
                FilterMode::Linear
            } else {
                FilterMode::Nearest
            },
            anisotropy_clamp: self.anisotropy,
            // D3DTEXF_NONE disables mip selection even for explicit LOD.
            lod_min_clamp: self.first_level as f32,
            lod_max_clamp: if self.use_levels {
                32.0
            } else {
                self.first_level as f32
            },
            ..Default::default()
        })
    }
}
#[derive(Default)]
pub struct Effect {
    pub layout: iteration::Layout,
    arrays: Vec<texel_values::Array>,
    pub deferred_values: bool,
    pub textures: BTreeMap<String, Texture>,
    pub(super) pages: HashMap<String, super::pages::Pages>,
    pub samplers: Vec<Sample>,
    pub passes: Vec<Pass>,
    pub steps: Vec<Step>,
    pub depths: BTreeMap<String, (u32, u32, channels::Depth)>,
    pub inactive_depths: std::collections::BTreeSet<String>,
    pub shared_depths: HashMap<String, attachments::DepthViews>,
    pub implicit_depths: std::collections::BTreeSet<String>,
    pub scene: String,
    pub scene_depth: String,
    pub background: [f32; 4],
    pub explicit_clear: bool,
    pub external_color: Option<ColorValue>,
    pub external_depth: Option<DepthValue>,
    pub shared: std::collections::BTreeSet<String>,
    pub signatures: HashMap<String, (String, String)>,
    pub inherited: std::collections::BTreeSet<String>,
    pub value_reads: std::collections::BTreeSet<String>,
    pub value_writes: std::collections::BTreeSet<String>,
    pub semantics: std::collections::BTreeSet<String>,
    pub unbound_semantics: std::collections::BTreeSet<String>,
    pub order: String,
    pub class: String,
    pub overlay: bool,
    pub resources: HashMap<String, PathBuf>,
    pub maps: BTreeMap<String, asset::Map>,
    pub animations: HashMap<String, animation::Playback>,
    pub imported_animations: std::collections::BTreeSet<String>,
    pub levels: HashMap<String, u32>,
    pub scenes: Vec<Offscreen>,
    pub material: bool,
    pub variants: Vec<Variant>,
    pub declared_passes: usize,
    pub defaults: BTreeMap<&'static str, std::ops::Range<usize>>,
    pub images: HashMap<String, String>,
}
pub struct Variant {
    pub subsets: Vec<std::ops::RangeInclusive<usize>>,
    pub role: String,
    pub flags: [Option<bool>; 3],
    pub range: std::ops::Range<usize>,
}

// Pass annotations are scoped to that pass. Looking inside the whole
// technique for Script can pick up "Draw=Geometry" from its first pass.
fn annotation<'a>(tokens: Tokens<'a>) -> Tokens<'a> {
    &tokens[..tokens
        .iter()
        .position(|&v| v == "{")
        .unwrap_or(tokens.len())]
}

// Resolve named state blocks once, leaving explicit states on this pass
// first so they take precedence over the shared settings.
// A state enumerator can be spelled either as an Effects token or as
// the corresponding D3D9 constant. Never strip prefixes on user strings.
fn enumerator(t: Tokens, key: &str, prefix: &str) -> String {
    let s = value(t, key).to_ascii_uppercase();
    s.strip_prefix(prefix).unwrap_or(&s).to_owned()
}

fn states<'a>(pass: Tokens<'a>, blocks: &HashMap<&'a str, Tokens<'a>>) -> Result<Vec<&'a str>> {
    let body = inside(pass, "{", "}")?;
    let mut result = body.to_vec();
    if let Some(block) = assignments(body, "StateBlock") {
        let name = inside(block, "(", ")")?.first().context("StateBlock")?;
        result.extend_from_slice(
            blocks
                .get(name)
                .copied()
                .context("StateBlock が見つかりません")?,
        );
    }
    Ok(result)
}

pub(super) fn lex(s: &str) -> Vec<&str> {
    let mut rest = s.trim_start();
    let mut tokens = Vec::new();
    while !rest.is_empty() {
        let n = if let Some(quoted) = rest.strip_prefix('"') {
            quoted
                .match_indices('"')
                .find(|(i, _)| !quoted[..*i].ends_with('\\'))
                .map(|(i, _)| i + 2)
                .unwrap_or(rest.len())
        } else {
            rest.find(char::is_whitespace).unwrap_or(rest.len())
        };
        tokens.push(&rest[..n]);
        rest = rest[n..].trim_start()
    }
    tokens
}
pub(super) fn inside<'a>(t: Tokens<'a>, open: &str, close: &str) -> Result<Tokens<'a>> {
    let k = t
        .iter()
        .position(|x| *x == open)
        .with_context(|| format!("{open} がありません"))?;
    let mut depth = 0;
    for (i, &x) in t.iter().enumerate().skip(k + 1) {
        if x == close {
            if depth == 0 {
                return Ok(&t[k + 1..i]);
            }
            depth -= 1
        }
        if x == open {
            depth += 1
        }
    }
    bail!("{close} がありません")
}
pub(super) fn assignments<'a>(t: Tokens<'a>, key: &str) -> Option<Tokens<'a>> {
    let p = t
        .windows(2)
        .position(|w| w[0].eq_ignore_ascii_case(key) && w[1] == "=")?
        + 2;
    let vals = &t[p..];
    Some(&vals[..vals.iter().position(|s| *s == ";").unwrap_or(vals.len())])
}
pub(super) fn value(t: Tokens, key: &str) -> String {
    assignments(t, key)
        .unwrap_or_default()
        .iter()
        .map(|s| s.trim_matches('"'))
        .collect()
}
fn items(mut t: Tokens) -> Result<Vec<Tokens>> {
    let mut result = Vec::new();
    while !t.is_empty() {
        if t[0] == ";" {
            t = &t[1..];
            continue;
        }
        let (mut depth, mut ann, mut end) = (0, false, 0);
        for (k, &word) in t.iter().enumerate() {
            match word {
                "<" if depth == 0 && !t[..k].contains(&"=") => ann = true,
                ">" if depth == 0 => ann = false,
                "{" => depth += 1,
                "}" => {
                    depth -= 1;
                    ensure!(depth >= 0, "FX の括弧が不正です");
                    if depth == 0 && !ann {
                        end = k + 1;
                        break;
                    }
                }
                ";" if depth == 0 && !ann => {
                    end = k;
                    break;
                }
                _ => {}
            }
        }
        ensure!(end > 0, "FX の宣言を確認してください {}", t[0]);
        result.push(&t[..end]);
        t = &t[end..]
    }
    Ok(result)
}
pub(super) fn arguments<'a>(t: Tokens<'a>) -> Vec<Tokens<'a>> {
    if t.is_empty() {
        return vec![];
    }
    let mut d = 0;
    t.split(|&x| {
        match x {
            "(" | "[" => d += 1,
            ")" | "]" => d -= 1,
            _ => {}
        }
        x == "," && d == 0
    })
    .collect()
}
// Dimension annotations are constant arithmetic, never executable scripts.
pub(super) fn num(t: Tokens) -> Result<f32> {
    fn apply(op: &str, values: &mut Vec<f32>) -> Result<()> {
        let b = values.pop().context("FX の数値が必要です")?;
        let v = match op {
            "neg" => -b,
            "pos" => b,
            "log2" => b.log2(),
            "ceil" => b.ceil(),
            "floor" => b.floor(),
            "abs" => b.abs(),
            "sqrt" => b.sqrt(),
            "+" => values.pop().context("FX の数値が必要です")? + b,
            "-" => values.pop().context("FX の数値が必要です")? - b,
            "*" => values.pop().context("FX の数値が必要です")? * b,
            "/" => values.pop().context("FX の数値が必要です")? / b,
            _ => bail!("FX の数値式の括弧を確認してください"),
        };
        values.push(v);
        Ok(())
    }
    let priority = |s: &str| match s {
        "neg" | "pos" | "log2" | "ceil" | "floor" | "abs" | "sqrt" => 3,
        "*" | "/" => 2, "+" | "-" => 1, _ => 0
    };
    let mut values = Vec::new();
    let mut ops: Vec<&str> = Vec::new();
    let mut operand = true;
    for &token in t {
        match token {
            "(" if operand => ops.push(token),
            "log2" | "ceil" | "floor" | "abs" | "sqrt" if operand => ops.push(token),
            "+" | "-" if operand => ops.push(if token == "-" { "neg" } else { "pos" }),
            ")" if !operand => loop {
                let op = ops.pop().context("FX の数値式の括弧を確認してください")?;
                if op == "(" {break}
                apply(op, &mut values)?;
            },
            "+" | "-" | "*" | "/" if !operand => {
                while ops.last().is_some_and(|op| priority(op) >= priority(token)) {
                    apply(ops.pop().unwrap(), &mut values)?;
                }
                ops.push(token);
                operand = true;
            }
            _ if operand => {
                let number = token.trim_end_matches(['u','U','l','L']);
                values.push(if let Some(hex) = number.strip_prefix("0x").or_else(|| number.strip_prefix("0X")) {
                    u32::from_str_radix(hex, 16)? as f32
                } else {
                    number.trim_end_matches(['f','F']).parse::<f32>()
                        .with_context(|| format!("FX の数値を確認してください {token}"))?
                });
                operand = false;
            }
            _ => bail!("FX の数値式が不正です"),
        }
    }
    ensure!(!operand, "FX の数値式が不正です");
    while let Some(op) = ops.pop() {
        apply(op, &mut values)?;
    }
    ensure!(values.len() == 1, "FX の数値式が不正です");
    Ok(values[0])
}
pub(super) fn numbers(t: Tokens) -> Result<Vec<f32>> {
    let v = if t.is_empty() {
        bail!("FX の数値がありません")
    } else if t.starts_with(&["{"]) {
        inside(t, "{", "}")?
    } else if t[0].starts_with("float") {
        inside(t, "(", ")")?
    } else {
        t
    };
    arguments(v).into_iter().map(num).collect()
}
fn dimensions(t: Tokens, o: &Options) -> Result<(u32, u32)> {
    let [w, h, _] = asset::dimensions(t, o, false)?;
    let size = (w.unwrap_or(o.w), h.unwrap_or(o.h));
    ensure!(size.0 != 0 && size.1 != 0, "テクスチャの寸法を確認してください");
    Ok(size)
}
fn uniform(ty: &str, semantic: &str, ann: Tokens, o: &Options) -> Result<Option<String>> {
    if let Some(base) = semantic.strip_suffix("TRANSPOSE") {
        ensure!(!base.ends_with("TRANSPOSE"), "行列の指定を確認してください");
        return Ok(uniform(ty, base, ann, o)?.map(|expr| format!("transpose({expr})")));
    }
    let control = value(ann, "name");
    let self_ = control.eq_ignore_ascii_case("(self)")
        || (o.offscreen && control.eq_ignore_ascii_case("(OffscreenOwner)"));
    let object = value(ann, "Object");
    let light = object.eq_ignore_ascii_case("Light");
    let geometry = object.eq_ignore_ascii_case("Geometry");
    if matches!(
        semantic,
        "DIFFUSE"
            | "AMBIENT"
            | "SPECULAR"
            | "EMISSIVE"
            | "SPECULARPOWER"
            | "TOONCOLOR"
            | "EDGECOLOR"
            | "GROUNDSHADOWCOLOR"
    ) {
        ensure!(
            if semantic == "SPECULARPOWER" {
                ty == "float"
            } else {
                matches!(ty, "float3" | "float4")
            },
            "{semantic} の型を確認してください"
        );
        // The 0.37 examples also omit Object on several geometry colors.
        ensure!(
            object.is_empty() || light || geometry,
            "{semantic} の Object は Geometry または Light です"
        );
        ensure!(
            !light || !matches!(semantic, "SPECULARPOWER" | "EMISSIVE" | "TOONCOLOR"),
            "{semantic} は Light に使用できません"
        );
    } else if matches!(semantic, "POSITION" | "DIRECTION") {
        ensure!(
            object.is_empty() || light || object.eq_ignore_ascii_case("Camera"),
            "{semantic} の Object は Camera または Light です"
        );
    }

    let matrix = |k| {
        format!(
            "float4x4(mmeData[{k}],mmeData[{}],mmeData[{}],mmeData[{}])",
            k + 1,
            k + 2,
            k + 3
        )
    };
    let vector = |k| format!("mmeData[{k}]{}", if ty == "float4" { "" } else { ".xyz" });
    let v = match semantic {
        "DIFFUSE" | "AMBIENT" if !light => vector(SURFACE_DIFFUSE),
        "EMISSIVE" => vector(SURFACE_EMISSION),
        "SPECULAR" if !light => vector(SURFACE_SPECULAR),
        "SPECULARPOWER" => format!("mmeData[{SURFACE_POWER}].x"),
        "EDGECOLOR" => vector(24),
        "GROUNDSHADOWCOLOR" => vector(GROUND),
        "TOONCOLOR" => vector(55),
        "MULTIPLYINGSPHERETEXTURE" => vector(56),
        "ADDINGSPHERETEXTURE" => vector(57),
        "MULTIPLYINGTOONTEXTURE" => vector(58),
        "ADDINGTOONTEXTURE" => vector(59),
        "DIFFUSE" => vector(LAMP_DIFFUSE),
        "AMBIENT" => vector(LAMP_AMBIENT),
        "SPECULAR" => vector(4),
        "MULTIPLYINGTEXTURE" => vector(25),
        "ADDINGTEXTURE" => vector(26),
        "VIEWPORTPIXELSIZE" => "mmeData[0].xy".into(),
        "TIME" | "ELAPSEDTIME" => {
            let row = if matches!(
                value(ann, "SyncInEditMode").to_ascii_uppercase().as_str(),
                "TRUE" | "1"
            ) {
                o.inputs
                    .fetch_or(viewer::TIMELINE, std::sync::atomic::Ordering::Relaxed);
                0
            } else {
                o.inputs
                    .fetch_or(viewer::CLOCK, std::sync::atomic::Ordering::Relaxed);
                INPUT
            };
            format!(
                "mmeData[{row}].{}",
                if semantic == "TIME" { 'z' } else { 'w' }
            )
        }
        "MOUSEPOSITION" | "LEFTMOUSEDOWN" | "MIDDLEMOUSEDOWN" | "RIGHTMOUSEDOWN" => {
            o.inputs
                .fetch_or(viewer::POINTER, std::sync::atomic::Ordering::Relaxed);
            let (offset, swizzle) = match semantic {
                "MOUSEPOSITION" => (0, ".xy"),
                "LEFTMOUSEDOWN" => (1, ""),
                "MIDDLEMOUSEDOWN" => (2, ""),
                _ => (3, ""),
            };
            format!("mmeData[{}]{swizzle}", INPUT + offset)
        }
        "VIEW" if light => matrix(LIGHT_VIEW),
        "VIEWINVERSE" if light => matrix(LIGHT_VIEW_INVERSE),
        "PROJECTION" if light => matrix(LIGHT_PROJECTION),
        "PROJECTIONINVERSE" if light => matrix(LIGHT_PROJECTION_INVERSE),
        "PROJECTIONINVERSE" => matrix(CAMERA_PROJECTION_INVERSE),
        "VIEWPROJECTIONINVERSE" if light => matrix(LIGHT_VP_INVERSE),
        "WORLDVIEW" if light => format!("mul({},{})", matrix(31), matrix(LIGHT_VIEW)),
        "WORLDVIEWINVERSE" if light => {
            format!("mul({},{})", matrix(LIGHT_VIEW_INVERSE), matrix(51))
        }
        "WORLDVIEWPROJECTIONINVERSE" if light => {
            format!("mul({},{})", matrix(LIGHT_VP_INVERSE), matrix(51))
        }
        "VIEW" => matrix(35),
        "WORLDVIEW" => matrix(5),
        "VIEWINVERSE" => matrix(47),
        "WORLDVIEWINVERSE" => matrix(27),
        "WORLDINVERSE" => matrix(51),
        "WORLD" => matrix(31),
        "PROJECTION" => matrix(9),
        "VIEWPROJECTION" if !light => matrix(39),
        "WORLDVIEWPROJECTION" if light => format!("mul({},{})", matrix(31), matrix(62)),
        "VIEWPROJECTION" if light => matrix(62),
        "WORLDVIEWPROJECTION" => matrix(13),
        "VIEWPROJECTIONINVERSE" => matrix(43),
        "WORLDVIEWPROJECTIONINVERSE" => matrix(17),
        "POSITION" if light => {
            if ty == "float4" {
                "float4(-mmeData[3].xyz,0)".into()
            } else {
                "-mmeData[3].xyz".into()
            }
        }
        "POSITION" => vector(1),
        "DIRECTION" => vector(if light { 3 } else { 2 }),
        "CONTROLOBJECT" => {
            if !control.is_empty() {
                let item = value(ann, "item");
                let file = if self_ {
                    o.owner.clone()
                } else {
                    control
                        .rsplit(['/', '\\'])
                        .next()
                        .unwrap_or_default()
                        .to_owned()
                };
                let file = if self_ {
                    file
                } else {
                    assignment::controller(&o.controllers, &file).to_owned()
                };
                let c = Control {
                    origin: o.binding_layer.filter(|i| *i != o.layer),
                    offscreen_owner: if self_ { o.offscreen_owner } else { None },
                    file,
                    item,
                    scalar: matches!(ty, "float" | "int"),
                    visible: ty == "bool",
                    owner: self_,
                    current: control.eq_ignore_ascii_case("(self)"),
                };
                let start = c.register(o)?;
                match ty {
                    "float4x4" => matrix(start),
                    "bool" => format!("(mmeData[{}].w!=0)", start + 3),
                    "float" | "int" => format!("mmeData[{start}].x"),
                    "float3" | "float4" => vector(start + 3),
                    _ => bail!("未対応のコントローラー型 {ty}"),
                }
            } else if ty.ends_with("4x4") {
                "float4x4(1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1)".into()
            } else {
                format!("({ty})0")
            }
        }
        // D3DX stores user semantics without assigning them a host value.
        // Leave their initializer (or static zero initialization) intact.
        _ => return Ok(None),
    };
    Ok(Some(v))
}
struct Call<'a> {
    name: &'a str,
    args: Vec<Tokens<'a>>,
}
fn call<'a>(t: Tokens<'a>, key: &str) -> Result<Call<'a>> {
    let a = assignments(t, key).with_context(|| format!("{key} の指定が必要です"))?;
    ensure!(
        a.len() >= 5 && a[0].eq_ignore_ascii_case("compile"),
        "{key} は compile 指定に対応しています"
    );
    Ok(Call {
        name: a[2],
        args: arguments(inside(a, "(", ")")?),
    })
}

fn function(
    t: Tokens,
    c: &Call,
    globals: &str,
    mut layout: Option<&mut Vec<wgpu::VertexAttribute>>,
    role: Role,
    states: Tokens,
    bridge: bool,
    mesh: bool,
) -> Result<String> {
    let params = inside(t, "(", ")")?;
    let body = inside(t, "{", "}")?;
    let mut keep = vec![];
    let mut locals = String::new();
    let mut aliases = HashMap::new();
    let mut args = c.args.iter();
    let mut params_flat = Vec::new();
    let mut vertex_position = None;
    let mut vertex_normal = None;
    for param in arguments(params) {
        if layout.is_some()
            && let [ty, name] = param
            && let Some((_, rest)) = globals.split_once(&format!("struct {ty} {{"))
        {
            let (fields, _) = rest.split_once('}').context("頂点構造体が不正です")?;
            locals += &format!("{ty} {name}=({ty})0; ");
            for field in fields.split(';').map(str::trim).filter(|f| !f.is_empty()) {
                let words = field.split_whitespace().collect::<Vec<_>>();
                let [format, member, ":", semantic] = words.as_slice() else {
                    bail!("頂点フィールドを確認してください {field}")
                };
                if semantic.eq_ignore_ascii_case("_INDEX") {
                    ensure!(*format == "int", "_INDEX は int で指定してください");
                    keep.push("uint mmeVertex : SV_VertexID".to_string());
                    locals += &format!("{name}.{member}=(int)mmeVertex; ");
                    continue;
                }
                params_flat.push(vec![
                    *format,
                    *member,
                    ":",
                    if *semantic == "SV_Position" {
                        "POSITION"
                    } else {
                        *semantic
                    },
                ]);
                locals += &format!("{name}.{member}={member}; ");
            }
        } else {
            params_flat.push(param.to_vec())
        }
    }
    for param in &params_flat {
        let a = param.as_slice();
        if let ["uniform", ty, name] = a {
            let expr = args.next().context("シェーダーの引数が不足しています")?;
            if ty.starts_with("sampler") {
                ensure!(expr.len() == 1, "サンプラー引数を確認してください");
                aliases.insert(*name, expr[0]);
            } else {
                locals += &format!("{ty} {name} = {}; ", expr.join(" "))
            }
        } else if layout.is_some() && a.contains(&"out") {
            // An out parameter beside the result struct is a varying,
            // not an input vertex stream. FXC discards unwritten outputs.
            // Keeping them can shadow a semantic in the returned struct.
            if !matches!(a, [.., name, ":", _] if !body.contains(name)) {
                keep.push(a.join(" ").replace(": POSITION", ": SV_Position"));
            }
        } else if layout.is_none() && a.len() >= 4 && a[a.len() - 2] == ":"
            && !a.contains(&"out") && !a.contains(&"inout")
            && !body.contains(&a[a.len() - 3])
        {
            // FXC prunes unused fragment arguments. Keeping them can
            // incorrectly require a TEXCOORD the vertex shader never emits.
            continue;
        } else if layout.is_some()
            && let ["int", name, ":", sem] = a
            && sem.eq_ignore_ascii_case("_INDEX")
        {
            keep.push("uint mmeVertex : SV_VertexID".to_owned());
            locals += &format!("int {name} = (int)mmeVertex; ");
        } else if layout.is_none() && a.len() >= 4 && a[a.len() - 2] == ":"
            && !a.contains(&"out") && !a.contains(&"inout")
            && let Some((record, member, swizzle)) = params_flat.iter().find_map(|param| {
                let [ty, record] = param.as_slice() else { return None };
                let (_, rest) = globals.split_once(&format!("struct {ty} {{"))?;
                let (fields, _) = rest.split_once('}')?;
                fields.split(';').find_map(|f| {
                    let (left, semantic) = f.split_once(':')?;
                    let field = left.split_whitespace().collect::<Vec<_>>();
                    if field.len() != 2 || !semantic.trim().eq_ignore_ascii_case(a.last()?) {
                        return None;
                    }
                    let dest = a[a.len()-4];
                    let suffix = match (field[0],dest) {
                        (x,y) if x == y => "",
                        ("float4","float3") => ".xyz",
                        ("float4"|"float3","float2") => ".xy",
                        ("float4"|"float3"|"float2","float") => ".x",
                        _ => return None,
                    };
                    Some((*record, field[1], suffix))
                })
            })
        {
            // The struct field and the separate parameter read one D3D9
            // interpolator. Slang would otherwise allocate another location.
            locals += &format!("{} {} = {record}.{member}{swizzle}; ", a[a.len()-4], a[a.len()-3]);
        } else if let Some(attributes) = layout.as_mut()
            && a.contains(&":")
        {
            let semantic = a.last().context("頂点の入力がありません")?.to_ascii_uppercase();
            let slot = match semantic.as_str() {
                "POSITION" | "POSITION0" => 0,
                "TEXCOORD" | "TEXCOORD0" => 1,
                "NORMAL" | "NORMAL0" => 2,
                "TEXCOORD1" => 3,
                "TEXCOORD2" => 4,
                "TEXCOORD3" => 5,
                "TEXCOORD4" => 6,
                s => bail!("未対応の頂点入力 {s}"),
            };
            let format = match a.iter().find(|s| s.starts_with("float")).copied() {
                Some("float4") => wgpu::VertexFormat::Float32x4,
                Some("float3") => wgpu::VertexFormat::Float32x3,
                Some("float2") => wgpu::VertexFormat::Float32x2,
                _ => bail!("頂点属性は float2〜4 に対応しています"),
            };
            if matches!(
                format,
                wgpu::VertexFormat::Float32x3 | wgpu::VertexFormat::Float32x4
            ) {
                let symbol = a[a.len() - 3];
                if slot == 0 {
                    vertex_position = Some(symbol);
                }
                if slot == 2 && format == wgpu::VertexFormat::Float32x4 {
                    vertex_normal = Some(symbol);
                }
            }
            attributes.push(wgpu::VertexAttribute {
                format,
                offset: 16 * slot,
                shader_location: attributes.len() as u32,
            });
            // Slang reserves TEXCOORD1 before assigning locations to NORMAL
            // and TEXCOORD0. Use one contiguous series on inputs only. The
            // actual offsets above still follow the original MMD semantics.
            keep.push(format!(
                "{} TEXCOORD{}",
                a[..a.len() - 1].join(" "),
                attributes.len() - 1
            ));
        } else {
            keep.push(a.join(" "))
        }
    }
    // MMD feeds the edge and projected ground silhouettes to these passes.
    // The source stream packs the per-vertex edge weight in normal.w; never
    // expose this implementation detail to an effect asking for NORMAL0.
    if mesh && let Some(name) = vertex_normal {
        locals.insert_str(0, &format!("{name}.w = 0.; "));
    }
    if let Some(attributes) = layout.as_mut()
        && matches!(role, Role::Edge | Role::Ground)
        && let Some(name) = vertex_position
    {
        let i = attributes.len();
        attributes.push(wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x4,
            offset: 32,
            shader_location: i as u32,
        });
        keep.push(format!("float4 mmeOutlineNormal : TEXCOORD{i}"));
        let mut prep = format!(
            r#"
            float4 mmeStroke = mmeData[{STROKE}];
            float mmeEdgeScale = max(mmeOutlineNormal.w, 0.);
            float4 mmePoint = float4({name}.xyz,1.);
            float mmeWidth = mmeStroke.x;
            if (mmeStroke.z > 0.) {{
                float4x4 mmeWvp = float4x4(mmeData[13],mmeData[14],mmeData[15],mmeData[16]);
                mmeWidth = mmeStroke.z * mmeStroke.y * max(0., mul(mmePoint, mmeWvp).w);
                mmeEdgeScale = min(mmeEdgeScale,1.);
            }}
            if (mmeStroke.w > 0. && mmeEdgeScale == 0.) mmeEdgeScale = 1.;
            mmePoint.xyz += mmeOutlineNormal.xyz * (mmeEdgeScale * mmeWidth);
        "#
        );
        if role == Role::Ground {
            prep += r#"
                float4x4 mmeWorld = float4x4(mmeData[31],mmeData[32],mmeData[33],mmeData[34]);
                float4x4 mmeInverse = float4x4(mmeData[51],mmeData[52],mmeData[53],mmeData[54]);
                mmePoint = mul(mmePoint, mmeWorld);
                mmePoint.xyz += mmeData[3].xyz * (mmePoint.y / max(0.05,-mmeData[3].y));
                mmePoint.y = 0.1;
                mmePoint = mul(mmePoint,mmeInverse);
            "#;
        }
        prep += &format!("{name}.xyz = mmePoint.xyz; ");
        locals.insert_str(0, &prep);
    }
    ensure!(args.next().is_none(), "シェーダーの引数が多すぎます");
    let k = t
        .iter()
        .position(|s| *s == "(")
        .context("シェーダーの括弧がありません")?;
    let ret = &t[k + params.len() + 2..t.len() - body.len() - 2];
    let mut code = body
        .iter()
        .map(|word| aliases.get(word).copied().unwrap_or(word).to_string())
        .collect::<Vec<_>>();
    let fragment = layout.is_none();
    let wrapped = keep.iter().any(|s| s.starts_with("out "));
    let (signature, outputs) = if let Some(attributes) = layout {
        let pass_result = if bridge {
            standard::vertex_output(t[0], globals, role, attributes, &mut keep)?
        } else {
            "return mmeVertexOut;".to_string()
        };
        raster_position(t[0], globals, &mut code, &pass_result)?;
        if bridge {
            (format!("MmeSurface {}", c.name), String::new())
        } else {
            (t[..k].join(" "), ret.join(" "))
        }
    } else {
        if !wrapped {
            pixel_outputs(states, t[0], globals, &mut code)?;
        }
        (t[..k].join(" "), ret.join(" "))
    };
    let outputs = outputs
            .replace(": COLOR0", ": SV_Target")
            .replace(": COLOR", ": SV_Target")
            .replace(": POSITION", ": SV_Position")
            .replace(": DEPTH0", ": SV_Depth")
            .replace(": DEPTH", ": SV_Depth");
    let contents = format!("{locals} {}", code.join(" "));
    if wrapped {
        // An out parameter in a WGSL entry would become a pointer with no
        // binding. Keep it on an ordinary helper and let Slang flatten a
        // single returned struct into the declared SM3 semantics instead.
        let ty = signature.split_whitespace().next().context("出力の型を確認してください")?;
        let mut params = Vec::new();
        let mut values = Vec::new();
        let mut fields = String::new();
        let mut call = String::new();
        if ty != "void" {
            fields += &format!("{ty} result {outputs}; ");
            call += "mmeResult.result = ";
        }
        for (i, p) in keep.iter().enumerate() {
            if let Some(out) = p.strip_prefix("out ") {
                let (decl, semantic) = out.split_once(':').context("出力先のセマンティクスがありません")?;
                let ty = decl.split_whitespace().next().context("出力の型がありません")?;
                fields += &format!("{ty} v{i} : {semantic}; ");
                values.push(format!("mmeResult.v{i}"));
            } else {
                params.push(p.as_str());
                let decl = p.split(':').next().unwrap_or_default();
                values.push(decl.split_whitespace().last().context("入力の名前がありません")?.to_owned());
            }
        }
        let name = c.name;
        let args = values.join(", ");
        let result = format!("MmeResult_{name}");
        let declaration = format!("struct {result} {{ {fields} }};");
        let mut ret = vec!["return".to_string(), "mmeResult".to_string(), ";".to_string()];
        if fragment {
            pixel_outputs(states, &result, &declaration, &mut ret)?;
        }
        let finish = ret.join(" ");
        return Ok(format!(
            "{ty} mmeInner_{name} ({}) {{ {contents} }}
             {declaration}
             MmeResult_{name} {name} ({}) {{
                 MmeResult_{name} mmeResult;
                 {call}mmeInner_{name} ({args});
                 {finish}
             }}",
            keep.join(", "), params.join(", ")
        ));
    }
    Ok(format!("{signature} ({}) {outputs} {{ {contents} }}", keep.join(", ")))
}

// Projected texture coordinates and velocities are computed by the FX
// before rasterization. Moving the camera would offset them twice.
fn raster_position(
    result: &str,
    globals: &str,
    code: &mut [String],
    pass_result: &str,
) -> Result<()> {
    let member = match result {
        "float4" | "half4" => String::new(),
        "void" => return Ok(()),
        _ => {
            let Some(field) = globals
                .split_once(&format!("struct {result} {{"))
                .and_then(|(_, s)| s.split_once('}'))
                .and_then(|(s, _)| {
                    s.split(';').find_map(|item| {
                        let (left, semantic) = item.split_once(':')?;
                        matches!(
                            semantic.trim(),
                            "SV_Position" | "SV_Position0" | "POSITION0" | "POSITION"
                        )
                        .then(|| left.split_whitespace().next_back())
                        .flatten()
                    })
                })
            else {
                return Ok(());
            };
            format!(".{field}")
        }
    };
    let mut i = 0;
    while let Some(k) = code[i..].iter().position(|s| s == "return") {
        let start = i + k;
        let end = start
            + code[start..]
                .iter()
                .position(|s| s == ";")
                .context("頂点シェーダーの return が不正です")?;
        code[start] = format!("{{ {result} mmeVertexOut =");
        code[end] = format!(
            "; mmeVertexOut{member}.xy += mmeData[{RASTER}].xy * mmeVertexOut{member}.w ; {pass_result} }}"
        );
        i = end + 1;
    }
    Ok(())
}

// D3D9 compares the alpha byte of the first pixel output, before
// blending or write masks. Capture the expression once, also on early returns.
fn pixel_outputs(
    states: Tokens,
    result: &str,
    globals: &str,
    code: &mut Vec<String>,
) -> Result<()> {
    let enabled = |key| {
        matches!(
            value(states, key).to_ascii_uppercase().as_str(),
            "TRUE" | "1"
        )
    };
    use wgpu::CompareFunction as C;
    let func = value(states, "AlphaFunc");
    // MMD starts both object and screen passes with the alpha test on,
    // D3DCMP_GREATEREQUAL and AlphaRef=1. BlendEnable is independent.
    let test = value(states, "AlphaTestEnable");
    let cmp = if !test.is_empty() && !enabled("AlphaTestEnable") {
        C::Always
    } else if func.is_empty() {
        C::GreaterEqual
    } else {
        depth_compare(&func)?
    };
    let op = match cmp {
        C::Always => "",
        C::Never => {
            code.insert(0, "discard ;".into());
            return Ok(());
        }
        C::Equal => "==",
        C::NotEqual => "!=",
        C::Less => "<",
        C::LessEqual => "<=",
        C::Greater => ">",
        C::GreaterEqual => ">=",
    };
    let mut finish = String::new();
    if !op.is_empty() {
        let v = value(states, "AlphaRef");
        let reference = if v.is_empty() {
            1
        } else if let Some(s) = v.strip_prefix("0x").or_else(|| v.strip_prefix("0X")) {
            u8::from_str_radix(s, 16)?
        } else {
            v.parse::<u8>()
                .context("AlphaRef は 0 から 255 の整数です")?
        };
        // COLOR0 can be the result itself, a struct field, or an out
        // parameter. A depth-only result must not acquire a colour read.
        let field = globals
            .split_once(&format!("struct {result} {{"))
            .and_then(|(_, s)| s.split_once('}'))
            .and_then(|(fields, _)| {
                fields.split(';').find_map(|field| {
                    let (left, right) = field.split_once(':')?;
                    if !matches!(right.trim().to_ascii_uppercase().as_str(),
                        "COLOR" | "COLOR0" | "SV_TARGET" | "SV_TARGET0") {
                        return None;
                    }
                    let mut decl = left.split_whitespace().rev();
                    let name = decl.next()?;
                    Some((decl.next()?, format!(".{name}")))
                })
            });
        let (ty, member) = field.unwrap_or_else(|| (result, String::new()));
        if matches!(ty, "float4" | "half4" | "fixed4" | "double4") {
            finish += &format!(
                "if (!(ceil(saturate(mmeAlphaResult{member}.a)*255.0-0.5) {op} {reference}.0)) discard; "
            );
        } else if matches!(ty, "float" | "float2" | "float3" | "half" | "half2" | "half3")
            && !test.is_empty()
        {
            finish += &format!("if (!(255.0 {op} {reference}.0)) discard; ");
        }
    }
    if enabled("SRGBWriteEnable") {
        let mut members = Vec::new();
        if matches!(result, "float3" | "float4" | "half3" | "half4" | "fixed4") {
            members.push(String::new());
        } else if let Some((fields, _)) = globals
            .split_once(&format!("struct {result} {{"))
            .and_then(|(_, s)| s.split_once('}'))
        {
            for field in fields.split(';') {
                if let Some((left, right)) = field.split_once(':')
                    && (right.trim().starts_with("COLOR") || right.trim().starts_with("SV_Target"))
                    && let Some(name) = left.split_whitespace().next_back()
                {
                    members.push(format!(".{name}"));
                }
            }
        }
        ensure!(!members.is_empty(), "sRGB の出力先を確認してください");
        for name in members {
            let v = format!("mmeAlphaResult{name}.rgb");
            finish += &format!(
                "{v}=lerp(12.92*{v},1.055*pow(saturate({v}),1.0/2.4)-0.055,step(0.0031308,{v})); "
            );
        }
    }
    if finish.is_empty() {
        return Ok(());
    }
    let mut i = 0;
    while let Some(k) = code[i..].iter().position(|s| s == "return") {
        let start = i + k;
        let end = start
            + code[start..]
                .iter()
                .position(|s| s == ";")
                .context("return にセミコロンがありません")?;
        code[start] = format!("{{ {result} mmeAlphaResult =");
        code[end] = format!("; {finish} return mmeAlphaResult ; }}");
        i = end + 1;
    }
    Ok(())
}
fn rgba_state(t: Tokens) -> Result<[f32; 4]> {
    if t.len() == 1 {
        let n = t[0].trim_end_matches(['u', 'U']);
        let argb = if let Some(hex) = n.strip_prefix("0x").or_else(|| n.strip_prefix("0X")) {
            u32::from_str_radix(hex, 16)?
        } else {
            n.parse()?
        };
        let [a, r, g, b] = argb.to_be_bytes();
        return Ok([r, g, b, a].map(|x| x as f32 / 255.0));
    }
    let color: [f32; 4] = numbers(t)?
        .try_into()
        .map_err(|_| anyhow::anyhow!("色を4成分で指定してください"))?;
    ensure!(color.iter().all(|v| v.is_finite()), "色を確認してください");
    Ok(color)
}

// Clamp-to-border is an optional GPU feature. Compute coverage explicitly
// so that point and bilinear lookups also work on Metal without it.
fn sampler_code(
    index: usize,
    name: &str,
    lookup: &str,
    shadow: bool,
    body: Tokens,
    border: [bool; 2],
    mirror_once: [bool; 2],
    linear: [bool; 2],
    kind: &str,
) -> Result<String> {
    let mut border = border.to_vec();
    let mut mirror_once = mirror_once.to_vec();
    if kind == "3D" {
        let mode = enumerator(body, "AddressW", "D3DTADDRESS_");
        border.push(matches!(mode.as_str(), "BORDER" | "4"));
        mirror_once.push(matches!(mode.as_str(), "MIRRORONCE" | "5"));
    }
    let mut adjust = String::new();
    let mut finish = String::new();
    if kind != "Cube" {
        for (axis, flag) in ["x", "y", "z"].into_iter().zip(mirror_once) {
            if flag {
                adjust += &format!("uv.{axis}=abs(uv.{axis});");
            }
        }
        if border.contains(&true) {
            let [r, g, b, a] = assignments(body, "BorderColor")
                .map(rgba_state)
                .transpose()?
                .unwrap_or_default();
            finish += "float coverage=1.0;";
            if linear[0] || linear[1] {
                let dims = if kind == "3D" {
                    "width,height,depth"
                } else {
                    "width,height"
                };
                finish += &format!("uint {dims}; {name}_tex.GetDimensions({dims});");
            }
            for ((axis, dim), needed) in [("x", "width"), ("y", "height"), ("z", "depth")]
                .into_iter()
                .zip(border)
            {
                if !needed {
                    continue;
                }
                if linear[0] || linear[1] {
                    finish +=
                        &format!("coverage*=saturate(0.5+min(uv.{axis},1.0-uv.{axis})*{dim});");
                } else {
                    finish += &format!("coverage*=(uv.{axis}>=0.0 && uv.{axis}<1.0?1.0:0.0);");
                }
            }
            finish += &format!("v=lerp(float4({r:?},{g:?},{b:?},{a:?}),v,coverage);");
        }
    }
    let bias = render_float(body, "MipMapLodBias")?.clamp(-16., 15.99);
    if matches!(
        value(body, "SRGBTexture").to_ascii_uppercase().as_str(),
        "TRUE" | "1"
    ) {
        finish +=
            "v.rgb=lerp(v.rgb/12.92,pow(max(0.0,(v.rgb+0.055)/1.055),2.4),step(0.04045,v.rgb));";
    }
    let mut result = String::new();
    for (prefix, params, initial, fetch) in [
        ("Sample", "float2 uv", "", lookup.to_string()),
        (
            "Lod",
            "float4 p",
            "float2 uv=p.xy;",
            format!("SampleLevel({name}_smp,uv,p.w)"),
        ),
        (
            "Proj",
            "float4 p",
            "float2 uv=p.xy/p.w;",
            lookup.to_string(),
        ),
        (
            "Bias",
            "float4 p",
            "float2 uv=p.xy;",
            format!("SampleBias({name}_smp,uv,clamp(p.w+({bias:?}),-16.0,15.99))"),
        ),
        (
            "Grad",
            "float2 uv,float2 du,float2 dv",
            "",
            format!("SampleGrad({name}_smp,uv,du*{0:?},dv*{0:?})", bias.exp2()),
        ),
    ] {
        let sample = if shadow {
            format!("mmeShadowDepth({name}_tex,{name}_smp,uv)")
        } else if kind == "2D" {
            let adjusted = fetch.replace(",uv,", &format!(",mmeUV{index}(uv),"))
                .replace(",uv)", &format!(",mmeUV{index}(uv))"));
            format!("{name}_tex.{adjusted}")
        } else {
            format!("{name}_tex.{fetch}")
        };
        result += &format!(
            "float4 mme{prefix}_{name}({params}){{{initial}{adjust}float4 v=mmeChannels{index}({sample});{finish}return v;}}\n"
        );
    }
    if kind != "2D" {
        result = result
            .replace("float2 ", "float3 ")
            .replace("p.xy", "p.xyz");
    }
    Ok(result)
}

fn depth_compare(s: &str) -> Result<wgpu::CompareFunction> {
    use wgpu::CompareFunction as C;
    Ok(match s.to_ascii_uppercase().trim_start_matches("D3DCMP_") {
        "1" | "NEVER" => C::Never,
        "2" | "LESS" => C::Less,
        "3" | "EQUAL" => C::Equal,
        "" | "4" | "LESSEQUAL" => C::LessEqual,
        "5" | "GREATER" => C::Greater,
        "6" | "NOTEQUAL" => C::NotEqual,
        "7" | "GREATEREQUAL" => C::GreaterEqual,
        "8" | "ALWAYS" => C::Always,
        _ => bail!("未対応の比較指定 {s}"),
    })
}

fn writes(body: Tokens, key: &str) -> Result<wgpu::ColorWrites> {
    use wgpu::ColorWrites as W;
    let Some(expr) = assignments(body, key) else {
        return Ok(W::ALL);
    };
    let mut bits = W::empty();
    for raw in expr {
        let token = raw.to_ascii_uppercase();
        bits |= match token.strip_prefix("D3DCOLORWRITEENABLE_").unwrap_or(&token) {
            "(" | ")" | "|" => continue,
            "RED" => W::RED,
            "GREEN" => W::GREEN,
            "BLUE" => W::BLUE,
            "ALPHA" => W::ALPHA,
            "TRUE" => W::ALL,
            "FALSE" => W::empty(),
            n => W::from_bits_truncate(if let Some(hex) = n.strip_prefix("0X") {
                u32::from_str_radix(hex, 16)?
            } else {
                n.parse()?
            }),
        }
    }
    Ok(bits)
}

fn render_number(t: Tokens, key: &str, fallback: u32) -> Result<u32> {
    let arg = value(t, key);
    let s = arg.trim_end_matches(['u', 'U', 'l', 'L']);
    if s.is_empty() {
        return Ok(fallback);
    }
    if let Some(h) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        Ok(u32::from_str_radix(h, 16)?)
    } else {
        Ok(s.parse::<i64>()
            .with_context(|| format!("{key} の値を確認してください"))? as u32)
    }
}
fn render_float(t: Tokens, key: &str) -> Result<f32> {
    let Some(v) = assignments(t, key) else {
        return Ok(0.);
    };
    let f = if v.first().is_some_and(|s| s.starts_with("0x")) {
        f32::from_bits(render_number(t, key, 0)?)
    } else {
        num(v)?
    };
    ensure!(f.is_finite(), "{key} の値を確認してください");
    Ok(f)
}
fn constant_blend(t: Tokens) -> Result<wgpu::Color> {
    let c = render_number(t, "BlendFactor", !0)?;
    let [a, r, g, b] = c.to_be_bytes().map(|v| f64::from(v) / 255.);
    Ok(wgpu::Color { r, g, b, a })
}
fn stencil_state(t: Tokens) -> Result<wgpu::StencilState> {
    use wgpu::{StencilFaceState, StencilOperation as Op};
    let on = |key| matches!(value(t, key).to_ascii_uppercase().as_str(), "1" | "TRUE");
    if !on("StencilEnable") {
        return Ok(Default::default());
    }
    let op = |key: &str| -> Result<Op> {
        Ok(match enumerator(t, key, "D3DSTENCILOP_").as_str() {
            "" | "KEEP" | "1" => Op::Keep,
            "ZERO" | "2" => Op::Zero,
            "REPLACE" | "3" => Op::Replace,
            "INCRSAT" | "4" => Op::IncrementClamp,
            "DECRSAT" | "5" => Op::DecrementClamp,
            "INVERT" | "6" => Op::Invert,
            "INCR" | "7" => Op::IncrementWrap,
            "DECR" | "8" => Op::DecrementWrap,
            s => bail!("未対応のステンシル操作 {key}={s}"),
        })
    };
    let face = |prefix: &str| -> Result<_> {
        let cmp = value(t, &format!("{prefix}StencilFunc"));
        Ok(StencilFaceState {
            compare: if cmp.is_empty() {
                wgpu::CompareFunction::Always
            } else {
                depth_compare(&cmp)?
            },
            pass_op: op(&format!("{prefix}StencilPass"))?,
            fail_op: op(&format!("{prefix}StencilFail"))?,
            depth_fail_op: op(&format!("{prefix}StencilZFail"))?,
        })
    };
    let front = face("")?;
    Ok(wgpu::StencilState {
        front,
        back: if on("TwoSidedStencilMode") {
            face("CCW_")?
        } else {
            front
        },
        read_mask: render_number(t, "StencilMask", 255)? & 255,
        write_mask: render_number(t, "StencilWriteMask", 255)? & 255,
    })
}
impl Pass {
    pub(super) fn validation<T>(&self, stage: &'static str, result: Result<T>) -> Result<T> {
        match (&self.candidate, result) {
            (Some(c), Err(error)) if !error.is::<std::io::Error>() => {
                let detail = format!("Pass {}\n{error:#}", self.name).into();
                Err(error.context(InvalidTechnique {
                    candidate: c.clone(),
                    stage,
                    detail,
                }))
            }
            (_, result) => result,
        }
    }
    pub fn depth_enabled(&self) -> bool {
        self.zwrite || self.compare != wgpu::CompareFunction::Always || self.stencil.is_enabled()
    }
}

fn blend_state(body: Tokens) -> Result<wgpu::BlendState> {
    use wgpu::{BlendComponent, BlendFactor as Factor, BlendOperation as Op, BlendState};
    let factor = |key: &str, default| -> Result<_> {
        Ok(match enumerator(body, key, "D3DBLEND_").as_str() {
            "" => default,
            "ZERO" | "1" => Factor::Zero,
            "ONE" | "2" => Factor::One,
            "SRCALPHA" | "5" => Factor::SrcAlpha,
            "INVSRCALPHA" | "6" => Factor::OneMinusSrcAlpha,
            "DESTALPHA" | "7" => Factor::DstAlpha,
            "INVDESTALPHA" | "8" => Factor::OneMinusDstAlpha,
            "SRCCOLOR" | "3" => Factor::Src,
            "INVSRCCOLOR" | "4" => Factor::OneMinusSrc,
            "DESTCOLOR" | "9" => Factor::Dst,
            "INVDESTCOLOR" | "10" => Factor::OneMinusDst,
            "SRCALPHASAT" | "11" => Factor::SrcAlphaSaturated,
            "BLENDFACTOR" | "14" => Factor::Constant,
            "INVBLENDFACTOR" | "15" => Factor::OneMinusConstant,
            other => bail!("未対応の合成係数 {key}={other}"),
        })
    };
    let blend_op = |key: &str| -> Result<_> {
        Ok(match enumerator(body, key, "D3DBLENDOP_").as_str() {
            "" | "ADD" | "1" => Op::Add,
            "SUBTRACT" | "2" => Op::Subtract,
            "REVSUBTRACT" | "3" => Op::ReverseSubtract,
            "MIN" | "4" => Op::Min,
            "MAX" | "5" => Op::Max,
            other => bail!("未対応の合成方法 {key}={other}"),
        })
    };
    let component = |src, dst, op, a, b| -> Result<_> {
        let operation = blend_op(op)?;
        // MIN/MAX ignore source and destination weights.
        let (src_factor, dst_factor) = if matches!(operation, Op::Min | Op::Max) {
            (Factor::One, Factor::One)
        } else {
            match enumerator(body, src, "D3DBLEND_").as_str() {
                "12" | "BOTHSRCALPHA" => (Factor::SrcAlpha, Factor::OneMinusSrcAlpha),
                "13" | "BOTHINVSRCALPHA" => (Factor::OneMinusSrcAlpha, Factor::SrcAlpha),
                _ => (factor(src, a)?, factor(dst, b)?),
            }
        };
        Ok(BlendComponent {
            src_factor,
            dst_factor,
            operation,
        })
    };
    let color = component(
        "SrcBlend",
        "DestBlend",
        "BlendOp",
        Factor::SrcAlpha,
        Factor::OneMinusSrcAlpha,
    )?;
    let alpha = if matches!(
        value(body, "SeparateAlphaBlendEnable")
            .to_ascii_uppercase()
            .as_str(),
        "TRUE" | "1"
    ) {
        component(
            "SrcBlendAlpha",
            "DestBlendAlpha",
            "BlendOpAlpha",
            Factor::One,
            Factor::Zero,
        )?
    } else {
        color
    };
    Ok(BlendState { color, alpha })
}

fn shader(
    globals: &str,
    funcs: &[Tokens],
    body: Tokens,
    name: &str,
    target: &str,
    role: Role,
    bridge: bool,
    mesh: bool,
) -> Result<Pass> {
    let vs = call(body, "VertexShader")?;
    let ps = call(body, "PixelShader")?;
    let mut src = String::new();
    let mut vertices = Vec::new();
    let mut helpers = super::helpers::Helpers::default();
    // FXC compiles the selected entry points. Other entry points can also
    // be ordinary callees, including functions with POSITION or COLOR on
    // their parameters. Follow calls instead of guessing from semantics.
    let mut declarations = HashMap::<_, Vec<_>>::new();
    for &f in funcs {
        declarations.entry(f[1]).or_default().push(f);
    }
    let mut required = std::collections::HashSet::new();
    let mut pending = vec![vs.name, ps.name];
    let globals_tokens: Vec<_> = globals.split_whitespace().collect();
    for t in [globals_tokens.as_slice(), body] {
        pending.extend(t.windows(2).filter(|w| w[1] == "(").map(|w| w[0]));
    }
    while let Some(name) = pending.pop() {
        if required.insert(name) && let Some(list) = declarations.get(name) {
            for f in list {
                pending.extend(f[2..].windows(2).filter(|w| w[1] == "(").map(|w| w[0]));
            }
        }
    }
    for &f in funcs {
        if !required.contains(f[1]) {
            continue;
        }
        if let Some(c) = [&vs, &ps].into_iter().find(|c| c.name == f[1]) {
            src += &function(
                f,
                c,
                globals,
                (c.name == vs.name).then_some(&mut vertices),
                role,
                body,
                bridge,
                mesh,
            )?;
        } else if !helpers.record(f)? {
            src += &f.join(" ");
        }
        src += "\n";
    }
    let src = format!("{globals}{}", helpers.specialize(&src)?);
    let mut code = String::new();
    let legacy_noise = required.contains("noise") && !declarations.contains_key("noise");
    if legacy_noise {
        code += noise::prelude();
    }
    for line in src.lines() {
        let mut iter = line.split_whitespace();
        while let Some(word) = iter.next() {
            if legacy_noise && word == "noise" && iter.clone().next() == Some("(") {
                code += "mmeD3dxNoise ";
            } else if matches!(
                word,
                "tex2D"
                    | "tex2Dlod"
                    | "tex2Dproj"
                    | "tex2Dbias"
                    | "tex2Dgrad"
                    | "tex3D"
                    | "tex3Dlod"
                    | "tex3Dproj"
                    | "tex3Dbias"
                    | "tex3Dgrad"
                    | "texCUBE"
                    | "texCUBElod"
                    | "texCUBEproj"
                    | "texCUBEbias"
                    | "texCUBEgrad"
            ) {
                ensure!(
                    iter.next() == Some("("),
                    "テクスチャ参照の形式を確認してください"
                );
                let sampler = iter.next().context("サンプラー指定がありません")?;
                ensure!(iter.next() == Some(","), "未対応のサンプラー式");
                code += match word {
                    "tex2Dproj" | "tex3Dproj" | "texCUBEproj" => "mmeProj_",
                    "tex2Dbias" | "tex3Dbias" | "texCUBEbias" => "mmeBias_",
                    "tex2Dgrad" | "tex3Dgrad" | "texCUBEgrad" => "mmeGrad_",
                    "tex2Dlod" | "tex3Dlod" | "texCUBElod" => "mmeLod_",
                    _ => "mmeSample_",
                };
                code += sampler;
                code += " ( ";
            } else {
                code += word;
                code += " "
            }
        }
        code += "\n"
    }

    // POSITION is a required vertex output, not a required input.
    // Clear and index-driven passes can synthesize their own positions.
    let enabled = |key| !matches!(enumerator(body, key, "D3DZB_").as_str(), "FALSE" | "0");
    let cull = match enumerator(body, "CullMode", "D3DCULL_").as_str() {
        "1" | "NONE" => Some(None),
        "2" | "CW" => Some(Some(wgpu::Face::Front)),
        "3" | "CCW" => Some(Some(wgpu::Face::Back)),
        "" => None,
        _ => bail!("未対応のカリング指定です"),
    };
    Ok(Pass {
        candidate: None,
        additive: None,
        role,
        cull,
        fill: match enumerator(body, "FillMode", "D3DFILL_").as_str() {
            "" | "SOLID" | "3" => wgpu::PolygonMode::Fill,
            "WIREFRAME" | "2" => wgpu::PolygonMode::Line,
            "POINT" | "1" => wgpu::PolygonMode::Point,
            x => bail!("未対応の塗りつぶし指定 {x}"),
        },
        sample_mask: render_number(body, "MultiSampleMask", !0)?,
        zwrite: enabled("ZEnable") && enabled("ZWriteEnable"),
        compare: if enabled("ZEnable") {
            depth_compare(&value(body, "ZFunc"))?
        } else {
            wgpu::CompareFunction::Always
        },
        masks: [
            writes(body, "ColorWriteEnable")?,
            writes(body, "ColorWriteEnable1")?,
            writes(body, "ColorWriteEnable2")?,
            writes(body, "ColorWriteEnable3")?,
        ],
        blend: if enabled("AlphaBlendEnable") {
            Some(blend_state(body)?)
        } else {
            None
        },
        vertices,
        target: target.into(),
        extra: Vec::new(),
        name: name.into(),
        vs: vs.name.into(),
        ps: ps.name.into(),
        source: code.replace(" ;", " ;\n"),
        mesh: false,
        depth: String::new(),
        stencil: stencil_state(body)?,
        reference: render_number(body, "StencilRef", 0)? & 255,
        bias: wgpu::DepthBiasState {
            constant: (render_float(body, "DepthBias")? * 16777216.).round() as i32,
            slope_scale: render_float(body, "SlopeScaleDepthBias")?,
            clamp: 0.,
        },
        blend_factor: constant_blend(body)?,
    })
}
#[derive(Clone)]
pub struct Offscreen {
    pub antialias: bool,
    pub clear_depth: f32,
    pub target: String,
    pub clear: [f32; 4],
    pub rules: String,
    pub description: String,
}
// Record one copy of a loop body. A declared index is visible from the
// assignment to the corresponding LoopEnd, and may be shadowed by inner loops.
type Indexes<'a> = Vec<(&'a str, usize)>;
type Instructions<'a> = Vec<(&'a str, Indexes<'a>)>;
fn commands<'a>(
    script: &'a str,
    globals: &script::Globals,
    outer: usize,
) -> Result<Instructions<'a>> {
    let mut out = Instructions::new();
    let mut stack = Vec::new();
    for cmd in script.split(';').map(str::trim).filter(|c| !c.is_empty()) {
        let (key, arg) = cmd
            .split_once('=')
            .context("Script の書式を確認してください")?;
        let arg = arg.trim();
        match key.trim().to_ascii_lowercase().as_str() {
            "loopbycount" => {
                let skip = matches!(globals.repeat(arg)?, iteration::Repeat::Bound(0));
                stack.push((out.len(), skip, Vec::<(&str, usize)>::new()));
                out.push((cmd, Vec::new()));
            }
            "loopgetindex" => {
                let item = stack.last_mut().context("LoopByCount が必要です")?;
                ensure!(!arg.is_empty() && arg.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'),
                        "LoopGetIndex の変数名を確認してください");
                item.2.push((arg, out.len()));
            }
            "loopend" => {
                let (start, skip, variables) = stack.pop().context("LoopByCount が必要です")?;
                if skip || out.len() == start + 1 {
                    out.truncate(start);
                    continue;
                }
                for (name, first) in variables {
                    for (_, indices) in &mut out[first..] {
                        if !indices.iter().any(|(n, _)| *n == name) {
                            indices.push((name, outer + stack.len()));
                        }
                    }
                }
                out.push((cmd, Vec::new()));
            }
            _ => out.push((cmd, Vec::new())),
        }
    }
    ensure!(stack.is_empty(), "LoopEnd が必要です");
    Ok(out)
}

fn indexed_globals<'a>(globals: &'a str, indexes: &Indexes, layout: &mut iteration::Layout) -> std::borrow::Cow<'a, str> {
    let indices = indexes.iter().map(|(_, n)| n + 1).max().unwrap_or(0);
    layout.indices = layout.indices.max(indices);
    let size = layout.rows + indices.div_ceil(4);
    if indexes.is_empty() && size == ROWS {
        return std::borrow::Cow::Borrowed(globals);
    }
    let mut text = String::with_capacity(globals.len());
    for line in globals.lines() {
        if line.starts_with("[[vk::binding(0,0)]] cbuffer FrameData ") {
            text += &format!("[[vk::binding(0,0)]] cbuffer FrameData {{float4 mmeData[{size}];}};\n");
            continue;
        }
        let mut words = line.split_ascii_whitespace();
        if words.next() == Some("static") {
            let ty = words.next().unwrap_or("");
            let name = words.next().unwrap_or("");
            if matches!(ty, "int" | "uint" | "float")
                && let Some((_, v)) = indexes.iter().find(|(n, _)| *n == name)
            {
                let value = format!("({ty})mmeData[{}][{}]", layout.rows + v / 4, v % 4);
                text += &format!("static {ty} {name} = {value};\n");
                continue;
            }
        }
        text.push_str(line);
        text.push('\n');
    }
    std::borrow::Cow::Owned(text)
}

// Legacy MME bindings without an explicit D3D semantic.
fn named_binding(ty: &str, name: &str) -> Option<&'static str> {
    Some(match (ty, name.to_ascii_lowercase().as_str()) {
        ("float4", "egcolor") => {
            "float4(saturate(mmeData[22].rgb+mmeData[21].rgb*mmeData[4].rgb),mmeData[21].a)"
        }
        ("float4", "spccolor") => "float4(mmeData[23].rgb*mmeData[4].rgb,1.)",
        ("bool", "use_texture") => "mmeData[60].x!=0",
        ("bool", "use_spheremap") => "mmeData[60].y!=0",
        ("bool", "use_toon") => "mmeData[60].z!=0",
        ("bool", "spadd") => "mmeData[60].w!=0",
        ("bool", "parthf") => "mmeData[61].w==2",
        ("int" | "float", "vertexcount") => "mmeData[61].x",
        ("int" | "float", "subsetcount") => "mmeData[61].y",
        ("int" | "float", "subsetindex") => "mmeData[61].z",
        _ => return None,
    })
}

// MME binds the light-space depth map to s0 for object_ss.
pub const SHADOW: &str = "$register_s0";
pub fn shadow_program(o: &Options) -> Result<Effect> {
    Effect::parse(
        r#"
        technique Depth < string MMDPass = "zplot" ; > { pass Write { } }
    "#,
        &Options {
            file: PathBuf::new(),
            params: HashMap::new(),
            ..o.clone()
        },
    )
}

impl Effect {
    /// Shader bindings are numbered in the generated HLSL. Only rename
    /// host-side render targets, never shader identifiers or source strings.
    pub fn scope_targets(&mut self, aliases: &HashMap<String, String>) {
        let rename = |s: &mut String| {
            if let Some(id) = aliases.get(s) {
                *s = id.clone();
            }
        };
        for samp in &mut self.samplers {
            rename(&mut samp.texture);
        }
        for pass in &mut self.passes {
            rename(&mut pass.target);
            rename(&mut pass.depth);
            pass.extra.iter_mut().for_each(rename);
        }
        for step in &mut self.steps {
            match step {
                Step::Color(v, _) => v.iter_mut().for_each(rename),
                Step::Depth(z, _) => rename(z),
                _ => {}
            }
        }
        rename(&mut self.scene);
        rename(&mut self.scene_depth);
        for sub in &mut self.scenes {
            rename(&mut sub.target);
        }
        for (name, id) in aliases {
            if let Some(t) = self.textures.remove(name) {
                self.textures.insert(id.clone(), t);
            }
            if let Some(layout) = self.pages.remove(name) {
                self.pages.insert(id.clone(),layout);
            }
            if let Some(v) = self.shared_depths.remove(name) {
                self.shared_depths.insert(id.clone(), v);
            }
            if let Some(z) = self.depths.remove(name) {
                self.depths.insert(id.clone(), z);
            }
            if let Some(n) = self.levels.remove(name) {
                self.levels.insert(id.clone(), n);
            }
            if let Some(sig) = self.signatures.remove(name) {
                self.signatures.insert(id.clone(), sig);
            }
            if self.inherited.remove(name) {
                self.inherited.insert(id.clone());
            }
            if self.shared.remove(name) {
                self.shared.insert(id.clone());
            }
        }
    }

    pub fn writes_color(&self, name: &str) -> bool {
        if name.is_empty() && self.material {
            return true;
        }
        self.scenes.iter().any(|s| s.target == name)
            || self
                .passes
                .iter()
                .take(self.declared_passes)
                .any(|p| p.target == name || p.extra.iter().any(|e| e == name))
            || self
                .steps
                .iter()
                .any(|step| matches!(step,Step::Color(names,_) if names.iter().any(|n|n==name)))
            || (name == self.scene && self.steps.contains(&Step::External))
    }
    pub fn parse(s: &str, o: &Options) -> Result<Self> {
        let mut tokens = lex(s);
        // The Effects framework also accepts uppercase scalar type aliases.
        // Only change declarations, constructors and casts. Keep names,
        // strings, semantics and render-state values case sensitive.
        for i in 0..tokens.len() {
            let replacement = match tokens[i] {
                "FLOAT" => "float",
                "INT" => "int",
                "UINT" | "DWORD" => "uint",
                "BOOL" => "bool",
                _ => continue,
            };
            let next = tokens.get(i + 1).copied().unwrap_or_default();
            if next == "(" || next.starts_with(|c: char| c.is_alphabetic() || c == '_')
                || next == ")" && i > 0 && tokens[i - 1] == "("
            {
                tokens[i] = replacement;
            }
        }
        let mut fx = Self::default();
        let mut script = script::Globals {
            order: "standard".into(),
            class: "object".into(),
            ..Default::default()
        };
        let mut globals =
            format!("[[vk::binding(0,0)]] cbuffer FrameData {{float4 mmeData[{ROWS}];}};\n");
        let mut funcs = Vec::new();
        let mut types = narrow::Types::default();
        let mut techniques = vec![];
        let mut vec_arrays = std::collections::HashSet::new();
        let mut blocks = HashMap::new();
        let mut overrides = o.params.clone();
        for decl in items(&tokens)? {
            let mut t = decl;
            while matches!(
                t.first(),
                Some(&"shared" | &"static" | &"const" | &"extern" | &"uniform" | &"inline")
            ) {
                t = &t[1..]
            }
            let [ty, name, ..] = t else {
                bail!("未対応の宣言 {}", decl.join(" "))
            };
            types.declare(t);
            if ty.eq_ignore_ascii_case("stateblock") {
                blocks.insert(*name, inside(t, "{", "}")?);
                continue;
            }
            if t.get(2) == Some(&"[")
                && t.iter()
                    .position(|s| *s == ":")
                    .and_then(|n| t.get(n + 1))
                    .is_some_and(|s| s.eq_ignore_ascii_case("TEXTUREVALUE"))
            {
                texel_values::declare(t, &script.scalars, &mut fx, &mut globals)?;
                continue;
            }
            if ty.eq_ignore_ascii_case("technique") {
                techniques.push(t);
                continue;
            }
            if *ty == "struct" {
                globals += &format!("{};\n", t.join(" ").replace(": POSITION", ": SV_Position"));
                continue;
            }
            if t.get(2) == Some(&"(") {
                funcs.push(t);
                continue;
            }
            let sem = if t.get(2) == Some(&":") {
                t.get(3)
                    .context("セマンティクスがありません")?
                    .to_ascii_uppercase()
            } else {
                String::new()
            };
            let mut k = if sem.is_empty() { 2 } else { 4 };
            let ann = if t.get(k) == Some(&"<") {
                let a = inside(&t[k..], "<", ">")?;
                k += a.len() + 2;
                a
            } else {
                &[]
            };
            let tail = &t[k..];
            let shared = decl[..decl.len() - t.len()].contains(&"shared");
            if !sem.is_empty() && sem != "REGISTER" {
                fx.semantics.insert(sem.clone());
            }
            if sem == "STANDARDSGLOBAL" {
                ensure!(
                    *ty == "float"
                        && tail.first() == Some(&"=")
                        && (num(&tail[1..])? - 0.8).abs() <= 1e-5_f32,
                    "STANDARDSGLOBAL は float Script に 0.8 を指定してください"
                );
                script.standards(ann)?;
                continue;
            }
            if sem == "RENDERDEPTHSTENCILTARGET" {
                ensure!(
                    matches!(ty.to_ascii_lowercase().as_str(), "texture" | "texture2d"),
                    "深度バッファの型は texture または texture2D です"
                );
                if shared {
                    fx.signatures
                        .insert(name.to_string(), (ty.to_ascii_lowercase(), sem.clone()));
                    fx.shared_depths
                        .insert(name.to_string(), Default::default());
                    if ![
                        "Width",
                        "Height",
                        "Depth",
                        "Dimensions",
                        "ViewportRatio",
                        "Format",
                    ]
                    .iter()
                    .any(|key| assignments(ann, key).is_some())
                    {
                        fx.implicit_depths.insert(name.to_string());
                    }
                }
                let format = channels::Depth::parse(&value(ann, "Format").to_ascii_uppercase())?;
                // A preprocessor switch may remove a pass while leaving its private
                // depth declaration at 0 x 0. Do not allocate a surface for it.
                if !shared
                    && ["Width", "Height"].iter().all(|key| {
                        assignments(ann, key).is_some_and(|t| num(t).is_ok_and(|v| v == 0.))
                    })
                    && ["Depth", "Dimensions", "ViewportRatio"]
                        .iter()
                        .all(|key| assignments(ann, key).is_none())
                {
                    fx.inactive_depths.insert(name.to_string());
                    continue;
                }
                let size = asset::depth_dimensions(ann, o)?;
                fx.depths
                    .insert((*name).to_owned(), (size.0, size.1, format));
                continue;
            }
            if matches!(
                sem.as_str(),
                "RENDERCOLORTARGET"
                    | "OFFSCREENRENDERTARGET"
                    | "ANIMATEDTEXTURE"
                    | "MATERIALTEXTURE"
                    | "MATERIALSPHEREMAP"
                    | "MATERIALTOONTEXTURE"
            ) {
                ensure!(
                    matches!(ty.to_ascii_lowercase().as_str(), "texture" | "texture2d"),
                    "{sem} の型は texture または texture2D です"
                );
            }
            if ty.to_ascii_lowercase().starts_with("texture") {
                let regular = !matches!(
                    sem.as_str(),
                    "MATERIALTEXTURE"
                        | "MATERIALSPHEREMAP"
                        | "MATERIALTOONTEXTURE"
                        | "RENDERCOLORTARGET"
                        | "OFFSCREENRENDERTARGET"
                        | "ANIMATEDTEXTURE"
                );
                ensure!(
                    regular || matches!(ty.to_ascii_lowercase().as_str(), "texture" | "texture2d"),
                    "テクスチャの種類を確認してください"
                );
                let raw = value(ann, "ResourceName");
                // A single backslash in a resource annotation is used as a
                // folder separator after the entry FX directory. Never pass
                // a rooted name to PathBuf::push (it can replace the drive).
                let resource = raw.strip_prefix('\\').unwrap_or(&raw).replace('\\', "/");
                ensure!(
                    !resource.starts_with('/') && !resource.contains(':') && (raw.is_empty() || !resource.is_empty()),
                    "画像の参照範囲を確認してください"
                );
                if regular {
                    if shared {
                        fx.shared.insert(name.to_string());
                        fx.signatures
                            .insert(name.to_string(), (ty.to_ascii_lowercase(), sem.clone()));
                    }
                    let source = if resource.is_empty() {
                        None
                    } else {
                        let path = local(&o.file.with_file_name(&resource))?;
                        ensure!(
                            path.is_file() && path.starts_with(&o.root),
                            "画像の参照範囲を確認してください"
                        );
                        Some(path)
                    };
                    let map = asset::Map::read(ty, ann, o, source)?;
                    fx.levels.insert(name.to_string(), map.levels);
                    fx.maps.insert(name.to_string(), map);
                    continue;
                }
                if sem == "ANIMATEDTEXTURE" {
                    if shared {
                        fx.shared.insert(name.to_string());
                        fx.signatures
                            .insert(name.to_string(), (ty.to_ascii_lowercase(), sem.clone()));
                        if resource.is_empty() {
                            fx.imported_animations.insert(name.to_string());
                            fx.levels.insert(name.to_string(), 0);
                            continue;
                        }
                    }
                    ensure!(
                        !resource.is_empty(),
                        "ANIMATEDTEXTURE には ResourceName が必要です"
                    );
                    let image = local(&o.file.with_file_name(resource))?;
                    ensure!(
                        image.is_file() && image.starts_with(&o.root),
                        "画像の参照範囲を確認してください"
                    );
                    let levels = if assignments(ann, "MipLevels").is_some() {
                        value(ann, "MipLevels")
                    } else {
                        value(ann, "Levels")
                    };
                    let levels = if levels.is_empty() {
                        0
                    } else {
                        levels.parse::<u32>().context("MipLevels")?
                    };
                    fx.levels.insert(name.to_string(), levels);
                    {
                        let number = |key: &str, def: f32| -> Result<f32> {
                            let v = assignments(ann, key)
                                .map(num)
                                .transpose()?
                                .unwrap_or(def);
                            ensure!(v.is_finite(), "{key} の値が不正です");
                            Ok(v)
                        };
                        fx.animations.insert(
                            name.to_string(),
                            animation::Playback {
                                seek: value(ann, "SeekVariable"),
                                clock: animation::Clock::Timeline,
                                offset: number("Offset", 0.)?,
                                speed: number("Speed", 1.)?,
                            },
                        );
                    }
                    fx.resources.insert(name.to_string(), image);
                    continue;
                }
                if matches!(
                    sem.as_str(),
                    "MATERIALTEXTURE" | "MATERIALSPHEREMAP" | "MATERIALTOONTEXTURE"
                ) {
                    fx.images.insert(name.to_string(), sem);
                    continue;
                }
                ensure!(
                    matches!(sem.as_str(), "RENDERCOLORTARGET" | "OFFSCREENRENDERTARGET"),
                    "未対応のテクスチャ {name} ({sem})"
                );
                if shared {
                    fx.shared.insert((*name).to_owned());
                    fx.signatures
                        .insert(name.to_string(), (ty.to_ascii_lowercase(), sem.clone()));
                    if ![
                        "Width",
                        "Height",
                        "Dimensions",
                        "ViewportRatio",
                        "Format",
                        "Levels",
                        "MipLevels",
                    ]
                    .iter()
                    .any(|key| assignments(ann, key).is_some())
                    {
                        fx.inherited.insert(name.to_string());
                    }
                }
                let (w, h) = dimensions(ann, o)?;
                if sem == "OFFSCREENRENDERTARGET" {
                    let rgba = assignments(ann, "ClearColor")
                        .map(numbers)
                        .transpose()?
                        .unwrap_or_else(|| vec![0.; 4]);
                    fx.scenes.push(Offscreen {
                        antialias: matches!(
                            value(ann, "AntiAlias").to_ascii_lowercase().as_str(),
                            "true" | "1"
                        ),
                        clear_depth: assignments(ann, "ClearDepth")
                            .map(num)
                            .transpose()?
                            .unwrap_or(1.)
                            .clamp(0., 1.),
                        target: name.to_string(),
                        clear: rgba
                            .try_into()
                            .map_err(|_| anyhow::anyhow!("ClearColor は4成分です"))?,
                        rules: value(ann, "DefaultEffect"),
                        description: value(ann, "Description"),
                    });
                }
                let fmt = value(ann, "Format").to_ascii_uppercase();
                let color = channels::Color::parse(&fmt)?;
                let levels = assignments(ann, "MipLevels")
                    .or_else(|| assignments(ann, "Levels"))
                    .map(num)
                    .transpose()?
                    .unwrap_or(1.0);
                ensure!(
                    matches!(levels, 0.0 | 1.0),
                    "描画先の MipLevels は0または1です"
                );
                let limit = w.max(h).ilog2() + 1;
                let levels = if levels == 0.0 {
                    limit
                } else {
                    (levels as u32).min(limit)
                };
                fx.levels.insert(name.to_string(), levels);
                fx.textures
                    .insert(name.to_string(), Texture { w, h, color });
                continue;
            }
            if ty.to_ascii_lowercase().starts_with("sampler") {
                let slot = sem == "REGISTER";
                let body = if slot {
                    &[][..]
                } else {
                    inside(tail, "{", "}")?
                };
                let texture = if slot {
                    format!("$register_{}", inside(tail, "(", ")")?.join(""))
                } else {
                    value(body, "Texture").trim_matches(['<', '>', '(', ')']).to_owned()
                };
                let filter_mode = |key| enumerator(body, key, "D3DTEXF_");
                let mut linear = [slot; 2];
                let mut aniso = false;
                for (i, key) in ["MinFilter", "MagFilter"].into_iter().enumerate() {
                    match filter_mode(key).as_str() {
                        "" => (),
                        "NONE" | "POINT" | "0" | "1" => linear[i] = false,
                        "LINEAR" | "2" => linear[i] = true,
                        "ANISOTROPIC" | "3" => {
                            linear[i] = true;
                            aniso = true;
                        }
                        v => bail!("未対応のフィルター指定 {key}={v}"),
                    }
                }
                let mut border = [false; 2];
                let mut mirror_once = [false; 2];
                let mut address = [wgpu::AddressMode::ClampToEdge; 2];
                if !slot {
                    for (axis, key) in ["AddressU", "AddressV"].into_iter().enumerate() {
                        match enumerator(body, key, "D3DTADDRESS_").as_str() {
                            "" | "WRAP" | "1" => address[axis] = wgpu::AddressMode::Repeat,
                            "MIRROR" | "2" => address[axis] = wgpu::AddressMode::MirrorRepeat,
                            "CLAMP" | "3" => {}
                            "BORDER" | "4" => border[axis] = true,
                            "MIRRORONCE" | "5" => mirror_once[axis] = true,
                            v => bail!("未対応のアドレス指定 {key}={v}"),
                        }
                    }
                }
                let i = fx.samplers.len();
                let filter = filter_mode("MipFilter");
                ensure!(
                    matches!(
                        filter.as_str(),
                        "" | "0" | "1" | "2" | "3" | "NONE" | "POINT" | "LINEAR" | "ANISOTROPIC"
                    ),
                    "未対応の MipFilter={filter}"
                );
                let mips = matches!(filter.as_str(), "POINT" | "LINEAR" | "ANISOTROPIC" | "1" | "2" | "3")
                    && fx.levels.get(&texture).is_none_or(|&n| n != 1);
                let mip_linear = mips && matches!(filter.as_str(), "LINEAR" | "ANISOTROPIC" | "2" | "3");
                let anisotropy = if aniso {
                    value(body, "MaxAnisotropy")
                        .parse::<u16>()
                        .unwrap_or(1)
                        .clamp(1, 16)
                } else {
                    1
                };
                let first_level = render_number(body, "MaxMipLevel", 0)?.min(31);
                let bias = render_float(body, "MipMapLodBias")?.clamp(-16., 15.99);
                let lookup = if !mips {
                    format!("SampleLevel({name}_smp,uv,{first_level})")
                } else if bias == 0.0 {
                    format!("Sample({name}_smp,uv)")
                } else {
                    format!("SampleBias({name}_smp,uv,{bias:?})")
                };
                let address_w = match enumerator(body, "AddressW", "D3DTADDRESS_").as_str() {
                    "" | "WRAP" | "1" => wgpu::AddressMode::Repeat,
                    "MIRROR" | "2" => wgpu::AddressMode::MirrorRepeat,
                    "CLAMP" | "3" | "BORDER" | "4" | "MIRRORONCE" | "5" => {
                        wgpu::AddressMode::ClampToEdge
                    }
                    _ => bail!("未対応の AddressW"),
                };
                let kind = match fx.maps.get(&texture).map(|m| m.view) {
                    Some(wgpu::TextureViewDimension::Cube) => "Cube",
                    Some(wgpu::TextureViewDimension::D3) => "3D",
                    _ => "2D",
                };
                let shadow = texture == SHADOW;
                fx.samplers.push(Sample {
                    texture,
                    linear,
                    mip_linear,
                    use_levels: mips,
                    first_level,
                    anisotropy,
                    load_only: false,
                    address,
                    address_w,
                });
                globals += &format!(
                    "[[vk::binding({},0)]] Texture{kind}<float4> {name}_tex;\n[[vk::binding({},0)]] SamplerState {name}_smp;\n",
                    1 + 2 * i,
                    2 + 2 * i
                );
                globals += &sampler_code(
                    i,
                    name,
                    &lookup,
                    shadow,
                    body,
                    border,
                    mirror_once,
                    linear,
                    kind,
                )?;
                continue;
            }
            if *ty == "string" {
                continue;
            }
            if *ty == "float4" && tail.starts_with(&["["]) {
                vec_arrays.insert(*name);
            }
            // The script interpreter can refer to an individual element,
            // including arrays whose size was inferred from an initializer.
            if matches!(*ty, "int" | "uint" | "float" | "half")
                && tail.starts_with(&["["])
                && let Some(open) = tail.windows(2).position(|p| p == ["=", "{"])
                && let Some(values) = tail[open + 2..].strip_suffix(&["}"])
            {
                for (index, item) in arguments(values).into_iter().enumerate() {
                    if let Ok(v) = num(item)
                        && v.is_finite()
                    {
                        let key = format!("{name}[{index}]");
                        script.scalars.insert(key.clone(), v);
                        script.counts.insert(key, iteration::Repeat::count(v));
                    }
                }
            }
            let overridden = overrides.contains_key(*name);
            // D3D9 allowed repacking an array of vectors as scalar weights.
            let rhs = if let ["[", count, "]", "=", "(", "float", "[", n, "]", ")", src] = tail
                && count == n
                && vec_arrays.contains(src)
            {
                let len = count.parse::<u32>()?;
                ensure!(len > 0, "配列サイズを確認してください");
                let id = fx.arrays.len();
                globals += &format!("float mmeElement{id}(uint n) {{return {src}[n/4][n%4];}}\n");
                texel_values::register(&mut fx, &mut globals, "float", name, vec![len as usize]);
                continue;
            } else if let Some(x) = overrides.remove(*name) {
                match *ty {
                    "float" | "half" => format!("= {x:?}"),
                    "bool" if x == 0. || x == 1. => format!("= {}", x != 0.),
                    "int"
                        if x.fract() == 0.
                            && (i32::MIN as f32..-(i32::MIN as f32)).contains(&x) =>
                    {
                        format!("= {}", x as i32)
                    }
                    "uint" if x.fract() == 0. && (0.0..4294967296.0).contains(&x) => {
                        format!("= {}", x as u32)
                    }
                    _ => bail!("パラメーター {name} の型 {ty} に合わせた値を指定してください"),
                }
            } else if !sem.is_empty() {
                match uniform(ty, &sem, ann, o)? {
                    Some(expr) => format!("= {expr}"),
                    None => {
                        fx.unbound_semantics.insert(sem.clone());
                        tail.join(" ")
                    }
                }
            } else if *ty == "bool" && name.eq_ignore_ascii_case("use_subtexture") {
                format!("= mmeData[{FLAGS}].x!=0")
            } else if *ty == "bool" && name.eq_ignore_ascii_case("opadd") {
                format!("= mmeData[{FLAGS}].y!=0")
            } else if *ty == "bool" && name.eq_ignore_ascii_case("transp") {
                // View > Translucent is independent of the material alpha.
                // Use the same switch for offscreen children.
                format!("= mmeData[{FLAGS}].w!=0")
            } else if let Some(expr) = named_binding(ty, name) {
                format!("= {expr}")
            } else {
                tail.join(" ")
            };
            let rhs = if shared {
                // Array dimensions participate in the type match. They remain
                // on both declarations even when the initializer is imported.
                let dim = if tail.starts_with(&["["]) {
                    tail[..tail.iter().position(|s| *s == "=").unwrap_or(tail.len())].join("")
                } else {
                    String::new()
                };
                let key = (
                    name.to_string(),
                    format!("{}{}", ty.to_ascii_lowercase(), dim),
                    sem.clone(),
                );
                let mut pool = o
                    .values
                    .lock()
                    .map_err(|_| anyhow::anyhow!("shared parameter"))?;
                if let Some(prior) = pool.get(&key) {
                    fx.value_reads.insert(name.to_string());
                    match prior {
                        Parameter::Literal(value) => value.clone(),
                        Parameter::Semantic(args, layer, controllers) => {
                            let tokens = args.iter().map(String::as_str).collect::<Vec<_>>();
                            let mut source = o.clone();
                            source.binding_layer = Some(*layer);
                            source.controllers = controllers.clone();
                            format!("= {}", uniform(ty, &sem, &tokens, &source)?
                                .context("共有パラメーターのセマンティクスを確認してください")?)
                        }
                    }
                } else if !sem.is_empty() && !overridden && !fx.unbound_semantics.contains(&sem) {
                    if sem == "CONTROLOBJECT" && value(ann, "name").is_empty() {
                        fx.deferred_values = true;
                    } else {
                        fx.value_writes.insert(name.to_string());
                        pool.insert(
                            key,
                            Parameter::Semantic(
                                ann.iter().map(|s| s.to_string()).collect(),
                                o.layer,
                                o.controllers.clone(),
                            ),
                        );
                    }
                    rhs
                } else if let Some((_, value)) = rhs.split_once('=') {
                    let constant = lex(value).iter().all(|v| {
                        matches!(
                            *v,
                            "true" | "false" | "{" | "}" | "(" | ")" | "," | "+" | "-" | "*" | "/"
                        ) || ["float", "half", "uint", "int", "bool"].iter().any(|ty| {
                            v.strip_prefix(*ty).is_some_and(|suffix| {
                                suffix.chars().all(|c| c.is_ascii_digit() || c == 'x')
                            })
                        }) || v
                            .trim_end_matches(['f', 'F', 'u', 'U'])
                            .parse::<f64>()
                            .is_ok()
                    });
                    if constant {
                        fx.value_writes.insert(name.to_string());
                        pool.insert(key, Parameter::Literal(rhs.clone()));
                    }
                    rhs
                } else {
                    fx.deferred_values = true;
                    rhs
                }
            } else {
                rhs
            };
            if *ty == "float4"
                && let Some(val) = rhs.strip_prefix('=')
            {
                let color = ColorValue::binding(val.trim()).or_else(|| {
                    let v = numbers(&lex(val)).ok()?;
                    let color = if let [n] = v[..] {
                        [n; 4]
                    } else {
                        v.try_into().ok()?
                    };
                    Some(ColorValue::Literal(color))
                });
                if let Some(c) = color {
                    script.colors.insert((*name).to_owned(), c);
                }
            }
            let qualifier = if decl.contains(&"const")
                && tail
                    .iter()
                    .all(|s| !s.starts_with(|c: char| c.is_alphabetic()) || s.starts_with("float"))
            {
                "static const"
            } else {
                "static"
            };
            let val = rhs.trim_start_matches('=').trim();
            if let Some(binding) = iteration::Scalar::binding(val) {
                script.animated.insert((*name).into(), binding);
            } else if *ty == "bool" {
                let yes = val.eq_ignore_ascii_case("true") || val == "1";
                script.counts.insert((*name).into(), iteration::Repeat::Bound(usize::from(yes)));
            }
            if matches!(*ty, "int" | "uint" | "float" | "half")
                && let Ok(v) = num(&lex(val))
                && v.is_finite()
            {
                script.scalars.insert((*name).into(), v);
                script.counts.insert((*name).into(), iteration::Repeat::count(v));
            }
            globals += &format!("{qualifier} {ty} {name} {rhs};\n");
        }
        ensure!(
            overrides.is_empty(),
            "FX に指定パラメーターがありません {:?}",
            overrides.keys()
        );
        texel_values::validate(&fx)?;
        for a in fx.animations.values_mut() {
            if !a.seek.is_empty() {
                a.clock = if let Some(v) = script.animated.get(&a.seek) {
                    animation::Clock::Bound(*v)
                } else if let Some(v) = script.scalars.get(&a.seek) {
                    animation::Clock::Constant(*v)
                } else {
                    bail!("SeekVariable の参照先を確認してください {}", a.seek)
                };
            }
        }
        if !fx.semantics.contains("STANDARDSGLOBAL")
            && techniques.iter().any(|t| value(annotation(t), "Script")
                .split(';').any(|cmd| cmd.split_once('=').is_some_and(|(key, _)| key.trim().eq_ignore_ascii_case("ScriptExternal"))))
        {
            script.order = "postprocess".into();
        }
        fx.order = script.order.clone();
        fx.class = script.class.clone();
        let lowered: Vec<_> = funcs.into_iter().map(|f| types.function(f)).collect();
        let funcs: Vec<_> = lowered.iter().map(|f| f.as_ref()).collect();
        fx.layout.rows = ROWS + o.controls.lock().map_err(|_| anyhow::anyhow!("FX control data"))?.len() * 4;
        script::Builder {
            g: &script,
            role: Role::Object,
            globals: &globals,
            functions: &funcs,
            blocks: &blocks,
        }
        .build(&mut fx, techniques, o)?;
        fx.declared_passes = fx.passes.len();
        if fx.material {
            standard::complete(&mut fx)?;
        }
        Ok(fx)
    }
}
