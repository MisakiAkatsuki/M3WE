//! SM3 vertex outputs use aL, not a0, for relative writes. Only a
//! statically covered run of outputs is a definite initialization.
use super::{Operand, Program, flow, mask, reg};
use anyhow::{Context, Result, ensure};
use std::{collections::BTreeMap, fmt::Write};

#[derive(Default)]
pub(super) struct OutputLoop {
    sequence: Option<[i64; 3]>,
    written: BTreeMap<u32, u32>,
}

impl Program {
    pub(super) fn loop_flow(&mut self, op: u32, ctrl: u32, args: &[Operand]) -> Result<()> {
        self.flow(op, ctrl, args)?;
        let depth = self.blocks.len();
        match op {
            27 => {
                let id = reg(args[1].token)?.1;
                let [n, start, step, _] = &self.constants.integers[&id];
                let sequence = n
                    .parse::<i32>()
                    .ok()
                    .zip(start.parse::<i32>().ok())
                    .zip(step.parse::<i32>().ok())
                    .map(|((n, s), d)| [n as i64, s as i64, d as i64]);
                self.output_loops.insert(
                    depth - 1,
                    OutputLoop {
                        sequence,
                        ..Default::default()
                    },
                );
            }
            29 => {
                let active = self
                    .output_loops
                    .remove(&depth)
                    .context("LOOP がありません")?;
                for (id, bits) in active.written {
                    self.store(6, id, bits);
                }
            }
            44 | 45 | 96 => {
                if let Some(i) = self
                    .blocks
                    .iter()
                    .rposition(|b| matches!(b, flow::Block::Loop | flow::Block::Repeat))
                    && let Some(active) = self.output_loops.get_mut(&i)
                {
                    active.sequence = None;
                    active.written.clear();
                }
            }
            _ => (),
        }
        Ok(())
    }

    pub(super) fn relative_output(
        &mut self,
        base: u32,
        bits: u32,
        expr: &str,
        guard: Option<u32>,
    ) -> Result<()> {
        let offset = self.loop_address()?;
        let active = self
            .output_loops
            .last_key_value()
            .map(|(&index, l)| (index, l.sequence));
        let extent = active.and_then(|(_, s)| s);
        let mut targets = Vec::new();
        for (&id, io) in &self.outputs {
            if let Some([n, first, step]) = extent {
                let diff = id as i64 - base as i64 - first;
                let included = if step == 0 {
                    n > 0 && diff == 0
                } else {
                    diff % step == 0 && (0..n).contains(&(diff / step))
                };
                if !included {
                    continue;
                }
                ensure!(bits & !io.bits == 0, "相対出力 o{id} のマスクが不正です");
            }
            if bits & !io.bits == 0 {
                targets.push(id);
            }
        }
        if let Some([n, _, step]) = extent
            && n > 0
        {
            ensure!(
                targets.len() as i64 == if step == 0 { 1 } else { n },
                "相対出力に未宣言のレジスターがあります"
            );
        }
        let sw = mask(bits);
        let predicate = guard.map(|t| self.guard(t, bits)).transpose()?;
        writeln!(self.code, "{{ float4 m3fx_outvalue = {expr};")?;
        for id in targets {
            self.store(6, id, 0);
            writeln!(self.code, "if ({offset} == {}) {{", id as i64 - base as i64)?;
            if let Some(tests) = &predicate {
                for (i, test) in tests.iter().enumerate() {
                    if bits & (1 << i) != 0 {
                        let c = super::lane(i as u32);
                        writeln!(
                            self.code,
                            "if ({test}) {{ m3fx_o{id}.{c} = m3fx_outvalue.{c}; }}"
                        )?;
                    }
                }
            } else {
                writeln!(self.code, "m3fx_o{id}.{sw} = m3fx_outvalue.{sw};")?;
                if let Some((depth, Some(_))) = active
                    && self.blocks.len() == depth + 1
                {
                    let l = self
                        .output_loops
                        .get_mut(&depth)
                        .context("LOOP がありません")?;
                    *l.written.entry(id).or_default() |= bits;
                }
            }
            self.code += "}\n";
        }
        self.code += "}\n";
        Ok(())
    }
}
