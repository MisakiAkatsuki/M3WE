//! Legacy SM3 reciprocal and zero-length normal behaviour.
//!
//! A 0/0 from two different texture channels is compiled as MUL with RCP.
//! At zero RCP returns FLT_MAX, so an empty mask contributes zero. A raw
//! GPU divide produces NaN instead, which can propagate through an entire
//! filter even where the mask is zero. Work on Slang's *typed* output:
//! integer arithmetic, matrix math and overload resolution stay untouched.
use anyhow::{Result, anyhow};
use std::collections::{BTreeMap, BTreeSet};
use wgpu::naga::{self, BinaryOperator, Expression, MathFunction, Scalar, TypeInner};

#[derive(Default)]
struct Edit {
    prefix: Vec<(usize, String)>,
    close: usize,
    token: Option<(usize, String)>,
}

// WGSL emitted by Slang uses infix operators. The expression's span ends
// before the next equal-precedence operator. Parenthesized operands and
// indexes can themselves contain divisions, so skip nested operations.
fn slash(bytes: &[u8]) -> Option<usize> {
    let mut depth = 0_usize;
    for (i, &b) in bytes.iter().enumerate().rev() {
        match b {
            b')' | b']' => depth += 1,
            b'(' | b'[' => depth = depth.checked_sub(1)?,
            b'/' if depth == 0 => return Some(i),
            _ => {}
        }
    }
    None
}

