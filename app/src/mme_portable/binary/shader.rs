//! Translate a supported Shader Model 3 token stream to a single FX entry.
//! Keep registers as float4 until the stage boundary. D3D applies source
//! swizzles before the destination mask, including on partial self-writes.
use super::{Bindings, Reader, float, preshader, suffix};
use anyhow::{Context, Result, bail, ensure};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

pub(super) fn lane(i: u32) -> char {
    b"xyzw"[(i & 3) as usize] as char
}
fn mask(bits: u32) -> String {
    (0..4).filter(|i| bits & (1 << i) != 0).map(lane).collect()
}
fn reg(token: u32) -> Result<(u32, u32)> {
    ensure!(
        token & 0x8000e000 == 0x80000000,
        "不正または相対指定のレジスター {token:#x}"
    );
    Ok((((token >> 28) & 7) | ((token >> 8) & 24), token & 0x7ff))
}
fn dest(token: u32) -> Result<(u32, u32, u32)> {
    let (bank, id) = reg(token)?;
    let bits = (token >> 16) & 15;
    ensure!(
        bits != 0 && token & 0x0fe00000 == 0,
        "未対応の出力修飾子 {token:#x}"
    );
    Ok((bank, id, bits))
}

mod calls;
#[cfg(test)]
mod extensions;
mod indexed;
mod predication;

#[path = "flow.rs"]
mod flow;
#[path = "ops.rs"]
mod ops;

#[derive(Clone, Copy)]
struct Operand {
    token: u32,
    relative: Option<u32>,
}
impl Operand {
    fn parse(tokens: &[u32]) -> Result<Vec<Self>> {
        let mut tokens = tokens.iter().copied();
        let mut args = Vec::new();
        while let Some(token) = tokens.next() {
            let relative = if token & 0x2000 != 0 {
                Some(
                    tokens
                        .next()
                        .context("相対アドレス指定が切断されています")?,
                )
            } else {
                None
            };
            args.push(Self {
                token: token & !0x2000,
                relative,
            });
        }
        Ok(args)
    }
    fn plain(self) -> Result<u32> {
        ensure!(
            self.relative.is_none(),
            "ここでは相対アドレス指定を使えません"
        );
        Ok(self.token)
    }
}

// SM3 may carry independent semantics in disjoint lanes of one register.
// Keep a separate field for each semantic at the HLSL boundary.
#[derive(Default)]
struct Interface {
    bits: u32,
    fields: Vec<(String, u32)>,
}

impl Interface {
    fn fields(&self, id: u32) -> impl Iterator<Item = (String, &str, u32)> {
        self.fields.iter().map(move |(semantic, bits)| {
            let label = if self.fields.len() == 1 {
                id.to_string()
            } else {
                format!("{id}_{}", mask(*bits))
            };
            (label, semantic.as_str(), *bits)
        })
    }
}

