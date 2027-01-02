//! D3DX9 effect object reader. Offsets in an effect, a shader CTAB and a
//! preshader CTAB have distinct origins. Never treat input as native structs.
//! Emit source for the existing FX parser so render states, script commands,
//! trust checks and texture resolution follow the regular portable path.
use anyhow::{Context, Result, bail, ensure};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

mod preshader;
mod shader;

#[cfg(test)]
mod tests;

#[derive(Clone, Copy)]
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let (v, tail) = self
            .0
            .split_at_checked(n)
            .context("切断された FX レコード")?;
        self.0 = tail;
        Ok(v)
    }
    fn word(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into()?))
    }
    fn fields<const N: usize>(&mut self) -> Result<[u32; N]> {
        let mut fields = [0; N];
        for v in &mut fields {
            *v = self.word()?;
        }
        Ok(fields)
    }
    fn block(&mut self, count: u32, stride: usize) -> Result<Self> {
        let n = (count as usize)
            .checked_mul(stride)
            .context("FX レコード長のオーバーフロー")?;
        Ok(Self(self.take(n)?))
    }
    fn at(self, offset: u32) -> Result<Self> {
        ensure!(
            offset.is_multiple_of(4),
            "FX オフセットの境界が不正です ({offset})"
        );
        Ok(Self(
            self.0
                .get(offset as usize..)
                .context("FX オフセットが範囲外です")?,
        ))
    }
    fn blob(&mut self) -> Result<&'a [u8]> {
        let n = self.word()?;
        let bytes = self.take(n as usize)?;
        self.take(((4 - n % 4) % 4) as usize)?;
        Ok(bytes)
    }
    fn name(self, offset: u32) -> Result<&'a str> {
        if offset == 0 {
            return Ok("");
        }
        identifier(terminated(self.at(offset)?.blob()?)?)
    }
    fn finish(self) -> Result<()> {
        ensure!(
            self.0.is_empty(),
            "FX に未解釈のデータが残っています ({} B)",
            self.0.len()
        );
        Ok(())
    }
}

fn terminated(s: &[u8]) -> Result<&[u8]> {
    let s = s
        .strip_suffix(&[0])
        .context("FX 文字列の終端がありません")?;
    ensure!(!s.contains(&0), "FX 文字列内に NUL があります");
    Ok(s)
}
fn identifier(s: &[u8]) -> Result<&str> {
    ensure!(
        !s.is_empty()
            && s.iter()
                .enumerate()
                .all(|(i, b)| *b == b'_' || b.is_ascii_alphabetic() || i > 0 && b.is_ascii_digit()),
        "FX 識別子が不正です"
    );
    Ok(std::str::from_utf8(s)?)
}
fn quoted(s: &[u8]) -> Result<String> {
    let bytes = terminated(s)?;
    let text = match std::str::from_utf8(bytes) {
        Ok(s) => s.into(),
        Err(_) => encoding_rs::SHIFT_JIS
            .decode_without_bom_handling_and_without_replacement(bytes)
            .context("FX 文字列の文字コードが不正です")?,
    };
    ensure!(
        !text.contains(['"', '\r', '\n']) && !text.ends_with('\\'),
        "未対応の FX 文字列です"
    );
    Ok(format!("\"{text}\""))
}
fn float(v: f32) -> Result<String> {
    ensure!(v.is_finite(), "非有限の FX 定数です");
    Ok(format!("{v:?}"))
}
fn get<T>(items: &[T], i: u32) -> Result<&T> {
    items
        .get(i as usize)
        .with_context(|| format!("FX の参照番号が範囲外です ({i})"))
}
fn list<T>(
    r: &mut Reader,
    n: u32,
    mut read: impl FnMut(&mut Reader) -> Result<T>,
) -> Result<Vec<T>> {
    (0..n).map(|_| read(r)).collect()
}

