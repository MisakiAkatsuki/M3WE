//! A predicated vector instruction can enable different destination lanes.
//! Evaluate once, before updating any lane (including self-swizzled reads).
use super::{Program, lane, mask, reg};
use anyhow::{Result, ensure};
use std::fmt::Write;

impl Program {
    pub(super) fn guard(&self, t: u32, bits: u32) -> Result<[String; 4]> {
        let sw = (t >> 16) & 255;
        let modifier = (t >> 24) & 15;
        ensure!(
            reg(t)? == (19, 0)
                && matches!(modifier, 0 | 13)
                && matches!(sw, 0 | 0x55 | 0xaa | 0xff | 0xe4),
            "命令の述語が不正です"
        );
        let mut components = 0;
        let expressions = std::array::from_fn(|i| {
            let k = (sw >> (2 * i)) & 3;
            if bits & (1 << i) != 0 {
                components |= 1 << k;
            }
            let negate = if modifier == 13 { "!" } else { "" };
            format!("{negate}m3fx_pred.{}", lane(k))
        });
        self.read(19, 0, components)?;
        Ok(expressions)
    }

    pub(super) fn assign(
        &mut self,
        bank: u32,
        id: u32,
        bits: u32,
        predicate: Option<u32>,
        dest: &str,
        expr: &str,
    ) -> Result<()> {
        if let Some(pred) = predicate {
            let tests = self.guard(pred, bits)?;
            let ty = if bank == 3 { "int4" } else { "float4" };
            writeln!(self.code, "{{ {ty} m3fx_value = {expr};")?;
            let mut defined = 0;
            for (i, condition) in tests.iter().enumerate() {
                if bits & (1 << i) == 0 {
                    continue;
                }
                let c = lane(i as u32);
                writeln!(
                    self.code,
                    "if ({condition}) {{ {dest}.{c} = m3fx_value.{c}; }}"
                )?;
                // Only complementary writes under the same predicate
                // establish an otherwise undefined destination lane.
                let choice = ((pred >> (16 + i * 2)) & 3) * 2 + u32::from(pred >> 24 & 15 == 13);
                let seen = self.guards.entry((bank, id, i as u32)).or_default();
                *seen |= 1 << choice;
                if *seen & (1 << (choice ^ 1)) != 0 {
                    defined |= 1 << i;
                }
            }
            self.code += "}\n";
            self.store(bank, id, defined);
        } else {
            let sw = mask(bits);
            writeln!(self.code, "{dest}.{sw} = ({expr}).{sw};")?;
            self.store(bank, id, bits);
        }
        Ok(())
    }
}