#[derive(Default)]
struct Program {
    vertex: bool,
    inputs: BTreeMap<u32, Interface>,
    outputs: BTreeMap<u32, Interface>,
    samplers: BTreeMap<u32, u32>,
    misc: BTreeMap<u32, u32>,
    centroids: BTreeSet<(u32, u32)>,
    guards: BTreeMap<(u32, u32, u32), u32>,
    frame: Option<calls::Frame>,
    helpers: String,
    constants: preshader::Constants,
    temps: BTreeMap<u32, u32>,
    written: BTreeMap<u32, u32>,
    blocks: Vec<flow::Block>,
    output_loops: BTreeMap<usize, indexed::OutputLoop>,
    address: u32,
    predicate: u32,
    relative: BTreeSet<u32>,
    code: String,
}
impl Program {
    fn declare(&mut self, usage: u32, d: u32) -> Result<()> {
        let flags = if self.vertex { 0 } else { d & 0x00600000 };
        let (bank, index, bits) = dest(d & !flags)?;
        ensure!(flags == 0 || bank == 1, "DCL 入力以外の補間指定です");
        if flags & (1 << 22) != 0 {
            self.centroids.insert((index, bits));
        }
        if bank == 17 && !self.vertex {
            ensure!(
                usage == 0x80000000
                    && d & (1 << 20) == 0
                    && matches!((index, bits), (0, 1..=3) | (1, 1 | 15))
                    && self.misc.insert(index, bits).is_none(),
                "vPos / vFace 宣言が不正です"
            );
            return Ok(());
        }
        ensure!(d & (1 << 20) == 0, "DCL の出力修飾子が不正です");
        if bank == 10 {
            ensure!(
                index < (if self.vertex { 4 } else { 16 })
                    && matches!(usage, 0x90000000 | 0x98000000 | 0xa0000000)
                    && bits == 15
                    && self.samplers.insert(index, usage).is_none(),
                "未対応または重複するサンプラー宣言 s{index}"
            );
            return Ok(());
        }
        ensure!(
            usage & 0xfff0fff0 == 0x80000000,
            "未対応の DCL 使用法 {usage:#x} またはマスク {bits:#x}"
        );
        let channel = (usage >> 16) & 15;
        let semantic = match usage & 15 {
            0 if channel == 0 => "POSITION".to_owned(),
            3 if channel == 0 => "NORMAL".to_owned(),
            id @ 0..=13 => {
                let stem = [
                    "POSITION",
                    "BLENDWEIGHT",
                    "BLENDINDICES",
                    "NORMAL",
                    "PSIZE",
                    "TEXCOORD",
                    "TANGENT",
                    "BINORMAL",
                    "TESSFACTOR",
                    "POSITIONT",
                    "COLOR",
                    "FOG",
                    "DEPTH",
                    "SAMPLE",
                ][id as usize];
                format!("{stem}{channel}")
            }
            _ => bail!("未対応の DCL セマンティクス {usage:#x}"),
        };
        let table = match bank {
            1 if index < (if self.vertex { 16 } else { 10 }) => &mut self.inputs,
            6 if self.vertex && index < 12 => &mut self.outputs,
            _ => bail!("未対応の DCL レジスター {bank}:{index}"),
        };
        ensure!(
            !table
                .values()
                .any(|io| io.fields.iter().any(|(s, _)| *s == semantic)),
            "DCL セマンティクスが重複しています ({semantic})"
        );
        let io = table.entry(index).or_default();
        ensure!(io.bits & bits == 0, "DCL 成分が重複しています");
        io.bits |= bits;
        io.fields.push((semantic, bits));
        Ok(())
    }
    fn source(&self, arg: Operand, used: u32) -> Result<String> {
        let token = arg.token;
        let (bank, index) = reg(token)?;
        let swizzle = |i: u32| (token >> (16 + 2 * i)) & 3;
        let mut required = 0;
        for i in 0..4 {
            if used & (1 << i) != 0 {
                required |= 1 << swizzle(i);
            }
        }
        let name = if let Some(addr) = arg.relative {
            // The index is signed, relative to the register file, not to
            // the start of a particular constant-table declaration.
            let component = (addr >> 16) & 3;
            let offset = match reg(addr)? {
                (3, 0) if self.vertex && addr & 0x0fff0000 == component * 0x550000 => {
                    self.read(3, 0, 1 << component)?;
                    format!("m3fx_a0addr.{}", lane(component))
                }
                (15, 0) if matches!(addr & 0x0fff0000, 0 | 0xe40000) => self.loop_address()?,
                _ => bail!("未定義または不正な相対レジスター {addr:#x}"),
            };
            let (size, file) = self.reg_file(bank)?;
            self.array_read(bank)?;
            // Test bounds before indexing. A relative constant read beyond
            // the register file has the D3D9 default of zero.
            format!(
                "(({offset} >= -{index} && {offset} < {size} - {index}) ? {file}[clamp({offset}, -{index}, {size}-1-{index})+{index}] : float4(0,0,0,0))"
            )
        } else {
            match bank {
                0 if index < 32 => {
                    self.read(0, index, required)?;
                    format!("m3fx_r{index}")
                }
                17 if self
                    .misc
                    .get(&index)
                    .is_some_and(|bits| index == 1 || required & !bits == 0) =>
                {
                    self.read(bank, index, required)?;
                    format!("m3fx_misc{index}")
                }
                1 if self
                    .inputs
                    .get(&index)
                    .is_some_and(|io| required & !io.bits == 0) =>
                {
                    self.read(bank, index, required)?;
                    format!("m3fx_v{index}")
                }
                2 if (0..4).all(|i| {
                    required & (1 << i) == 0 || self.constants.floats.contains_key(&(index * 4 + i))
                }) =>
                {
                    self.read(bank, index, required)?;
                    format!("m3fx_c{index}")
                }
                _ => bail!("未対応または未定義の入力レジスター {bank}:{index} ({required:#x})"),
            }
        };
        let s = format!(
            "{name}.{}",
            (0..4).map(|i| lane(swizzle(i))).collect::<String>()
        );
        Ok(match (token >> 24) & 15 {
            0 => s,
            1 => format!("(-{s})"),
            11 => format!("abs({s})"),
            12 => format!("(-abs({s}))"),
            m => bail!("未対応の入力修飾子 {m}"),
        })
    }