pub(super) fn lower(code: String) -> Result<String> {
    if !code.contains('/')
        && !["normalize(", "inverseSqrt(", "pow(", "log2(", "log("]
            .iter()
            .any(|op| code.contains(op))
    {
        return Ok(code);
    }
    let module = naga::front::wgsl::parse_str(&code)
        .map_err(|err| anyhow!("{}", err.emit_to_string(&code)))?;
    let mut prefix = "mmeArithmetic".to_string();
    while code.contains(&prefix) {
        prefix.push('Z');
    }
    let mut edits = BTreeMap::<usize, Edit>::new();
    let mut helpers = BTreeSet::new();
    let functions = module
        .functions
        .iter()
        .map(|(_, f)| f)
        .chain(module.entry_points.iter().map(|ep| &ep.function));
    for f in functions {
        let cx = naga::proc::ResolveContext::with_locals(&module, &f.local_variables, &f.arguments);
        let mut types = naga::front::Typifier::new();
        for (h, e) in f.expressions.iter() {
            let op = match *e {
                Expression::Binary {
                    op: BinaryOperator::Divide,
                    right,
                    ..
                } => {
                    if matches!(f.expressions[right], Expression::Literal(_)) {
                        continue;
                    }
                    "div"
                }
                Expression::Math {
                    fun: MathFunction::Normalize,
                    ..
                } => "normalize",
                Expression::Math {
                    fun: MathFunction::InverseSqrt,
                    ..
                } => "inverseSqrt",
                Expression::Math {
                    fun: MathFunction::Pow,
                    ..
                } => "pow",
                Expression::Math {
                    fun: MathFunction::Log2,
                    ..
                } => "log2",
                Expression::Math {
                    fun: MathFunction::Log,
                    ..
                } => "log",
                _ => continue,
            };
            types.grow(h, &f.expressions, &cx)?;
            let n = match *types.get(h, &module.types) {
                TypeInner::Scalar(Scalar::F32) => 1,
                TypeInner::Vector {
                    size,
                    scalar: Scalar::F32,
                } => size as usize,
                _ => continue,
            };
            let Some(span) = f.expressions.get_span(h).to_range() else {
                continue;
            };
            let expr = code[span.clone()].trim();
            let start = span.end - code[span].trim_start().len();
            let end = start + expr.len();
            let ty = ["", "f32", "vec2<f32>", "vec3<f32>", "vec4<f32>"][n];
            let name = format!("{prefix}{op}{n}");
            if op == "div" {
                let Some(i) = slash(expr.as_bytes()) else {
                    continue;
                };
                let b = expr[i + 1..].trim();
                if b.parse::<f32>().is_ok() {
                    continue;
                }
                // D3DX folds the ratio of the very same register to one.
                // Do not fold separate swizzles, indexed reads or calls.
                let a = expr[..i].trim();
                if a == b
                    && a.bytes()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.'))
                {
                    edits.entry(start).or_default().token = Some((end, format!("{ty}(1.0)")));
                    continue;
                }
                edits
                    .entry(start)
                    .or_default()
                    .prefix
                    .push((end, format!("{name}({ty}(")));
                edits.entry(start + i).or_default().token =
                    Some((start + i + 1, format!("),{ty}(")));
                edits.entry(end).or_default().close += 2;
            } else if expr.starts_with(op) {
                edits.entry(start).or_default().token = Some((start + op.len(), name));
            } else {
                continue;
            }
            helpers.insert((op, n, ty));
        }
    }
    if edits.is_empty() {
        return Ok(code);
    }
    let mut out = String::with_capacity(code.len());
    let mut pos = 0;
    for (i, mut edit) in edits {
        if i < pos {
            return Err(anyhow!("演算の変換位置が重複しています"));
        }
        out.push_str(&code[pos..i]);
        pos = i;
        out.extend(std::iter::repeat_n(')', edit.close));
        edit.prefix.sort_by_key(|e| std::cmp::Reverse(e.0));
        for (_, open) in edit.prefix {
            out.push_str(&open);
        }
        if let Some((end, token)) = edit.token {
            out.push_str(&token);
            pos = end;
        }
    }
    out.push_str(&code[pos..]);
    for (op, n, ty) in helpers {
        let name = format!("{prefix}{op}{n}");
        let max = format!("{ty}(3.402823466e38)");
        let zero = format!("{ty}(0.0)");
        let one = format!("{ty}(1.0)");
        out.push_str(&match op {
            "div" => format!(
                "\nfn {name}(a:{ty},b:{ty})->{ty} {{
                     let z = b == {zero};
                     return select(a / select(b, {one}, z), a * {max}, z);
                 }}\n"
            ),
            // SM3 POW uses the magnitude of its base. A zero exponent
            // produces one, including for initially zero morph weights.
            // Feed the host intrinsic only values in its defined domain.
            "pow" => format!(
                "\nfn {name}(a:{ty},b:{ty})->{ty} {{
                     let z = a == {zero};
                     let r = pow(select(abs(a), {one}, z), b);
                     let atZero = select({zero}, {max}, b < {zero});
                     return select(select(r, atZero, z), {one}, b == {zero});
                 }}\n"
            ),
            "log2" | "log" => format!(
                "\nfn {name}(v:{ty})->{ty} {{
                     let z = v == {zero};
                     return select({op}(select(abs(v), {one}, z)), -{max}, z);
                 }}\n"
            ),
            "normalize" => format!(
                "\nfn {name}(v:{ty})->{ty} {{
                     let z = all(v == {zero});
                     return select(normalize(select(v, {one}, z)), {zero}, z);
                 }}\n"
            ),
            _ => format!(
                "\nfn {name}(v:{ty})->{ty} {{
                     let z = v == {zero};
                     return select(inverseSqrt(select(abs(v), {one}, z)), {max}, z);
                 }}\n"
            ),
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sm3_float_operators_preserve_groups_and_integer_division() -> Result<()> {
        let s = "fn a(i:i32,j:i32)->i32{return i / j;}
                 fn b(t:vec3<f32>,x:f32,y:f32)->vec3<f32>{
                    let r = x / y / (x / (x+y));
                    return normalize(t / (x / y)) / vec3<f32>(r) + t * inverseSqrt(x)
                        + pow(t, vec3<f32>(x)) + log2(t) * log(x);
                 }";
        let rewritten = lower(s.into())?;
        assert!(rewritten.contains("return i / j;"));
        assert!(rewritten.contains("mmeArithmeticdiv1("));
        assert!(rewritten.contains("mmeArithmeticdiv3("));
        assert!(rewritten.contains("mmeArithmeticnormalize3("));
        assert!(rewritten.contains("mmeArithmeticinverseSqrt1("));
        assert!(rewritten.contains("mmeArithmeticpow3("));
        assert!(rewritten.contains("mmeArithmeticlog23("));
        let m = naga::front::wgsl::parse_str(&rewritten)
            .map_err(|err| anyhow!("{}", err.emit_to_string(&rewritten)))?;
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&m)?;
        Ok(())
    }
}
