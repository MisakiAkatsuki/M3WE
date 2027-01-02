//! Shader constant tables, FX 2.0 selectors and FX 2.1 preshaders. These run before
//! drawing. Lower their component-addressed temporaries to named scalar
//! expressions so the results track the current effect parameters.
use super::{Bindings, Reader, float, identifier};
use anyhow::{Context, Result, bail, ensure};
use std::collections::BTreeMap;
mod fxlc;

#[derive(Default)]
pub(super) struct Constants {
    pub floats: BTreeMap<u32, String>,
    pub samplers: BTreeMap<u32, (String, u32)>,
    pub integers: BTreeMap<u32, [String; 4]>,
    pub booleans: BTreeMap<u32, String>,
    pub code: String,
}

fn cstring(data: Reader<'_>, offset: u32) -> Result<&[u8]> {
    let raw = data
        .0
        .get(offset as usize..)
        .context("CTAB 文字列の位置が範囲外です")?;
    let n = raw
        .iter()
        .position(|&b| b == 0)
        .context("CTAB 文字列の終端がありません")?;
    Ok(&raw[..n])
}

pub(super) fn table(data: Reader, version: u32, bindings: &Bindings) -> Result<Constants> {
    let [size, creator, model, n, offset, _, target] = Reader(data.0).fields()?;
    ensure!(size == 28 && model == version, "CTAB ヘッダーが不正です");
    for pos in [creator, target] {
        if pos != 0 {
            cstring(data, pos)?;
        }
    }
    let mut records = data.at(offset)?.block(n, 20)?;
    let mut out = Constants::default();
    for _ in 0..n {
        let [name, slot, count, ty, init] = records.fields()?;
        let name = identifier(cstring(data, name)?)?;
        let [desc, dims, items, members] = data.at(ty)?.fields()?;
        let (set, index) = (slot & 0xffff, slot >> 16);
        let (class, kind) = (desc & 0xffff, desc >> 16);
        let (rows, width) = (dims & 0xffff, dims >> 16);
        let d = bindings
            .get(name)
            .with_context(|| format!("CTAB に対応する FX 変数がありません ({name})"))?;
        // D3DX stores element and member counts together in a pair of WORDs.
        // Reject structures and padding in RegisterCount before doing arithmetic.
        ensure!(
            items == d.elements.max(1)
                && items <= u16::MAX as u32
                && members == 0
                && count > 0
                && count <= u16::MAX as u32
                && rows == d.rows,
            "CTAB 要素数または構造が不正です ({name})"
        );
        if set == 3 {
            ensure!(
                class == 4
                    && matches!(kind, 10 | 12..=14)
                    && matches!(d.kind, 10 | 12..=14)
                    && (d.kind == 10 || kind == 10 || d.kind == kind)
                    && width == 1
                    && count <= items
                    && index + count <= 1 << 11
                    && init == 0,
                "未対応の CTAB サンプラー {name}"
            );
            // FXC strips trailing elements that the shader never reads.
            // Use the same scalar names as the effect's state declarations.
            for i in 0..count {
                let symbol = if d.elements == 0 {
                    name.to_owned()
                } else {
                    format!("m3fx_{name}_{i}")
                };
                ensure!(
                    out.samplers
                        .insert(index + i, (symbol, kind.max(d.kind)))
                        .is_none(),
                    "CTAB サンプラーが重複しています (s{})",
                    index + i
                );
            }
            continue;
        }
        ensure!(
            kind == d.kind
                && (1..=3).contains(&kind)
                && width == d.width
                && (class == d.class || matches!((class, d.class), (2 | 3, 2 | 3))),
            "CTAB と FX の型が一致しません ({name})"
        );
        let (per_element, lanes) = match (set, kind, class) {
            (2, _, 0 | 1 | 2) | (1, 2, 0 | 1) => (rows, width),
            (2, _, 3) => (width, rows),
            (0, 1, 0 | 1) => (width, 1),
            _ => bail!("未対応の CTAB 定数 {name} (set={set}, class={class}, type={kind})"),
        };
        // D3DX may trim unused trailing registers. Slots must still belong
        // to this parameter and be addressable by the actual token format.
        ensure!(
            count <= per_element * items
                && (matches!(version, FX20 | FX21) || index + count <= 1 << 11),
            "CTAB レジスター範囲が不正です ({name})"
        );
        if init != 0 {
            data.at(init)?.block(count, if set == 0 { 4 } else { 16 })?;
        }
        for slot in 0..count {
            let reg = index + slot;
            let k = slot % per_element;
            let base = if d.elements == 0 {
                name.to_string()
            } else {
                format!("{name}[{}]", slot / per_element)
            };
            let component = |i: u32| match class {
                2 => format!("{base}[{k}][{i}]"),
                3 => format!("{base}[{i}][{k}]"),
                1 if width > 1 => format!(
                    "{base}.{}",
                    super::shader::lane(if set == 0 { k } else { i })
                ),
                _ => base.clone(),
            };
            let unique = match set {
                0 => out.booleans.insert(reg, component(0)).is_none(),
                1 => {
                    let parts = std::array::from_fn(|i| {
                        if (i as u32) < lanes {
                            component(i as u32)
                        } else {
                            "0".into()
                        }
                    });
                    out.integers.insert(reg, parts).is_none()
                }
                _ => (0..lanes).all(|i| {
                    let expr = component(i);
                    let expr = if kind == 3 {
                        expr
                    } else {
                        format!("float({expr})")
                    };
                    out.floats.insert(reg * 4 + i, expr).is_none()
                }),
            };
            ensure!(unique, "CTAB 定数が重複しています ({name})");
        }
    }
    Ok(out)
}

