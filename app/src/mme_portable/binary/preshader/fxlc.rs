//! FXLC addresses components, not vectors. A vector opcode reads every
//! operand before updating any destination, even on overlapping copies.
use super::{Constants, Reader, float};
use anyhow::{Context, Result, bail, ensure};
use std::{collections::BTreeMap, fmt::Write, ops::Range};

#[derive(Clone, Copy)]
struct Input {
    index: Option<[u32; 2]>,
    bank: u32,
    base: u32,
}

struct Registers<'a> {
    literals: Reader<'a>,
    input: Constants,
    temp: BTreeMap<u32, String>,
    // Cache the packed constant file once for all indexed reads.
    mask: Option<u32>,
}

impl Registers<'_> {
    fn scalar(&self, shader: &Constants, bank: u32, pos: u32) -> Result<String> {
        let value = match bank {
            1 => {
                let start = (pos as usize).checked_mul(8).context("CLIT 範囲外")?;
                let bytes = self.literals.0.get(start..).context("CLIT 範囲外")?;
                return float(f64::from_le_bytes(Reader(bytes).take(8)?.try_into()?) as f32);
            }
            2 => self.input.floats.get(&pos),
            4 => shader.floats.get(&pos),
            5 => {
                return shader
                    .booleans
                    .get(&(pos / 4))
                    .map(|v| format!("float({v})"))
                    .context("FXLC 未定義の bool");
            }
            6 => {
                return shader
                    .integers
                    .get(&(pos / 4))
                    .map(|v| format!("float({})", v[(pos % 4) as usize]))
                    .context("FXLC 未定義の int");
            }
            7 => self.temp.get(&pos),
            _ => bail!("未対応の FXLC 入力 {bank}"),
        };
        value
            .cloned()
            .with_context(|| format!("FXLC 未定義の入力 {bank}:{pos}"))
    }

    fn read(&mut self, shader: &mut Constants, arg: Input, lane: u32) -> Result<String> {
        let pos = arg
            .base
            .checked_add(lane)
            .context("FXLC 入力位置のオーバーフロー")?;
        let Some([bank, index]) = arg.index else {
            return self.scalar(shader, arg.bank, pos);
        };
        ensure!(
            arg.bank == 2,
            "FXLC の相対定数以外の参照です ({})",
            arg.bank
        );
        let offset = self.scalar(shader, bank, index)?;
        let mask = if let Some(mask) = self.mask {
            mask
        } else {
            let (&last, _) = self
                .input
                .floats
                .last_key_value()
                .context("FXLC の相対定数がありません")?;
            // The address wraps in register units. The tail up to the
            // next power of two and unused CTAB components read as zero.
            let size = (last / 4 + 1)
                .checked_next_power_of_two()
                .context("FXLC アドレス範囲外")?;
            write!(shader.code, "float4 m3fx_packed[{size}] = {{")?;
            for j in 0..size {
                if j != 0 {
                    shader.code.push(',');
                }
                shader.code += "float4(";
                for k in 0..4 {
                    if k != 0 {
                        shader.code.push(',');
                    }
                    shader.code += self
                        .input
                        .floats
                        .get(&(4 * j + k))
                        .map_or("0.0", String::as_str);
                }
                shader.code.push(')');
            }
            shader.code += "};\n";
            self.mask = Some(size - 1);
            size - 1
        };
        Ok(format!(
            "m3fx_packed[(uint(int(round({offset}))) + {}u) & {mask}u].{}",
            pos / 4,
            super::super::shader::lane(pos)
        ))
    }
}

fn expression(op: u32, v: &[String]) -> Result<String> {
    let a = &v[0];
    Ok(match op {
        0x1000 => a.clone(),
        0x1010 => format!("-({a})"),
        0x1030 => format!("1.0 / ({a})"),
        0x1040 => format!("frac({a})"),
        0x1050 => format!("exp2({a})"),
        0x1060 => format!("({a} == 0.0 ? 0.0 : log2(abs({a})))"),
        0x1070 => format!("rsqrt(abs({a}))"),
        0x1080 => format!("sin({a})"),
        0x1090 => format!("cos({a})"),
        0x10a0 => format!("asin({a})"),
        0x10b0 => format!("acos({a})"),
        0x10c0 => format!("atan({a})"),
        0x2000 => format!("min({a}, {})", v[1]),
        0x2010 => format!("max({a}, {})", v[1]),
        0x2020 => format!("({a} < {} ? 1.0 : 0.0)", v[1]),
        0x2030 => format!("({a} >= {} ? 1.0 : 0.0)", v[1]),
        0x2040 => format!("{a} + {}", v[1]),
        0x2050 => format!("{a} * {}", v[1]),
        0x2060 => format!("atan2({a}, {})", v[1]),
        0x3000 => format!("{a} >= 0.0 ? {} : {}", v[1], v[2]),
        0x5000 | 0x70e0 => {
            let (x, y) = v.split_at(v.len() / 2);
            x.iter()
                .zip(y)
                .map(|(l, r)| format!("({l} * {r})"))
                .collect::<Vec<_>>()
                .join(" + ")
        }
        _ => bail!("未対応の FXLC 命令 {op:#x}"),
    })
}