    fn reg_file(&self, bank: u32) -> Result<(u32, &'static str)> {
        let (end, file) = match bank {
            1 => (
                self.inputs.last_key_value().map(|(i, _)| *i + 1),
                "m3fx_inputs",
            ),
            2 if self.vertex => (
                self.constants
                    .floats
                    .last_key_value()
                    .map(|(i, _)| *i / 4 + 1),
                "m3fx_constants",
            ),
            _ => bail!("未対応の相対参照 {bank}"),
        };
        Ok((end.context("相対参照先がありません")?, file))
    }

    fn statement(&mut self, op: u32, ctrl: u32, args: &[u32], predicated: bool) -> Result<()> {
        let op = match op {
            // On SM3 partial precision EXP/LOG have the scalar, replicated
            // result of the full precision opcodes.
            78 if self.vertex => 14,
            79 if self.vertex => 15,
            other => other,
        };
        let flow = matches!(op, 27 | 29 | 38..=45 | 96);
        ensure!(
            !predicated || !flow && !matches!(op, 0 | 31 | 47 | 48 | 81 | 94),
            "この命令は述語指定できません"
        );
        ensure!(
            ctrl == 0 || matches!(op, 41 | 45 | 66 | 94),
            "未対応のシェーダー命令修飾子 {op}/{ctrl}"
        );
        match (op, args) {
            (0, []) => return Ok(()),
            (31, &[usage, d]) => return self.declare(usage, d),
            (81 | 48, &[d, x, y, z, w]) => {
                let (bank, id, bits) = dest(d)?;
                ensure!(
                    bits == 15 && d & (1 << 20) == 0,
                    "DEF の書込マスクが不正です"
                );
                match (op, bank) {
                    (81, 2) => {
                        for (i, b) in [x, y, z, w].into_iter().enumerate() {
                            ensure!(
                                self.constants
                                    .floats
                                    .insert(id * 4 + i as u32, float(f32::from_bits(b))?)
                                    .is_none(),
                                "DEF の重複 c{id}"
                            );
                        }
                    }
                    (48, 7) => ensure!(
                        self.constants
                            .integers
                            .insert(id, [x, y, z, w].map(|v| (v as i32).to_string()))
                            .is_none(),
                        "DEFI の重複 i{id}"
                    ),
                    _ => bail!("DEF の定数型が不正です"),
                }
                return Ok(());
            }
            (47, &[d, flag]) => {
                let (bank, id, bits) = dest(d)?;
                ensure!(
                    bank == 14
                        && bits == 15
                        && d & (1 << 20) == 0
                        && flag <= 1
                        && self
                            .constants
                            .booleans
                            .insert(id, (flag != 0).to_string())
                            .is_none(),
                    "DEFB の型、値または重複が不正です"
                );
                return Ok(());
            }
            (65, [d, tail @ ..]) if !self.vertex => {
                let d = *d;
                let (bank, _, bits) = dest(d)?;
                ensure!(
                    matches!(bank, 0 | 1)
                        && tail.len() == usize::from(predicated)
                        && bits == 15
                        && d & (1 << 20) == 0,
                    "TEXKILL のレジスターが不正です"
                );
                let arg = Operand {
                    token: (d & !0x000f0000) | 0xe40000,
                    relative: None,
                };
                let v = self.source(arg, 7)?;
                if let Some(&pred) = tail.first() {
                    let guard = self.guard(pred, 7)?;
                    for (i, cond) in guard.iter().take(3).enumerate() {
                        writeln!(
                            self.code,
                            "if ({cond}) {{ clip(({v}).{}); }}",
                            lane(i as u32)
                        )?;
                    }
                } else {
                    writeln!(self.code, "clip(({v}).xyz);")?;
                }
                return Ok(());
            }
            _ => {}
        }
        let (d, raw) = if flow {
            (0, args)
        } else {
            let (&d, rest) = args
                .split_first()
                .context("命令の出力レジスターがありません")?;
            (d, rest)
        };
        let relative_dest = d & 0x2000 != 0;
        let (d, raw) = if relative_dest {
            let (&t, rest) = raw
                .split_first()
                .context("相対出力のレジスターがありません")?;
            ensure!(
                self.vertex
                    && reg(d & !0x2000)?.0 == 6
                    && reg(t)? == (15, 0)
                    && matches!(t & 0x0fff0000, 0 | 0xe40000),
                "相対出力は o[aL] に限られます"
            );
            (d & !0x2000, rest)
        } else {
            (d, raw)
        };
        let (predicate, raw) = if predicated {
            let (&t, rest) = raw.split_first().context("述語レジスターがありません")?;
            (Some(t), rest)
        } else {
            (None, raw)
        };
        let operands = Operand::parse(raw)?;
        for arg in &operands {
            if arg.relative.is_some() {
                self.relative.insert(reg(arg.token)?.0);
            }
        }
        let src = operands.as_slice();
        if flow {
            return self.control(op, ctrl, src);
        }
        // _pp allows full precision on the SM3 pixel arithmetic path.
        let token = if !self.vertex && op != 94 {
            d & !(1 << 21)
        } else {
            d
        };
        let (bank, id, bits) = dest(token)?;
        if op == 46 {
            let &[a] = src else {
                bail!("MOVA 引数が不正です")
            };
            ensure!(
                self.vertex && bank == 3 && id == 0 && d & (1 << 20) == 0,
                "MOVA 出力が不正です"
            );
            let value = self.source(a, bits)?;
            return self.assign(
                bank,
                id,
                bits,
                predicate,
                "m3fx_a0addr",
                &format!("int4(round({value}))"),
            );
        }
        if op == 94 {
            ensure!(
                bank == 19 && id == 0 && d & (1 << 20) == 0,
                "SETP 出力が不正です"
            );
            let &[a, b] = src else {
                bail!("SETP 引数が不正です")
            };
            let sign = flow::comparison(ctrl)?;
            let x = self.source(a, bits)?;
            let y = self.source(b, bits)?;
            for i in 0..4 {
                if bits & (1 << i) != 0 {
                    let c = lane(i);
                    writeln!(self.code, "m3fx_pred.{c} = ({x}).{c} {sign} ({y}).{c};")?;
                }
            }
            self.store(bank, id, bits);
            return Ok(());
        }
        let (id, bits) = if bank == 9 {
            ensure!(
                !self.vertex && id == 0 && matches!(bits, 1 | 15),
                "oDepth の出力指定が不正です"
            );
            (4, 1)
        } else {
            (id, bits)
        };
        let expr = self.expression(op, ctrl, src, bits)?;
        let expr = if d & (1 << 20) != 0 {
            format!("saturate({expr})")
        } else {
            expr
        };
        if relative_dest {
            return self.relative_output(id, bits, &expr, predicate);
        }
        let dest = match bank {
            0 if id < 32 => format!("m3fx_r{id}"),
            6 if self.vertex && self.outputs.get(&id).is_some_and(|io| bits & !io.bits == 0) => {
                format!("m3fx_o{id}")
            }
            8 if !self.vertex && id < 4 => format!("m3fx_o{id}"),
            9 => "m3fx_o4".to_owned(),
            _ => bail!("未対応の出力レジスター {bank}:{id}"),
        };
        self.assign(bank, id, bits, predicate, &dest, &expr)
    }