pub(super) fn comment<'a>(r: &mut Reader<'a>, header: u32) -> Result<(&'a [u8], Reader<'a>)> {
    ensure!(
        header & 0x8000ffff == 0xfffe,
        "シェーダーのコメント長が不正です"
    );
    let mut payload = r.block(header >> 16, 4)?;
    Ok((payload.take(4)?, payload))
}

const FX20: u32 = 0x46580200;
const FX21: u32 = 0x46580201;

struct Sections<'a> {
    registers: Option<Reader<'a>>,
    literals: Reader<'a>,
    program: Reader<'a>,
    input: Constants,
}

fn sections<'a>(mut data: Reader<'a>, version: u32, bindings: &Bindings) -> Result<Sections<'a>> {
    ensure!(data.word()? == version, "未対応の PRES バージョンです");
    let mut chunks = BTreeMap::new();
    loop {
        let token = data.word()?;
        if token == 0xffff {
            break;
        }
        let (tag, body) = comment(&mut data, token)?;
        ensure!(
            matches!(tag, b"CTAB" | b"PRSI" | b"CLIT" | b"FXLC"),
            "未対応の PRES セクション {tag:?}"
        );
        ensure!(
            chunks.insert(tag, body).is_none(),
            "PRES セクションが重複しています"
        );
    }
    data.finish()?;
    let get = |key: &[u8]| {
        chunks
            .get(key)
            .copied()
            .with_context(|| format!("PRES に {} がありません", String::from_utf8_lossy(key)))
    };
    let input = if let Some(&ctab) = chunks.get(&b"CTAB"[..]) {
        table(ctab, version, bindings)?
    } else {
        Constants::default()
    };
    ensure!(
        input.samplers.is_empty(),
        "PRES の入力にサンプラーは使えません"
    );
    let literals = if let Some(mut raw) = chunks.get(&b"CLIT"[..]).copied() {
        let n = raw.word()?;
        let values = raw.block(n, 8)?;
        raw.finish()?;
        values
    } else {
        Reader(&[])
    };
    Ok(Sections {
        input,
        registers: chunks.get(&b"PRSI"[..]).copied(),
        literals,
        program: get(b"FXLC")?,
    })
}

// A D3DX effect object selector is an FX 2.0 expression. Its return value
// is OC0.x. It has no PRSI table and must not implicitly read a shader.
pub(super) fn expression(data: Reader, bindings: &Bindings) -> Result<(String, String)> {
    let s = sections(data, FX20, bindings)?;
    ensure!(s.registers.is_none(), "FX 2.0 式に PRSI があります");
    let mut out = Constants::default();
    fxlc::evaluate(
        s.program,
        s.input,
        s.literals,
        &mut out,
        &[0..1],
        0..0,
        0..0,
    )?;
    let value = out
        .floats
        .remove(&0)
        .context("FX 2.0 式に戻り値がありません")?;
    Ok((out.code, value))
}

pub(super) fn apply(data: Reader, bindings: &Bindings, shader: &mut Constants) -> Result<()> {
    let s = sections(data, FX21, bindings)?;
    let mut prsi = s.registers.context("PRES に PRSI がありません")?;
    let [
        bool_start,
        bool_count,
        first,
        count,
        int_start,
        int_count,
        nr,
    ] = prsi.fields()?;
    // SM3 has sixteen Boolean and sixteen integer registers in each stage.
    let typed = |first: u32, n: u32| -> Result<_> {
        ensure!(
            first <= 16 && n <= 16 - first,
            "PRSI 型付き定数の範囲が不正です"
        );
        Ok(first..first + n)
    };
    let bools = typed(bool_start, bool_count)?;
    let ints = typed(int_start, int_count)?;
    ensure!(
        (nr == 0) == (count == 0) && (nr > 0 || bool_count > 0 || int_count > 0),
        "PRSI 出力範囲が不正です"
    );
    let end = first
        .checked_add(count)
        .context("PRSI レジスター範囲が不正です")?;
    let mut ranges = Vec::new();
    for _ in 0..nr {
        let [base, size] = prsi.fields()?;
        ensure!(
            base >= first && base < end && size != 0 && size <= end - base && end <= 2048,
            "PRSI 出力範囲が不正です"
        );
        ranges.push(base..base + size);
    }
    ensure!(prsi.fields()? == [0, 0], "PRSI の終端が不正です");
    prsi.finish()?;
    fxlc::evaluate(s.program, s.input, s.literals, shader, &ranges, bools, ints)
}
