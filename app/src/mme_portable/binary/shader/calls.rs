//! SM3 CALL can only target a later label. Lower each body once, from the
//! last label back to the entry. Each call checks its own live-in lanes.
//! Passing the used registers avoids duplicating a subroutine at each call.
use super::{Operand, Program, flow, reg};
use anyhow::{Context, Result, bail, ensure};
use std::{cell::RefCell, collections::BTreeMap, fmt::Write};

pub(super) struct Instruction {
    pub offset: usize,
    pub op: u32,
    pub ctrl: u32,
    pub predicated: bool,
    pub args: Vec<u32>,
}

#[derive(Default)]
struct Access {
    need: u32,
    write: bool,
    defined: u32,
}

#[derive(Default)]
pub(super) struct Frame {
    // (register file, register number) -> requirements at entry and exit
    slots: RefCell<BTreeMap<(u32, u32), Access>>,
    depth: usize,
}

const INPUTS: u32 = 100;
const CONSTANTS: u32 = 101;

fn label(t: u32) -> Result<u32> {
    let (bank, id) = reg(t)?;
    ensure!(
        bank == 18 && matches!(t & 0x0fff0000, 0 | 0xe40000),
        "LABEL の指定が不正です"
    );
    Ok(id)
}

impl Program {
    fn defined(&self, bank: u32, id: u32) -> u32 {
        match bank {
            0 => self.temps.get(&id).copied().unwrap_or_default(),
            3 => self.address,
            19 => self.predicate,
            6 | 8 | 9 => self.written.get(&id).copied().unwrap_or_default(),
            _ => 15,
        }
    }

    // Immutable sources are checked where they are decoded. Mutable sources
    // not yet written inside a routine must be supplied by every caller.
    pub(super) fn read(&self, bank: u32, id: u32, bits: u32) -> Result<()> {
        let missing = bits & !self.defined(bank, id);
        if let Some(frame) = &self.frame {
            frame.slots.borrow_mut().entry((bank, id)).or_default().need |= missing;
        } else {
            ensure!(
                missing == 0,
                "入力レジスター {bank}:{id} の未定義成分 {missing:#x}"
            );
        }
        Ok(())
    }

    pub(super) fn store(&mut self, bank: u32, id: u32, bits: u32) {
        if let Some(frame) = &mut self.frame {
            frame.slots.get_mut().entry((bank, id)).or_default().write = true;
        }
        self.mark(bank, id, bits);
    }

    pub(super) fn loop_address(&self) -> Result<String> {
        if let Some(depth) = self
            .blocks
            .iter()
            .rposition(|b| matches!(b, flow::Block::Loop))
        {
            return Ok(format!("m3fx_al{depth}"));
        }
        ensure!(self.frame.is_some(), "aL が LOOP の外で参照されています");
        self.read(15, 0, 1)?;
        Ok("m3fx_outer_al".to_owned())
    }

    pub(super) fn array_read(&self, bank: u32) -> Result<()> {
        self.read(if bank == 1 { INPUTS } else { CONSTANTS }, 0, 0)
    }

    fn parameter(&self, bank: u32, id: u32) -> Result<(&'static str, String, String)> {
        let mut suffix = String::new();
        let (ty, name) = match bank {
            0 => ("float4", format!("m3fx_r{id}")),
            1 => ("float4", format!("m3fx_v{id}")),
            2 => ("float4", format!("m3fx_c{id}")),
            3 => ("int4", "m3fx_a0addr".into()),
            6 | 8 | 9 => ("float4", format!("m3fx_o{id}")),
            15 => ("int", "m3fx_outer_al".into()),
            17 => ("float4", format!("m3fx_misc{id}")),
            19 => ("bool4", "m3fx_pred".into()),
            INPUTS | CONSTANTS => {
                let (size, var) = self.reg_file(if bank == INPUTS { 1 } else { 2 })?;
                suffix = format!("[{size}]");
                ("float4", var.into())
            }
            _ => bail!("サブルーチン引数が不正です"),
        };
        Ok((ty, name, suffix))
    }

    fn invoke(
        &mut self,
        entry: &str,
        instruction: &Instruction,
        routines: &BTreeMap<u32, Frame>,
    ) -> Result<()> {
        let (target, condition) = match (instruction.op, instruction.args.as_slice()) {
            (25, &[l]) => (label(l)?, None),
            (26, &[l, c]) => (label(l)?, Some(c)),
            _ => bail!("CALL の引数が不正です"),
        };
        ensure!(
            !instruction.predicated && instruction.ctrl == 0,
            "CALL の修飾子が不正です"
        );
        let sub = routines
            .get(&target)
            .with_context(|| format!("未定義または後方への CALL l{target}"))?;
        // Both vs_3_0 and ps_3_0 have a four-entry return address stack.
        ensure!(sub.depth < 4, "SM3 の CALL スタックを超えています");
        if let Some(frame) = &mut self.frame {
            frame.depth = frame.depth.max(sub.depth + 1);
        }
        if let Some(cond) = condition {
            self.control(
                40,
                0,
                &[Operand {
                    token: cond,
                    relative: None,
                }],
            )?;
        }
        let mut args = Vec::new();
        let slots = sub.slots.borrow();
        for (&(bank, id), access) in slots.iter() {
            if bank == 15 {
                args.push(self.loop_address()?);
            } else {
                self.read(bank, id, access.need)?;
                args.push(self.parameter(bank, id)?.1);
            }
        }
        writeln!(self.code, "{entry}_label{target}({});", args.join(", "))?;
        for (&(bank, id), access) in slots.iter() {
            if access.write {
                self.store(bank, id, access.defined);
            }
        }
        if condition.is_some() {
            self.flow(43, 0, &[])?;
        }
        Ok(())
    }