    fn emit(mut self, entry: &str) -> Result<String> {
        ensure!(
            self.blocks.is_empty(),
            "シェーダーの IF、LOOP または REP が閉じていません"
        );
        let mut registers = String::new();
        if self.code.contains("m3fx_a0addr") {
            registers += "int4 m3fx_a0addr = 0;\n";
        }
        if self.code.contains("m3fx_pred") {
            registers += "bool4 m3fx_pred = false;\n";
        }
        for &bank in &self.relative {
            let (size, file) = self.reg_file(bank)?;
            write!(registers, "float4 {file}[{size}] = {{")?;
            for i in 0..size {
                if i > 0 {
                    registers.push_str(", ");
                }
                if bank == 1 && self.inputs.contains_key(&i) {
                    write!(registers, "m3fx_v{i}")?;
                } else if bank == 2
                    && self
                        .constants
                        .floats
                        .range(i * 4..i * 4 + 4)
                        .next()
                        .is_some()
                {
                    write!(registers, "m3fx_c{i}")?;
                } else {
                    registers += "float4(0,0,0,0)";
                }
            }
            registers += "};\n";
        }
        let mut out = self.helpers;
        let mut body = self.constants.code;
        let mut params = Vec::new();
        if self.misc.contains_key(&0) {
            params.push("float4 m3fx_pixel : SV_Position".to_owned());
            body += "float4 m3fx_misc0 = float4(m3fx_pixel.xy - 0.5, 0.0, 0.0);\n";
        }
        if self.misc.contains_key(&1) {
            params.push("bool m3fx_front : SV_IsFrontFace".to_owned());
            body += "float4 m3fx_misc1 = (m3fx_front ? 1.0 : -1.0).xxxx;\n";
        }
        for (&id, io) in &self.inputs {
            let initial = if self.vertex {
                "float4(0.0,0.0,0.0,1.0)"
            } else {
                "0.0"
            };
            writeln!(body, "float4 m3fx_v{id} = {initial};")?;
            for (label, sem, bits) in io.fields(id) {
                let qualifier = if self.centroids.contains(&(id, bits)) {
                    "centroid "
                } else {
                    ""
                };
                params.push(format!(
                    "{qualifier}float{} m3fx_a{label} : {sem}",
                    suffix(bits.count_ones())
                ));
                writeln!(body, "m3fx_v{id}.{} = m3fx_a{label};", mask(bits))?;
            }
        }
        let structured = self.vertex || self.written.keys().any(|&id| id != 0);
        if self.vertex {
            ensure!(
                self.outputs
                    .values()
                    .any(|io| io.fields.iter().any(|(s, m)| s == "POSITION" && *m == 15)),
                "頂点シェーダーに POSITION がありません"
            );
        } else {
            ensure!(
                self.written.contains_key(&0),
                "ピクセルシェーダーの COLOR0 がありません"
            );
            for &id in self.written.keys() {
                let (semantic, bits) = if id == 4 {
                    ("DEPTH".to_owned(), 1)
                } else {
                    (format!("COLOR{id}"), 15)
                };
                self.outputs.insert(
                    id,
                    Interface {
                        bits,
                        fields: vec![(semantic, bits)],
                    },
                );
            }
        }
        let result = if structured {
            let name = format!("{entry}_out");
            writeln!(out, "struct {name} {{")?;
            for (&id, io) in &self.outputs {
                for (label, sem, bits) in io.fields(id) {
                    writeln!(out, "float{} o{label} : {sem};", suffix(bits.count_ones()))?;
                }
            }
            out += "};\n";
            name
        } else {
            "float4".to_owned()
        };
        let sem = if structured { "" } else { " : COLOR0" };
        writeln!(out, "{result} {entry}({}){sem} {{", params.join(", "))?;
        for id in self
            .constants
            .floats
            .keys()
            .map(|i| i / 4)
            .collect::<BTreeSet<_>>()
        {
            let lanes: Vec<_> = (0..4)
                .map(|i| {
                    self.constants
                        .floats
                        .get(&(4 * id + i))
                        .map_or("0.0", String::as_str)
                })
                .collect();
            writeln!(body, "float4 m3fx_c{id} = float4({});", lanes.join(", "))?;
        }
        body += &registers;
        for id in self.temps.keys() {
            writeln!(body, "float4 m3fx_r{id} = 0.0;")?;
        }
        for (id, io) in &self.outputs {
            ensure!(
                self.written.get(id) == Some(&io.bits),
                "出力レジスター o{id} の書き込みが不完全です"
            );
            writeln!(body, "float4 m3fx_o{id} = 0.0;")?;
        }
        out += &body;
        out += &self.code;
        if structured {
            writeln!(out, "{result} m3fx_result;")?;
            for (&id, io) in &self.outputs {
                for (label, _, bits) in io.fields(id) {
                    writeln!(out, "m3fx_result.o{label} = m3fx_o{id}.{};", mask(bits))?;
                }
            }
            out += "return m3fx_result;\n";
        } else {
            out += "return m3fx_o0;\n";
        }
        out += "}\n";
        Ok(out)
    }
}

