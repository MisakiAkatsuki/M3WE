//! SM3 structured flow. Keep the loop counter's initial value and increment
//! independent from the number of iterations. An inner REP does not hide aL.
use super::{Operand, Program, lane, reg};
use anyhow::{Context, Result, bail, ensure};
use std::collections::BTreeMap;
use std::fmt::Write;

// Store only lanes first defined by the current arm. A stack of complete
// register maps would multiply memory use by the nesting depth.
type Writes = BTreeMap<(u32, u32), u32>;

pub(super) enum Block {
    Repeat,
    Loop,
    If(Writes),
    Else(Writes, Writes),
}

pub(super) fn comparison(ctrl: u32) -> Result<&'static str> {
    Ok(match ctrl {
        1 => ">",
        2 => "==",
        3 => ">=",
        4 => "<",
        5 => "!=",
        6 => "<=",
        _ => bail!("比較条件が不正です ({ctrl})"),
    })
}
impl Program {
    fn lanes(&mut self, bank: u32, id: u32) -> &mut u32 {
        match bank {
            0 => self.temps.entry(id).or_default(),
            3 => &mut self.address,
            19 => &mut self.predicate,
            _ => self.written.entry(id).or_default(),
        }
    }

    pub(super) fn mark(&mut self, bank: u32, id: u32, bits: u32) {
        let lanes = self.lanes(bank, id);
        let new = bits & !*lanes;
        *lanes |= bits;
        if new != 0 {
            for block in self.blocks.iter_mut().rev() {
                if let Block::If(delta) | Block::Else(_, delta) = block {
                    *delta.entry((bank, id)).or_default() |= new;
                    break;
                }
            }
        }
    }

    fn rollback(&mut self, delta: &Writes) {
        for (&(bank, id), bits) in delta {
            *self.lanes(bank, id) &= !bits;
        }
    }

    fn test(&self, arg: Operand) -> Result<String> {
        let tok = arg.plain()?;
        let component = (tok >> 16) & 3;
        let sw = (tok >> 16) & 255;
        ensure!(
            sw == component * 0x55 || sw == 0xe4,
            "条件レジスターの成分が不正です"
        );
        let v = match reg(tok)? {
            (14, id) => self
                .constants
                .booleans
                .get(&id)
                .context("未定義の bool 定数です")?
                .clone(),
            (19, 0) if self.predicate & (1 << component) != 0 => {
                format!("m3fx_pred.{}", lane(component))
            }
            _ => bail!("未定義または不正な条件レジスターです"),
        };
        match (tok >> 24) & 15 {
            0 => Ok(v),
            13 => Ok(format!("!({v})")),
            _ => bail!("真偽値の修飾子が不正です"),
        }
    }

    pub(super) fn flow(&mut self, op: u32, ctrl: u32, args: &[Operand]) -> Result<()> {
        use Block::*;
        match (op, args) {
            (38, &[count]) | (27, &[_, count]) => {
                if op == 27 {
                    let t = args[0].plain()?;
                    ensure!(
                        reg(t)? == (15, 0) && matches!(t & 0x0fff0000, 0 | 0xe40000),
                        "LOOP には aL が必要です"
                    );
                }
                let t = count.plain()?;
                let (bank, id) = reg(t)?;
                ensure!(
                    bank == 7 && t & 0x0fff0000 == 0xe40000,
                    "反復回数の定数が不正です"
                );
                let [n, start, step, _] = self
                    .constants
                    .integers
                    .get(&id)
                    .context("反復用の整数定数がありません")?;
                let depth = self.blocks.len();
                let i = format!("m3fx_i{depth}");
                writeln!(self.code, "for (int {i} = 0; {i} < {n}; {i}++) {{")?;
                if op == 27 {
                    writeln!(
                        self.code,
                        "int m3fx_al{depth} = ({start}) + {i} * ({step});"
                    )?;
                    self.blocks.push(Loop);
                } else {
                    self.blocks.push(Repeat);
                }
            }
            (29 | 39 | 43, []) => {
                match (op, self.blocks.pop()) {
                    (29, Some(Loop)) | (39, Some(Repeat)) => (),
                    (43, Some(If(first))) => self.rollback(&first),
                    (43, Some(Else(first, second))) => {
                        self.rollback(&second);
                        for ((bank, id), left) in first {
                            if let Some(right) = second.get(&(bank, id)) {
                                self.mark(bank, id, left & right);
                            }
                        }
                    }
                    _ => bail!("シェーダー制御構造の終端が不正です ({op})"),
                }
                self.code += "}\n";
            }
            (42, []) => {
                let Some(If(first)) = self.blocks.pop() else {
                    bail!("対応する IF がありません");
                };
                self.rollback(&first);
                self.blocks.push(Else(first, Writes::new()));
                self.code += "} else {\n";
            }
            (40 | 41 | 44 | 45 | 96, _) => {
                let cond = match (op, args) {
                    (44, []) => String::new(),
                    (40 | 96, &[a]) => self.test(a)?,
                    (41 | 45, &[a, b]) => format!(
                        "({}).x {} ({}).x",
                        self.source(a, 1)?,
                        comparison(ctrl)?,
                        self.source(b, 1)?
                    ),
                    _ => bail!("分岐命令の引数が不正です ({op})"),
                };
                if matches!(op, 40 | 41) {
                    self.blocks.push(If(Writes::new()));
                    writeln!(self.code, "if ({cond}) {{")?;
                } else {
                    ensure!(
                        self.blocks.iter().any(|b| matches!(b, Loop | Repeat)),
                        "反復の外に BREAK があります"
                    );
                    if op == 44 {
                        self.code += "break;\n";
                    } else {
                        writeln!(self.code, "if ({cond}) {{ break; }}")?;
                    }
                }
            }
            _ => bail!("制御命令の引数が不正です ({op})"),
        }
        Ok(())
    }
}