pub(super) fn evaluate(
    mut fx: Reader,
    mut input: Constants,
    literals: Reader,
    shader: &mut Constants,
    ranges: &[Range<u32>],
    bools: Range<u32>,
    ints: Range<u32>,
) -> Result<()> {
    // In an FX preshader CTAB, b# and i# use the corresponding shader
    // registers as inputs, whereas the c# bank is local to the preshader.
    for (id, b) in std::mem::take(&mut input.booleans) {
        ensure!(
            id < 16 && shader.booleans.insert(id, b).is_none(),
            "PRES bool 重複または範囲外"
        );
    }
    for (id, v) in std::mem::take(&mut input.integers) {
        ensure!(
            id < 16 && shader.integers.insert(id, v).is_none(),
            "PRES int 重複または範囲外"
        );
    }
    let mut regs = Registers {
        literals,
        input,
        temp: BTreeMap::new(),
        mask: None,
    };
    for i in 0..fx.word()? {
        let [header, nsrc] = fx.fields()?;
        let op = (header >> 16) & 0x7fff;
        let broadcast = header >> 31 != 0;
        let width = header & 0xffff;
        let arity = match op {
            0x1000 | 0x1010 | 0x1030 | 0x1040 | 0x1050 | 0x1060 | 0x1070 | 0x1080 | 0x1090
            | 0x10a0 | 0x10b0 | 0x10c0 => 1,
            0x2000 | 0x2010 | 0x2020 | 0x2030 | 0x2040 | 0x2050 | 0x2060 | 0x5000 => 2,
            0x3000 => 3,
            0x70e0 if matches!(nsrc, 6 | 8) => nsrc,
            _ => bail!("未対応の FXLC 命令 {op:#x} (命令 {i})"),
        };
        ensure!(
            (1..=4).contains(&width) && nsrc == arity,
            "FXLC 命令 {i} の引数が不正です"
        );
        let mut args = Vec::new();
        for _ in 0..nsrc {
            let index = match fx.word()? {
                0 => None,
                1 => Some(fx.fields()?),
                _ => bail!("FXLC の相対参照が不正です"),
            };
            let [bank, base] = fx.fields()?;
            args.push(Input { index, bank, base });
        }
        let [relative, bank, start] = fx.fields()?;
        ensure!(relative == 0, "FXLC の出力への相対参照です");
        let dot = op == 0x5000;
        let mut values = Vec::new();
        for lane in 0..if dot { 1 } else { width } {
            let mut v = Vec::new();
            for (j, &arg) in args.iter().enumerate() {
                for k in 0..if dot { width } else { 1 } {
                    let offset = if j == 0 && broadcast { 0 } else { lane + k };
                    v.push(regs.read(shader, arg, offset)?);
                }
            }
            let expr = expression(op, &v)?;
            let name = format!("m3fx_p{i}_{lane}");
            writeln!(shader.code, "float {name} = {expr};")?;
            values.push((
                start
                    .checked_add(lane)
                    .context("FXLC 出力位置のオーバーフロー")?,
                name,
            ));
        }
        for (pos, name) in values {
            let reg = pos / 4;
            match bank {
                4 if ranges.iter().any(|r| r.contains(&reg)) => {
                    shader.floats.insert(pos, name);
                }
                5 if bools.contains(&reg) && width == 1 && pos % 4 == 0 => {
                    shader.booleans.insert(reg, format!("({name} != 0.0)"));
                }
                6 if ints.contains(&reg) => {
                    shader
                        .integers
                        .entry(reg)
                        .or_insert_with(|| std::array::from_fn(|_| "0".into()))
                        [(pos % 4) as usize] = format!("int(round({name}))");
                }
                7 => {
                    regs.temp.insert(pos, name);
                }
                _ => bail!("FXLC 出力が PRSI の範囲外または未対応です ({bank}:{pos})"),
            }
        }
    }
    ensure!(
        fx.fields()? == [0xf0f0f0f0, 0x0f0f0f0f],
        "FXLC の終端が不正です"
    );
    fx.finish()
}
