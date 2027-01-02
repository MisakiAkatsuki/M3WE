//! Translate the lanes actually consumed by each SM3 instruction. Dot
//! products, scalar math, matrix rows and texture fetches read components
//! independently of the final destination write mask.
use super::{Operand, Program, lane, mask, reg};
use anyhow::{Context, Result, bail, ensure};

fn splat(x: String) -> String {
    format!("({x}).xxxx")
}

impl Program {
    pub(super) fn expression(
        &self,
        op: u32,
        ctrl: u32,
        src: &[Operand],
        bits: u32,
    ) -> Result<String> {
        let read = |a| self.source(a, bits);
        let scalar = |a| self.source(a, 1).map(|x| format!("({x}).x"));
        let xyz = |a| self.source(a, 7).map(|x| format!("({x}).xyz"));
        Ok(match (op, src) {
            (1, &[a]) => read(a)?,
            (2 | 3 | 5, &[a, b]) => {
                let sign = match op {
                    2 => "+",
                    3 => "-",
                    _ => "*",
                };
                format!("{} {sign} {}", read(a)?, read(b)?)
            }
            (4, &[a, b, c]) => format!("{} * {} + {}", read(a)?, read(b)?, read(c)?),
            (6 | 7 | 14 | 15, &[a]) => {
                let x = scalar(a)?;
                splat(match op {
                    6 => format!("1.0 / {x}"),
                    7 => format!("rsqrt(abs({x}))"),
                    14 => format!("exp2({x})"),
                    _ => format!("log2(abs({x}))"),
                })
            }
            (8, &[a, b]) => splat(format!("dot({}, {})", xyz(a)?, xyz(b)?)),
            (9, &[a, b]) => splat(format!(
                "dot({}, {})",
                self.source(a, 15)?,
                self.source(b, 15)?
            )),
            (10 | 11, &[a, b]) => format!(
                "{}({}, {})",
                if op == 10 { "min" } else { "max" },
                read(a)?,
                read(b)?
            ),
            (12 | 13, &[a, b]) => {
                let sign = if op == 12 { "<" } else { ">=" };
                let (x, y) = (read(a)?, read(b)?);
                let terms = "xyzw"
                    .chars()
                    .map(|s| format!("(({x}).{s} {sign} ({y}).{s} ? 1.0 : 0.0)"))
                    .collect::<Vec<_>>();
                format!("float4({})", terms.join(", "))
            }
            (16, &[a]) if self.vertex => {
                let v = self.source(
                    a,
                    if bits & 4 != 0 {
                        11
                    } else {
                        u32::from(bits & 2 != 0)
                    },
                )?;
                format!(
                    "float4(1.0, max(({v}).x, 0.0), (({v}).x > 0.0 ? pow(max(({v}).y, 0.0), clamp(({v}).w, -127.9961, 127.9961)) : 0.0), 1.0)"
                )
            }
            (17, &[a, b]) => {
                let x = self.source(a, bits & 6)?;
                let y = self.source(b, bits & 10)?;
                format!("float4(1.0, ({x}).y * ({y}).y, ({x}).z, ({y}).w)")
            }
            (18, &[a, b, c]) => format!("lerp({}, {}, {})", read(c)?, read(b)?, read(a)?),
            (19 | 35, &[a]) => format!("{}({})", if op == 19 { "frac" } else { "abs" }, read(a)?),
            (20..=24, &[a, b]) => {
                let (width, height) = match op {
                    20 => (4, 4),
                    21 => (4, 3),
                    22 => (3, 4),
                    23 => (3, 3),
                    _ => (3, 2),
                };
                ensure!(
                    bits == (1 << height) - 1
                        && reg(b.token)?.0 == 2
                        && b.token & 0x0fff0000 == 0xe40000,
                    "行列命令のマスクまたは定数指定が不正です"
                );
                let used = (1 << width) - 1;
                let components = mask(used);
                let v = self.source(a, used)?;
                let mut terms = Vec::new();
                for row in 0..height {
                    ensure!(
                        (b.token & 0x7ff) + row <= 0x7ff,
                        "行列命令のレジスター範囲が不正です"
                    );
                    let r = self.source(
                        Operand {
                            token: b.token + row,
                            ..b
                        },
                        used,
                    )?;
                    terms.push(format!("dot(({v}).{components}, ({r}).{components})"));
                }
                terms.resize(4, "0.0".into());
                format!("float4({})", terms.join(", "))
            }
            (32, &[a, b]) => splat(format!("pow(abs({}), {})", scalar(a)?, scalar(b)?)),
            (33, &[a, b]) if bits & 8 == 0 => {
                format!("float4(cross({}, {}), 0.0)", xyz(a)?, xyz(b)?)
            }
            // SGN writes the component-wise sign. In the long encoding
            // the two extra registers are scratch space, not inputs.
            (34, &[a]) if self.vertex => format!("float4(sign({}))", read(a)?),
            (34, &[a, b, c]) if self.vertex => {
                ensure!(
                    reg(b.plain()?)?.0 == 0 && reg(c.plain()?)?.0 == 0,
                    "SGN の作業用レジスターが不正です"
                );
                format!("float4(sign({}))", read(a)?)
            }
            (36, &[a]) => {
                let x = self.source(a, 7 | bits)?;
                format!("({x}) * rsqrt(dot(({x}).xyz, ({x}).xyz))")
            }
            (37, &[a]) if bits & !3 == 0 => {
                let x = scalar(a)?;
                format!("float4(cos({x}), sin({x}), 0.0, 0.0)")
            }
            (88, &[a, b, c]) => {
                let (x, y, z) = (read(a)?, read(b)?, read(c)?);
                let lanes = "xyzw"
                    .chars()
                    .map(|s| format!("(({x}).{s} >= 0.0 ? ({y}).{s} : ({z}).{s})"))
                    .collect::<Vec<_>>();
                format!("float4({})", lanes.join(", "))
            }
            (90, &[a, b, c]) => splat(format!(
                "dot(({}).xy, ({}).xy) + {}",
                self.source(a, 3)?,
                self.source(b, 3)?,
                scalar(c)?
            )),
            (91 | 92, &[a]) if !self.vertex => {
                format!("{}({})", if op == 91 { "ddx" } else { "ddy" }, read(a)?)
            }
            (66 | 93 | 95, &[coord, samp, ref tail @ ..]) if !self.vertex || op == 95 => {
                let token = samp.plain()?;
                let (class, num) = reg(token)?;
                ensure!(
                    class == 10 && token & 0x0f000000 == 0,
                    "未対応または不正なサンプラー s{num}"
                );
                let (sampler, kind) = self
                    .constants
                    .samplers
                    .get(&num)
                    .with_context(|| format!("CTAB にサンプラー s{num} がありません"))?;
                let (dim, ty, used, axes) = match self.samplers.get(&num) {
                    Some(0x90000000) => ("2D", 12, 3, "xy"),
                    Some(0x98000000) => ("CUBE", 14, 7, "xyz"),
                    Some(0xa0000000) => ("3D", 13, 7, "xyz"),
                    _ => bail!("サンプラー s{num} が宣言されていません"),
                };
                ensure!(
                    *kind == 10 || *kind == ty,
                    "サンプラー s{num} の宣言と CTAB が一致しません"
                );
                let sw = (0..4)
                    .map(|i| lane(token >> (16 + i * 2)))
                    .collect::<String>();
                let coords = |v| {
                    self.source(v, used)
                        .map(|value| format!("({value}).{axes}"))
                };
                let expr = match (op, ctrl, tail) {
                    (66, 0, []) => format!("tex{dim}({sampler}, {})", coords(coord)?),
                    (66, 1, []) => {
                        format!("tex{dim}proj({sampler}, {})", self.source(coord, used | 8)?)
                    }
                    (66, 2, []) => {
                        format!("tex{dim}bias({sampler}, {})", self.source(coord, used | 8)?)
                    }
                    (93, 0, &[x, y]) => format!(
                        "tex{dim}grad({sampler}, {}, {}, {})",
                        coords(coord)?,
                        coords(x)?,
                        coords(y)?
                    ),
                    (95, 0, []) => {
                        format!("tex{dim}lod({sampler}, {})", self.source(coord, used | 8)?)
                    }
                    _ => bail!("テクスチャ命令の修飾子または引数が不正です ({op}/{ctrl})"),
                };
                if sw == "xyzw" {
                    expr
                } else {
                    format!("({expr}).{sw}")
                }
            }
            _ => bail!("未対応の命令またはオペランド数 {op}/{}", src.len()),
        })
    }
}