    pub(super) fn control(&mut self, op: u32, ctrl: u32, args: &[Operand]) -> Result<()> {
        // A predicate passed into a routine is defined by the caller, not
        // by SETP in the routine. Keep that distinction after testing it.
        if let (40 | 96, &[arg]) = (op, args)
            && reg(arg.plain()?)? == (19, 0)
        {
            let bit = 1 << ((arg.token >> 16) & 3);
            self.read(19, 0, bit)?;
            let saved = self.predicate;
            self.predicate |= bit;
            let result = self.loop_flow(op, ctrl, args);
            self.predicate = saved;
            return result;
        }
        self.loop_flow(op, ctrl, args)
    }

    fn finish_routine(&mut self, entry: &str, label: u32) -> Result<Frame> {
        let mut frame = self
            .frame
            .take()
            .context("サブルーチンの開始がありません")?;
        let mut params = Vec::new();
        for (&(bank, id), access) in frame.slots.get_mut() {
            let (ty, name, suffix) = self.parameter(bank, id)?;
            let mode = if access.write { "inout " } else { "" };
            params.push(format!("{mode}{ty} {name}{suffix}"));
            access.defined = self.defined(bank, id);
        }
        writeln!(
            self.helpers,
            "void {entry}_label{label}({}) {{",
            params.join(", ")
        )?;
        if self.code.contains("m3fx_p")
            && self
                .code
                .split("m3fx_p")
                .skip(1)
                .any(|s| s.starts_with(|c: char| c.is_ascii_digit()))
        {
            self.helpers += &self.constants.code;
        }
        self.helpers += &self.code;
        self.helpers += "}\n";
        self.code.clear();
        self.temps.clear();
        self.written.clear();
        self.predicate = 0;
        self.address = 0;
        self.guards.clear();
        Ok(frame)
    }

    pub(super) fn translate_bodies(&mut self, entry: &str, code: &[Instruction]) -> Result<()> {
        let mut routines = BTreeMap::new();
        let mut sections = Vec::new();
        let mut current = None;
        let mut start = 0;
        let mut returned = false;
        for (i, item) in code.iter().enumerate() {
            if item.op == 30 {
                ensure!(
                    returned && !item.predicated && item.ctrl == 0,
                    "LABEL の直前に RET が必要です"
                );
                let &[t] = item.args.as_slice() else {
                    bail!("LABEL の引数が不正です")
                };
                current = Some(label(t)?);
                start = i + 1;
                returned = false;
            } else {
                ensure!(!returned, "RET の後に LABEL がありません");
                if item.op == 28 {
                    ensure!(
                        !item.predicated && item.ctrl == 0 && item.args.is_empty(),
                        "RET の引数が不正です"
                    );
                    sections.push((current, &code[start..i]));
                    returned = true;
                }
            }
        }
        if !returned {
            ensure!(current.is_none(), "サブルーチン末尾に RET がありません");
            sections.push((None, code));
        }
        // DCL and DEF* describe the whole stage. A DEFI for a loop may
        // follow arithmetic in the entry body. Resolve those records once
        // before lowering any subroutine that can read them.
        let declares = |op| matches!(op, 31 | 47 | 48 | 81);
        let &(_, main) = sections.first().context("SM3 の本体がありません")?;
        for i in main.iter().filter(|i| declares(i.op)) {
            self.statement(i.op, i.ctrl, &i.args, i.predicated)
                .with_context(|| format!("SM3 宣言 {} (+{:#x})", i.op, i.offset))?;
        }
        for (id, body) in sections.into_iter().rev() {
            self.frame = id.map(|_| Frame::default());
            for inst in body {
                let op = inst.op;
                if matches!(op, 25 | 26 | 27 | 29 | 38..=45 | 94 | 96) {
                    self.guards.clear();
                }
                let result = match op {
                    25 | 26 => self.invoke(entry, inst, &routines),
                    op if declares(op) => {
                        ensure!(id.is_none(), "サブルーチン内の宣言または定数です");
                        continue;
                    }
                    _ => self.statement(op, inst.ctrl, &inst.args, inst.predicated),
                };
                result.with_context(|| format!("SM3 命令 {op} (+{:#x})", inst.offset))?;
            }
            ensure!(self.blocks.is_empty(), "SM3 の制御構造をまたぐ RET です");
            if let Some(id) = id {
                ensure!(
                    routines
                        .insert(id, self.finish_routine(entry, id)?)
                        .is_none(),
                    "LABEL l{id} が重複しています"
                );
            }
        }
        Ok(())
    }
}