pub(super) fn translate(
    data: &[u8],
    vertex: bool,
    entry: &str,
    bindings: &Bindings,
) -> Result<String> {
    program(data, vertex, entry, bindings)?.emit(entry)
}

mod selection;

fn program(data: &[u8], vertex: bool, entry: &str, bindings: &Bindings) -> Result<Program> {
    let mut r = Reader(data);
    let version = r.word()?;
    ensure!(
        version == if vertex { 0xfffe0300 } else { 0xffff0300 },
        "未対応または段が異なるシェーダー {version:#x}"
    );
    let mut program = Program {
        vertex,
        ..Default::default()
    };
    let mut table = None;
    let mut pres = None;
    let mut instructions = Vec::new();
    loop {
        let offset = data.len() - r.0.len();
        let h = r.word()?;
        let op = h & 0xffff;
        match op {
            0xffff => {
                ensure!(h == op, "シェーダー終端が不正です");
                break;
            }
            0xfffe => {
                if h == 0xfffe {
                    continue;
                }
                let (tag, payload) = preshader::comment(&mut r, h)?;
                match tag {
                    b"CTAB" => ensure!(table.replace(payload).is_none(), "CTAB が重複しています"),
                    b"PRES" => ensure!(pres.replace(payload).is_none(), "PRES が重複しています"),
                    // All other D3D comment blocks are opaque (debug data,
                    // compiler metadata, or an application-defined comment).
                    _ => (),
                }
            }
            _ => {
                ensure!(h >> 29 == 0, "未対応のシェーダー命令フラグ {h:#x}");
                let args = (0..((h >> 24) & 15))
                    .map(|_| r.word())
                    .collect::<Result<Vec<_>>>()?;
                instructions.push(calls::Instruction {
                    offset,
                    op,
                    ctrl: (h >> 16) & 255,
                    predicated: h & (1 << 28) != 0,
                    args,
                });
            }
        }
    }
    r.finish()?;
    if let Some(ctab) = table {
        program.constants = preshader::table(ctab, version, bindings)?;
    }
    if let Some(data) = pres {
        preshader::apply(data, bindings, &mut program.constants)?;
    }
    program.translate_bodies(entry, &instructions)?;
    Ok(program)
}