#[derive(Clone, Copy)]
struct Value {
    desc: u32,
    offset: u32,
}
impl Value {
    fn read(r: &mut Reader) -> Result<Self> {
        Ok(Self {
            desc: r.word()?,
            offset: r.word()?,
        })
    }
}
struct State {
    key: u32,
    index: u32,
    value: Value,
}
impl State {
    fn read(r: &mut Reader) -> Result<Self> {
        Ok(Self {
            key: r.word()?,
            index: r.word()?,
            value: Value::read(r)?,
        })
    }
}
struct Parameter {
    value: Value,
    shared: bool,
    annotations: Vec<Value>,
    // An array of sampler_state blocks has a separate state table for each element.
    states: Vec<Vec<State>>,
}
struct Group<T> {
    name: u32,
    annotations: Vec<Value>,
    items: Vec<T>,
}
impl<T> Group<T> {
    fn read(r: &mut Reader, read: impl FnMut(&mut Reader) -> Result<T>) -> Result<Self> {
        let [name, n, count] = r.fields()?;
        Ok(Self {
            name,
            annotations: list(r, n, Value::read)?,
            items: list(r, count, read)?,
        })
    }
}
#[derive(Clone, Copy)]
struct Descriptor<'a> {
    kind: u32,
    class: u32,
    elements: u32,
    rows: u32,
    name: &'a str,
    semantic: &'a str,
    width: u32,
    ty: &'static str,
}
impl Descriptor<'_> {
    fn type_name(self) -> String {
        if matches!(self.class, 2 | 3) {
            format!("{}{}x{}", self.ty, self.rows, self.width)
        } else {
            format!("{}{}", self.ty, suffix(self.width))
        }
    }
    // D3DX encodes numeric pass and sampler state literals as 1×1
    // matrices as well as scalars. State slots always take one value.
    fn scalar_state(self) -> bool {
        self.elements == 0 && self.rows == 1 && self.width == 1
    }
}
fn descriptor(pool: Reader<'_>, v: Value) -> Result<Descriptor<'_>> {
    let mut d = pool.at(v.desc)?;
    let [kind, class, name, semantic, elements] = d.fields()?;
    ensure!(
        elements == 0 || class <= 3 || matches!(kind, 4 | 10..=16),
        "FX の配列要素の型が不正です (type={kind})"
    );
    let mut height = 1;
    let (ty, width) = match (class, kind) {
        (0..=3, 1..=3) => {
            let [cols, rows] = d.fields()?;
            ensure!(
                (1..=4).contains(&rows)
                    && (1..=4).contains(&cols)
                    && (class >= 2 || rows == 1)
                    && (class != 0 || cols == 1),
                "不正な FX 行列・ベクトルです ({rows}×{cols})"
            );
            height = rows;
            (
                match kind {
                    1 => "bool",
                    2 => "int",
                    _ => "float",
                },
                cols,
            )
        }
        (4, 4) => ("string", 0),
        (4, 5) => ("texture", 0),
        (4, 7) => ("texture2D", 0),
        (4, 8) => ("texture3D", 0),
        (4, 9) => ("textureCUBE", 0),
        (4, 10) => ("sampler", 0),
        (4, 12) => ("sampler2D", 0),
        (4, 13) => ("sampler3D", 0),
        (4, 14) => ("samplerCUBE", 0),
        (4, 15) => ("pixelshader", 0),
        (4, 16) => ("vertexshader", 0),
        _ => bail!("未対応の FX 型です (class={class}, type={kind})"),
    };
    Ok(Descriptor {
        kind,
        class,
        elements,
        rows: height,
        name: pool.name(name)?,
        semantic: pool.name(semantic)?,
        width,
        ty,
    })
}

struct Object<'a> {
    usage: u32,
    bytes: &'a [u8],
}
struct Effect<'a> {
    pool: Reader<'a>,
    objects: BTreeMap<u32, Object<'a>>,
    params: Vec<Parameter>,
    techniques: Vec<Group<Group<State>>>,
}
impl<'a> Effect<'a> {
    fn read(mut r: Reader<'a>) -> Result<Self> {
        let [magic, size] = r.fields()?;
        ensure!(
            magic == 0xfeff0901 && size.is_multiple_of(4),
            "D3DX9 FX ヘッダーが不正です"
        );
        let pool = Reader(r.take(size as usize)?);
        ensure!(Reader(pool.0).word()? == 0, "FX データ領域の先頭が不正です");
        let [np, nt, _, no] = r.fields()?;
        ensure!(nt > 0, "FX の technique がありません");
        let params = list(&mut r, np, |r| {
            let value = Value::read(r)?;
            let [flags, n] = r.fields()?;
            ensure!(flags & !1 == 0, "未対応の FX パラメーター属性 {flags:#x}");
            let annotations = list(r, n, Value::read)?;
            let d = descriptor(pool, value)?;
            let states = if matches!(d.kind, 10 | 12..=14) {
                let mut data = pool.at(value.offset)?;
                list(&mut data, d.elements.max(1), |data| {
                    let count = data.word()?;
                    list(data, count, State::read)
                })?
            } else {
                vec![]
            };
            Ok(Parameter {
                value,
                shared: flags & 1 != 0,
                annotations,
                states,
            })
        })?;
        let techniques = list(&mut r, nt, |r| {
            Group::read(r, |r| Group::read(r, State::read))
        })?;
        let [small, large] = r.fields()?;
        let mut objects = BTreeMap::new();
        let mut insert = |id, usage, bytes| -> Result<()> {
            ensure!(
                id > 0 && id < no,
                "FX オブジェクト番号が範囲外です ({id}/{no})"
            );
            ensure!(
                objects.insert(id, Object { usage, bytes }).is_none(),
                "FX オブジェクトの重複 {id}"
            );
            Ok(())
        };
        for _ in 0..small {
            insert(r.word()?, 0, r.blob()?)?;
        }
        // Large objects are addressed by their owning pass or sampler state,
        // not by their order in the stream.
        for _ in 0..large {
            let [tech, pass, element, index, usage] = r.fields()?;
            let state = if tech == u32::MAX {
                get(get(&get(&params, pass)?.states, element)?, index)?
            } else {
                ensure!(element == u32::MAX, "FX パスの要素番号が不正です");
                get(&get(&get(&techniques, tech)?.items, pass)?.items, index)?
            };
            let kind = descriptor(pool, state.value)?.kind;
            ensure!(
                matches!(
                    (state.key, kind, usage),
                    (164, 5 | 7..=9, 1) | (146, 16, 0..=2) | (147, 15, 0..=2)
                ),
                "未対応の FX オブジェクトです (state={}, type={kind}, usage={usage})",
                state.key
            );
            insert(pool.at(state.value.offset)?.word()?, usage, r.blob()?)?;
        }
        r.finish()?;
        ensure!(
            objects.len().checked_add(1) == Some(no as usize),
            "FX オブジェクト数が一致しません"
        );
        Ok(Self {
            pool,
            objects,
            params,
            techniques,
        })
    }

