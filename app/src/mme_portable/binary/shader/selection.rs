//! FX2 state assignment with a preshader subscript. The selector can depend
//! on live controls, so do not pick an element at effect-load time.
use super::super::{Effect, descriptor, identifier};
use super::*;

impl Effect<'_> {
    pub(in super::super) fn select_shader(
        &self,
        mut data: Reader,
        kind: u32,
        entry: &str,
        bindings: &Bindings,
    ) -> Result<String> {
        // FXC prefixes an aligned byte span, including terminator and padding.
        let raw = data.blob()?;
        let end = raw
            .iter()
            .position(|&b| b == 0)
            .context("FX シェーダー配列名の終端がありません")?;
        let name = identifier(&raw[..end])?;
        let (setup, value) = preshader::expression(data, bindings)?;
        for p in &self.params {
            let d = descriptor(self.pool, p.value)?;
            if d.name != name {
                continue;
            }
            ensure!(
                d.kind == kind && d.elements > 0,
                "FX シェーダー配列の型が不正です ({name})"
            );
            let mut ids = self.pool.at(p.value.offset)?.block(d.elements, 4)?;
            let mut members = Vec::new();
            for i in 0..d.elements {
                let code = self.object_bytes(ids.word()?, 0)?;
                let label = format!("{entry}_variant{i}");
                let body = program(code, kind == 16, &label, bindings)
                    .with_context(|| format!("シェーダー {name}[{i}]"))?;
                members.push((label, body));
            }
            return dispatch(entry, &setup, &value, members);
        }
        bail!("FX シェーダー配列がありません ({name})")
    }
}

fn outputs(p: &Program) -> BTreeMap<String, (String, u32)> {
    let mut out = BTreeMap::new();
    if p.vertex {
        for (&id, io) in &p.outputs {
            for (label, sem, bits) in io.fields(id) {
                out.insert(sem.to_owned(), (label, bits.count_ones()));
            }
        }
    } else {
        for &id in p.written.keys() {
            let (sem, width) = if id == 4 {
                ("DEPTH".into(), 1)
            } else {
                (format!("COLOR{id}"), 4)
            };
            out.insert(sem, (id.to_string(), width));
        }
    }
    out
}

fn dispatch(
    entry: &str,
    setup: &str,
    value: &str,
    variants: Vec<(String, Program)>,
) -> Result<String> {
    // Join input declarations by semantic, not by the register number chosen
    // by the optimizer. The selected implementation keeps its own packing.
    let first = &variants.first().context("空のシェーダー配列です")?.1;
    let layout = outputs(first);
    let vertex = first.vertex;
    let structured = vertex || layout.len() != 1;
    let mut misc = BTreeSet::new();
    let mut fields = BTreeMap::<String, (usize, u32, bool)>::new();
    for (_, p) in &variants {
        misc.extend(p.misc.keys().copied());
        for (&id, io) in &p.inputs {
            for (_, sem, bits) in io.fields(id) {
                let index = fields.len();
                let (_, width, centroid) = fields.entry(sem.into()).or_insert((index, 0, false));
                *width = (*width).max(bits.count_ones());
                *centroid |= p.centroids.contains(&(id, bits));
            }
        }
    }
    let mut params = vec![];
    if misc.contains(&0) {
        params.push("float4 m3fx_pixel : SV_Position".into());
    }
    if misc.contains(&1) {
        params.push("bool m3fx_front : SV_IsFrontFace".into());
    }
    for (sem, &(index, width, centroid)) in &fields {
        let prefix = if centroid { "centroid " } else { "" };
        params.push(format!(
            "{prefix}float{} m3fx_a{index} : {sem}",
            suffix(width)
        ));
    }
    let mut out = String::new();
    let (result, ret) = if structured {
        let result = format!("{entry}_out");
        writeln!(out, "struct {result} {{")?;
        for (sem, (label, width)) in &layout {
            writeln!(out, "float{} o{label} : {sem};", suffix(*width))?;
        }
        out += "};\n";
        (result, "")
    } else {
        ("float4".to_owned(), " : COLOR0")
    };
    let mut body = format!(
        "{result} {entry}({}){ret} {{\n{setup}\nint m3fx_choice = int({value});\n",
        params.join(", ")
    );
    for (i, (label, p)) in variants.into_iter().enumerate() {
        let mut args = vec![];
        if p.misc.contains_key(&0) {
            args.push("m3fx_pixel".into());
        }
        if p.misc.contains_key(&1) {
            args.push("m3fx_front".into());
        }
        for (&id, io) in &p.inputs {
            for (_, sem, bits) in io.fields(id) {
                let (index, width, _) = fields[sem];
                let mut expr = format!("m3fx_a{index}");
                if width != bits.count_ones() {
                    expr.push('.');
                    expr.push_str(&"xyzw"[..bits.count_ones() as usize]);
                }
                args.push(expr);
            }
        }
        let current = outputs(&p);
        ensure!(
            layout.len() == current.len()
                && layout
                    .iter()
                    .all(|(s, (_, w))| current.get(s).is_some_and(|(_, v)| v == w)),
            "シェーダー配列の出力セマンティクスが異なります ({i})"
        );
        out += &p.emit(&label)?;
        let call = format!("{label}({})", args.join(", "));
        writeln!(body, "if (m3fx_choice == {i}) {{")?;
        if structured {
            writeln!(
                body,
                "{label}_out m3fx_part = {call};\n{result} m3fx_result;"
            )?;
            for (sem, (field, _)) in &layout {
                writeln!(
                    body,
                    "m3fx_result.o{field} = m3fx_part.o{};",
                    current[sem].0
                )?;
            }
            body += "return m3fx_result;\n";
        } else {
            writeln!(body, "return {call};")?;
        }
        body += "}\n";
    }
    // An invalid selector cannot invoke some other valid shader.
    if !vertex {
        body += "discard;\n";
    }
    writeln!(body, "return ({result})0;\n}}")?;
    out += &body;
    Ok(out)
}