    fn object(&self, v: Value, usage: u32) -> Result<&'a [u8]> {
        let id = self.pool.at(v.offset)?.word()?;
        self.object_bytes(id, usage)
    }
    fn object_bytes(&self, id: u32, usage: u32) -> Result<&'a [u8]> {
        let obj = self
            .objects
            .get(&id)
            .with_context(|| format!("FX オブジェクト {id} がありません"))?;
        ensure!(obj.usage == usage, "FX オブジェクト {id} の用途が不正です");
        Ok(obj.bytes)
    }
    fn literal(&self, v: Value, d: &Descriptor) -> Result<String> {
        if d.kind == 4 {
            if d.elements == 0 {
                return quoted(self.object(v, 0)?);
            }
            let mut ids = self.pool.at(v.offset)?.block(d.elements, 4)?;
            let mut out = String::from("{ ");
            for i in 0..d.elements {
                if i != 0 {
                    out.push_str(", ");
                }
                out += &quoted(self.object_bytes(ids.word()?, 0)?)?;
            }
            out += " }";
            return Ok(out);
        }
        ensure!(d.width > 0, "FX 定数の型が不正です");
        // Effect defaults are packed, unlike padded shader registers.
        // Check the full extent before expanding a file-supplied count.
        let n = d.elements.max(1);
        let stride = d.width * d.rows;
        let mut words = self.pool.at(v.offset)?.block(n, stride as usize * 4)?;
        let mut out = String::new();
        if d.elements != 0 {
            out.push_str("{ ");
        }
        for j in 0..n {
            if j != 0 {
                out.push_str(", ");
            }
            if d.class >= 2 || (d.elements != 0 && stride > 1) {
                write!(out, "{}(", d.type_name())?;
            } else if stride > 1 {
                out.push_str("{ ");
            }
            for i in 0..stride {
                if i != 0 {
                    out.push_str(", ");
                }
                let bits = words.word()?;
                out += &match d.kind {
                    1 => (bits != 0).to_string(),
                    2 => (bits as i32).to_string(),
                    3 => float(f32::from_bits(bits))?,
                    _ => bail!("未対応の FX 定数です"),
                };
            }
            if d.class >= 2 || (d.elements != 0 && stride > 1) {
                out.push(')');
            } else if stride > 1 {
                out.push_str(" }");
            }
        }
        if d.elements != 0 {
            out.push_str(" }");
        }
        Ok(out)
    }
    fn annotations(&self, values: &[Value]) -> Result<String> {
        if values.is_empty() {
            return Ok(String::new());
        }
        let mut out = String::from(" < ");
        for &v in values {
            let d = descriptor(self.pool, v)?;
            ensure!(
                !d.name.is_empty()
                    && d.semantic.is_empty()
                    && d.elements == 0
                    && !matches!(d.class, 2 | 3),
                "FX 注釈の名前・意味が不正です"
            );
            write!(
                out,
                "{}{} {} = {}; ",
                d.ty,
                suffix(d.width),
                d.name,
                self.literal(v, &d)?
            )?;
        }
        out.push('>');
        Ok(out)
    }
    fn sampler(&self, states: &[State], bindings: &Bindings) -> Result<String> {
        let mut out = String::from(" = sampler_state { ");
        for s in states {
            ensure!(
                s.index == 0x100,
                "未対応の FX サンプラー状態のインデックス {}",
                s.index
            );
            let d = descriptor(self.pool, s.value)?;
            if s.key == 164 {
                ensure!(
                    matches!(d.kind, 5 | 7..=9),
                    "FX テクスチャ参照の型が不正です"
                );
                let name = identifier(terminated(self.object(s.value, 1)?)?)?;
                ensure!(
                    bindings
                        .get(name)
                        .is_some_and(|d| matches!(d.kind, 5 | 7..=9)),
                    "FX テクスチャ {name} がありません"
                );
                write!(out, "Texture = <{name}>; ")?;
            } else {
                let key = match s.key {
                    165 => "AddressU",
                    166 => "AddressV",
                    167 => "AddressW",
                    168 => "BorderColor",
                    169 => "MagFilter",
                    170 => "MinFilter",
                    171 => "MipFilter",
                    172 => "MipMapLodBias",
                    173 => "MaxMipLevel",
                    174 => "MaxAnisotropy",
                    175 => "SRGBTexture",
                    _ => bail!("未対応の FX サンプラー状態 {}", s.key),
                };
                ensure!(
                    d.kind == if s.key == 172 { 3 } else { 2 } && d.scalar_state(),
                    "FX サンプラー状態の型が不正です"
                );
                let code = self.pool.at(s.value.offset)?.word()?;
                if matches!(s.key, 168 | 172..=175) {
                    let val = if s.key == 172 {
                        float(f32::from_bits(code))?
                    } else {
                        code.to_string()
                    };
                    write!(out, "{key} = {val}; ")?;
                    continue;
                }
                let val = match (s.key, code) {
                    (165..=167, 1) => "WRAP",
                    (165..=167, 2) => "MIRROR",
                    (165..=167, 3) => "CLAMP",
                    (165..=167, 4) => "BORDER",
                    (165..=167, 5) => "MIRRORONCE",
                    (171, 0) => "NONE",
                    (169..=171, 1) => "POINT",
                    (169..=171, 2) => "LINEAR",
                    (169..=171, 3) => "ANISOTROPIC",
                    _ => bail!("未対応の FX サンプラー状態 {key}={code}"),
                };
                write!(out, "{key} = {val}; ")?;
            }
        }
        out.push('}');
        Ok(out)
    }
    // Compiled pass assignments either own bytecode or refer to a named
    // global. Resolve an indexed reference to the original object ID so
    // multiple passes using it share one generated entry point.
    fn shader_id(&self, v: Value, kind: u32) -> Result<u32> {
        let id = self.pool.at(v.offset)?.word()?;
        let obj = self.objects.get(&id).context("FX シェーダーがありません")?;
        if matches!(obj.usage, 0 | 2) {
            return Ok(id);
        }
        ensure!(obj.usage == 1, "FX シェーダーの参照形式が不正です");
        let reference = std::str::from_utf8(terminated(obj.bytes)?)?;
        let (name, index) = match reference.split_once('[') {
            None => (reference, None),
            Some((name, tail)) => {
                let raw = tail
                    .strip_suffix(']')
                    .context("FX シェーダーの添字が不正です")?;
                ensure!(
                    raw.bytes().all(|c| c.is_ascii_digit()),
                    "FX シェーダーの添字が不正です"
                );
                (name, Some(raw.parse::<u32>()?))
            }
        };
        identifier(name.as_bytes())?;
        for p in &self.params {
            let d = descriptor(self.pool, p.value)?;
            if d.name == name {
                ensure!(
                    d.kind == kind && (d.elements != 0) == index.is_some(),
                    "FX シェーダー参照の型が不正です ({name})"
                );
                let i = index.unwrap_or(0);
                ensure!(
                    i < d.elements.max(1),
                    "FX シェーダーの添字が範囲外です ({reference})"
                );
                let mut ids = self.pool.at(p.value.offset)?.block(d.elements.max(1), 4)?;
                ids.take(i as usize * 4)?;
                return ids.word();
            }
        }
        bail!("FX シェーダーがありません ({name})")
    }
    fn source(&self) -> Result<String> {
        let mut out = String::new();
        let mut bindings = Bindings::new();
        for p in &self.params {
            let d = descriptor(self.pool, p.value)?;
            ensure!(
                !d.name.is_empty()
                    && !d.name.starts_with("m3fx_")
                    && bindings.insert(d.name, d).is_none(),
                "FX パラメーター名が不正または重複しています ({})",
                d.name
            );
        }
        for p in &self.params {
            let d = descriptor(self.pool, p.value)?;
            if matches!(d.kind, 15 | 16) {
                let mut ids = self.pool.at(p.value.offset)?.block(d.elements.max(1), 4)?;
                for _ in 0..d.elements.max(1) {
                    self.object_bytes(ids.word()?, 0)?;
                }
                continue;
            }
            if d.elements != 0 && !p.states.is_empty() {
                let ann = self.annotations(&p.annotations)?;
                for (i, states) in p.states.iter().enumerate() {
                    let qualifier = if p.shared { "shared " } else { "" };
                    write!(out, "{qualifier}{} m3fx_{}_{i}", d.type_name(), d.name)?;
                    if !d.semantic.is_empty() {
                        write!(out, " : {}", d.semantic)?;
                    }
                    writeln!(out, "{ann}{};", self.sampler(states, &bindings)?)?;
                }
                continue;
            }
            if p.shared {
                out += "shared ";
            }
            write!(out, "{} {}", d.type_name(), d.name)?;
            if d.elements != 0 {
                write!(out, "[{}]", d.elements)?;
            }
            if !d.semantic.is_empty() {
                write!(out, " : {}", d.semantic)?;
            }
            out += &self.annotations(&p.annotations)?;
            match d.kind {
                1..=4 => write!(out, " = {}", self.literal(p.value, &d)?)?,
                5 | 7..=9 => ensure!(
                    self.object(p.value, 0)?.is_empty(),
                    "埋め込み FX テクスチャは未対応です"
                ),
                10 | 12..=14 => out += &self.sampler(&p.states[0], &bindings)?,
                _ => bail!("未対応の FX グローバル {}", d.name),
            }
            out += ";\n";
        }
        let mut techniques = String::new();
        let mut emitted = BTreeSet::new();
        for t in &self.techniques {
            writeln!(
                techniques,
                "technique {}{} {{",
                self.pool.name(t.name)?,
                self.annotations(&t.annotations)?
            )?;
            for p in &t.items {
                writeln!(
                    techniques,
                    "pass {}{} {{",
                    self.pool.name(p.name)?,
                    self.annotations(&p.annotations)?
                )?;
                for s in &p.items {
                    ensure!(
                        s.index == 0,
                        "未対応の FX パス状態のインデックス {}",
                        s.index
                    );
                    let d = descriptor(self.pool, s.value)?;
                    if matches!(s.key, 146 | 147) {
                        let vertex = s.key == 146;
                        // FXC stores a NULL shader assignment as an integer zero.
                        if d.kind == 2
                            && d.scalar_state()
                            && self.pool.at(s.value.offset)?.word()? == 0
                        {
                            continue;
                        }
                        ensure!(
                            d.kind == if vertex { 16 } else { 15 },
                            "FX シェーダーの型が不正です"
                        );
                        let id = self.shader_id(s.value, d.kind)?;
                        let entry = format!("m3fx_main{id}");
                        ensure!(
                            !emitted.contains(&(id, !vertex)),
                            "同じ FX オブジェクトを異なるシェーダー段から参照しています"
                        );
                        if emitted.insert((id, vertex)) {
                            let obj = self.objects.get(&id).context("FX シェーダーがありません")?;
                            out += &if obj.usage == 2 {
                                self.select_shader(Reader(obj.bytes), d.kind, &entry, &bindings)
                            } else {
                                shader::translate(
                                    self.object_bytes(id, 0)?,
                                    vertex,
                                    &entry,
                                    &bindings,
                                )
                            }
                            .with_context(|| format!("シェーダー {id}"))?;
                        }
                        let (state, profile) = if vertex {
                            ("VertexShader", "vs_3_0")
                        } else {
                            ("PixelShader", "ps_3_0")
                        };
                        writeln!(techniques, "{state} = compile {profile} {entry}();")?;
                    } else {
                        let key = match s.key {
                            0 => "ZEnable",
                            1 => "FillMode",
                            3 => "ZWriteEnable",
                            4 => "AlphaTestEnable",
                            6 => "SrcBlend",
                            7 => "DestBlend",
                            8 => "CullMode",
                            9 => "ZFunc",
                            10 => "AlphaRef",
                            11 => "AlphaFunc",
                            13 => "AlphaBlendEnable",
                            22 => "StencilEnable",
                            23 => "StencilFail",
                            24 => "StencilZFail",
                            25 => "StencilPass",
                            26 => "StencilFunc",
                            27 => "StencilRef",
                            28 => "StencilMask",
                            29 => "StencilWriteMask",
                            69 => "MultiSampleMask",
                            73 => "ColorWriteEnable",
                            75 => "BlendOp",
                            79 => "SlopeScaleDepthBias",
                            88 => "TwoSidedStencilMode",
                            89 => "CCW_StencilFail",
                            90 => "CCW_StencilZFail",
                            91 => "CCW_StencilPass",
                            92 => "CCW_StencilFunc",
                            93 => "ColorWriteEnable1",
                            94 => "ColorWriteEnable2",
                            95 => "ColorWriteEnable3",
                            96 => "BlendFactor",
                            97 => "SRGBWriteEnable",
                            98 => "DepthBias",
                            99 => "SeparateAlphaBlendEnable",
                            100 => "SrcBlendAlpha",
                            101 => "DestBlendAlpha",
                            102 => "BlendOpAlpha",
                            _ => bail!("未対応の FX パス状態 {}", s.key),
                        };
                        ensure!(
                            d.scalar_state()
                                && if matches!(s.key, 79 | 98) {
                                    d.kind == 3
                                } else {
                                    matches!(d.kind, 1 | 2)
                                },
                            "FX パス状態の型が不正です"
                        );
                        let state = Descriptor { class: 0, ..d };
                        if d.kind == 2 {
                            writeln!(
                                techniques,
                                "{key} = {};",
                                self.pool.at(s.value.offset)?.word()?
                            )?;
                        } else {
                            writeln!(techniques, "{key} = {};", self.literal(s.value, &state)?)?;
                        }
                    }
                }
                techniques += "}\n";
            }
            techniques += "}\n";
        }
        out += &techniques;
        Ok(out)
    }
}

type Bindings<'a> = BTreeMap<&'a str, Descriptor<'a>>;
fn suffix(width: u32) -> String {
    if width > 1 {
        width.to_string()
    } else {
        String::new()
    }
}
pub(super) fn decode(data: &[u8]) -> Result<String> {
    Effect::read(Reader(data))
        .and_then(|fx| fx.source())
        .map_err(|e| anyhow::anyhow!("コンパイル済み FX の読み込みに失敗しました: {e:#}"))
}
