//! Make the implicit truncation of numeric D3D9 HLSL expressions explicit.
//! Work on the original, preprocessed tokens before entry point rewriting.
//! Keep scalar broadcasts, output arguments and unknown types with Slang.
use super::{arguments, inside, HashMap, Tokens};
use std::borrow::Cow;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Shape<'a> {
    #[default]
    Unknown,
    Vector(usize),
    Matrix(usize, usize),
    Record(&'a str),
}

use Shape::{Matrix, Record, Unknown, Vector};

#[derive(Clone, Copy, Default)]
struct Ty<'a> {
    shape: Shape<'a>,
    arrays: usize,
}

impl<'a> Ty<'a> {
    fn scalar(shape: Shape<'a>) -> Self {
        Self { shape, arrays: 0 }
    }
    fn shape(self) -> Shape<'a> {
        if self.arrays == 0 {
            self.shape
        } else {
            Unknown
        }
    }
    fn index(self) -> Self {
        if self.arrays != 0 {
            return Self {
                arrays: self.arrays - 1,
                ..self
            };
        }
        Self::scalar(match self.shape {
            Vector(_) => Vector(1),
            Matrix(_, n) => Vector(n),
            _ => Unknown,
        })
    }
}

fn numeric(t: &str) -> Option<Shape<'static>> {
    match t {
        "matrix" => return Some(Matrix(4, 4)),
        "vector" => return Some(Vector(4)),
        _ => {}
    }
    let s = ["float", "half", "int", "uint", "bool", "double", "fixed"]
        .into_iter()
        .find_map(|p| t.strip_prefix(p))?;
    let dim = |s: &str| s.parse::<usize>().ok().filter(|n| (1..=4).contains(n));
    Some(if let Some((rows, cols)) = s.split_once('x') {
        Matrix(dim(rows)?, dim(cols)?)
    } else {
        Vector(if s.is_empty() { 1 } else { dim(s)? })
    })
}

#[derive(Default)]
pub(super) struct Types<'a> {
    fields: HashMap<&'a str, HashMap<&'a str, Ty<'a>>>,
    globals: HashMap<&'a str, Ty<'a>>,
    functions: HashMap<&'a str, Vec<(Shape<'a>, Vec<Shape<'a>>)>>,
}

impl<'a> Types<'a> {
    fn shape(&self, t: &'a str) -> Shape<'a> {
        numeric(t).unwrap_or_else(|| {
            if self.fields.contains_key(t) {
                Record(t)
            } else {
                Unknown
            }
        })
    }
    fn ty(&self, name: &'a str, mut tail: Tokens) -> Ty<'a> {
        let mut arrays = 0;
        while tail.first() == Some(&"[") {
            let Some(at) = tail.iter().position(|s| *s == "]") else {
                break;
            };
            arrays += 1;
            tail = &tail[at + 1..];
        }
        Ty {
            shape: self.shape(name),
            arrays,
        }
    }
    pub(super) fn declare(&mut self, decl: Tokens<'a>) {
        let [ty, name, tail @ ..] = decl else { return };
        match (*ty, tail.first().copied()) {
            ("struct", Some("{")) => {
                let mut fields = HashMap::new();
                for field in tail[1..].split(|t| *t == ";") {
                    let left = field.split(|t| *t == ":").next().unwrap_or_default();
                    if let Some(i) = left.iter().position(|s| self.shape(s) != Unknown) {
                        for member in arguments(&left[i + 1..]) {
                            if let [name, rest @ ..] = member {
                                fields.insert(*name, self.ty(left[i], rest));
                            }
                        }
                    }
                }
                self.fields.insert(name, fields);
            }
            (_, Some("(")) => {
                if let Ok(params) = inside(tail, "(", ")") {
                    let args = arguments(params)
                        .into_iter()
                        .map(|p| {
                            if p.iter().any(|t| matches!(*t, "out" | "inout" | "[")) {
                                return Unknown;
                            }
                            p.iter()
                                .map(|t| self.shape(t))
                                .find(|t| *t != Unknown)
                                .unwrap_or_default()
                        })
                        .collect();
                    let ret = self.shape(ty);
                    self.functions.entry(name).or_default().push((ret, args));
                }
            }
            _ => {
                self.globals.insert(name, self.ty(ty, tail));
                if self.shape(ty) != Unknown && !tail.contains(&"<") {
                    for part in arguments(&decl[1..]).into_iter().skip(1) {
                        if let [member, rest @ ..] = part
                            && is_name(member)
                        {
                            self.globals.insert(member, self.ty(ty, rest));
                        }
                    }
                }
            }
        }
    }

    fn member(&self, ty: Ty<'a>, name: &str) -> Ty<'a> {
        match ty.shape() {
            Record(t) => self
                .fields
                .get(t)
                .and_then(|f| f.get(name))
                .copied()
                .unwrap_or_default(),
            Vector(_)
                if !name.is_empty()
                    && name.len() <= 4
                    && name.bytes().all(|c| b"xyzwrgba".contains(&c)) =>
            {
                Ty::scalar(Vector(name.len()))
            }
            Matrix(_, _) if name.starts_with('_') && name.matches('_').count() <= 4 => {
                Ty::scalar(Vector(name.matches('_').count()))
            }
            _ => Ty::default(),
        }
    }

    pub(super) fn function(&self, f: Tokens<'a>) -> Cow<'a, [&'a str]> {
        let Some(open) = f.iter().position(|t| *t == "{") else {
            return Cow::Borrowed(f);
        };
        let mut locals = Vec::new();
        let mut scopes = Vec::new();
        let mut line = Vec::new();
        let mut groups = Vec::new();
        let mut declaration = None;
        let mut lower = Lower {
            types: self,
            result: self.shape(f[0]),
            edits: vec![],
            substitutions: HashMap::new(),
        };
        for (i, &word) in f.iter().enumerate().skip(3) {
            let prev = f[i - 1];
            // Commas in a call or a function's parameter list don't start
            // another declarator of the preceding type.
            if is_name(word) {
                if self.shape(prev) != Unknown {
                    locals.push((word, self.ty(prev, &f[i + 1..])));
                    if i > open && groups.is_empty() {
                        declaration = Some(prev);
                    }
                } else if prev == ","
                    && groups.is_empty()
                    && let Some(ty) = declaration
                {
                    locals.push((word, self.ty(ty, &f[i + 1..])));
                }
            }
            if i < open {
                continue;
            }
            match word {
                "{" | "}" if groups.is_empty() => {
                    declaration = None;
                    if word == "{" {
                        scopes.push(locals.len());
                    } else {
                        locals.truncate(scopes.pop().unwrap_or_default());
                    }
                    line.clear();
                }
                "(" | "[" => {
                    groups.push((i, std::mem::take(&mut line)));
                }
                ")" | "]" => {
                    let Some((left, outer)) = groups.pop() else {
                        return Cow::Borrowed(f);
                    };
                    let inner = std::mem::replace(&mut line, outer);
                    if word == "]" {
                        lower.expr(&inner);
                        if let Some(last) = line.last_mut() {
                            last.ty = last.ty.index();
                            last.end = i + 1;
                        }
                        continue;
                    }
                    if line.last().is_some_and(|s| s.text == "for") {
                        lower.repeat(f, &inner);
                    }
                    let single_type = if i == left + 2 {
                        self.shape(f[left + 1])
                    } else {
                        Unknown
                    };
                    let mut args = vec![];
                    for param in inner.split(|s| matches!(s.text, "," | ";")) {
                        if !param.is_empty() {
                            args.push(lower.expr(param));
                        }
                    }
                    let callable = line.last().is_some_and(|s| {
                        is_name(s.text)
                            && !matches!(
                                s.text,
                                "if" | "for" | "while" | "switch" | "return" | "else" | "case"
                            )
                    });
                    if callable {
                        let ident = line.pop().unwrap();
                        let shape = lower.call(ident.text, &args);
                        // The legacy four-argument overload uses explicit gradients.
                        if args.len() == 4 && !self.functions.contains_key(ident.text) {
                            let grad = match ident.text {
                                "tex2D" => Some("tex2Dgrad"),
                                "tex3D" => Some("tex3Dgrad"),
                                "texCUBE" => Some("texCUBEgrad"),
                                _ => None,
                            };
                            if let Some(name) = grad {
                                lower.substitutions.insert(ident.start, vec![name]);
                            }
                        }
                        // Slang's vector-by-scalar mul overload has no WGSL
                        // target. Parenthesize both operands exactly once.
                        if ident.text == "mul"
                            && args.len() == 2
                            && !self.functions.contains_key("mul")
                            && matches!(
                                (args[0].ty.shape(), args[1].ty.shape()),
                                (Vector(1), Vector(_) | Matrix(..))
                                    | (Vector(_) | Matrix(..), Vector(1))
                            )
                            && let Some(comma) = inner.iter().find(|s| s.text == ",")
                        {
                            lower.substitutions.insert(ident.start, vec!["("]);
                            lower.substitutions.insert(comma.start, vec![")", "*", "("]);
                            lower.substitutions.insert(i, vec![")", ")"]);
                        }
                        if matches!(ident.text, "length" | "saturate")
                            && f[left + 1..i].iter().any(|s| {
                                matches!(*s, "<" | ">" | "<=" | ">=" | "==" | "!=" | "&&" | "||")
                            })
                            && args.len() == 1
                            && let Vector(n) = args[0].ty.shape()
                        {
                            let t = ["float", "float2", "float3", "float4"][n - 1];
                            lower.substitutions.insert(left, vec!["(", t, "("]);
                            lower.substitutions.insert(i, vec![")", ")"]);
                        }
                        if let Matrix(rows, cols) = shape
                            && ident.text.starts_with("float")
                            && args.len() > rows
                            && args.len() < rows * cols
                        {
                            lower.matrix_rows(&args, rows, cols);
                        }
                        line.push(Part::value(ident.start, i + 1, shape));
                    } else if single_type != Unknown {
                        let mut cast = Part::value(left, i + 1, single_type);
                        cast.text = "(cast)";
                        line.push(cast);
                    } else {
                        let result = args.last().map(|s| s.ty.shape()).unwrap_or_default();
                        line.push(Part::value(left, i + 1, result));
                    }
                }
                ";" | "," if groups.is_empty() => {
                    if word == ";" {
                        declaration = None;
                    }
                    lower.expr(&line);
                    line.clear()
                }
                _ if line.last().is_some_and(|s| s.text == ".")
                    && is_name(word)
                    && line.len() >= 2 =>
                {
                    line.pop();
                    let base = line.last_mut().unwrap();
                    base.ty = self.member(base.ty, word);
                    base.end = i + 1;
                    base.text = "";
                }
                _ => {
                    let ty = if matches!(word, "true" | "false")
                        || word.starts_with(|c: char| c.is_ascii_digit())
                        || word.starts_with('.') && word.len() > 1
                    {
                        Ty::scalar(Vector(1))
                    } else {
                        locals
                            .iter()
                            .rev()
                            .find(|(n, _)| *n == word)
                            .map(|(_, ty)| *ty)
                            .or_else(|| self.globals.get(word).copied())
                            .unwrap_or_default()
                    };
                    line.push(Part {
                        start: i,
                        end: i + 1,
                        text: word,
                        ty,
                    });
                }
            }
        }
        lower.emit(f)
    }
}

fn is_name(s: &str) -> bool {
    s.starts_with(|c: char| c == '_' || c.is_ascii_alphabetic())
}

#[derive(Clone, Copy, Default)]
struct Part<'a> {
    start: usize,
    end: usize,
    text: &'a str,
    ty: Ty<'a>,
}

impl<'a> Part<'a> {
    fn value(start: usize, end: usize, shape: Shape<'a>) -> Self {
        Self {
            start,
            end,
            ty: Ty::scalar(shape),
            text: "",
        }
    }
}

struct Lower<'a, 'b> {
    types: &'b Types<'a>,
    result: Shape<'a>,
    edits: Vec<(usize, usize, usize)>,
    substitutions: HashMap<usize, Vec<&'static str>>,
}
fn priority(op: &str) -> usize {
    match op {
        "=" | "+=" | "-=" | "*=" | "/=" | "%=" => 1,
        "?" | ":" | "?:" => 2,
        "||" => 3,
        "&&" => 4,
        "|" => 5,
        "^" => 6,
        "&" => 7,
        "==" | "!=" => 8,
        "<" | ">" | "<=" | ">=" => 9,
        "<<" | ">>" => 10,
        "+" | "-" => 11,
        "*" | "/" | "%" => 12,
        _ => 0,
    }
}

impl<'a> Lower<'a, '_> {
    // D3DX9 emits rep i# (i#.x = 255) for a data-dependent exit, e.g.
    // i < N || !found. Unrolling a constant trip count can legally exceed
    // that range, so don't change ordinary counted loops. MME Script loops
    // are separate and never pass through this HLSL transformation.
    fn repeat(&mut self, f: Tokens, inner: &[Part<'a>]) {
        let mut separators = inner.iter().filter(|s| s.text == ";").map(|s| s.start);
        let (Some(init), Some(cond)) = (separators.next(), separators.next()) else {
            return;
        };
        let predicate = &f[init + 1..cond];
        let open = inner.first().map(|p| p.start).unwrap_or(init);
        let counter = f.get(open..init).unwrap_or_default();
        let has_index = matches!(counter, ["int" | "uint", _, "=", ..]);
        if !counter.is_empty() && !has_index {
            return;
        }
        // Only an unbounded predicate or one whose continuation can ignore
        // the induction variable needs the SM3 repeat instruction here.
        if !predicate.is_empty()
            && !predicate.contains(&"||")
            && (has_index && predicate.contains(&counter[1])
                || predicate.iter().all(|t| !is_name(t)) && predicate != ["1"])
        {
            return;
        }
        let name = "mmeLegacyRepeat";
        if f.contains(&name) {
            return;
        }
        let mut test = if has_index { vec![","] } else { vec!["int"] };
        test.extend([name, "=", "0", ";", name, "++", "<", "255"]);
        if !predicate.is_empty() {
            test.extend(["&&", "("]);
            self.substitutions.insert(cond, vec![")", ";"]);
        }
        self.substitutions.insert(init, test);
    }

    // The HLSL matrix constructor also accepts mixed scalar/vector rows.
    // Emit aligned rows without duplicating function calls or side effects.
    fn matrix_rows(&mut self, args: &[Part<'a>], rows: usize, cols: usize) {
        let (mut count, mut start) = (0, 0);
        let mut wrapped = Vec::new();
        for (i, arg) in args.iter().enumerate() {
            let Vector(width) = arg.ty.shape() else {
                return;
            };
            count += width;
            if count > cols {
                return;
            }
            if count == cols {
                wrapped.push((args[start].start, arg.end, 20 + cols));
                start = i + 1;
                count = 0;
            }
        }
        if count == 0 && wrapped.len() == rows {
            self.edits.extend(wrapped);
        }
    }
    fn convert(&mut self, p: Part<'a>, dst: Shape<'a>) {
        if let (Vector(a), Vector(b)) = (p.ty.shape(), dst)
            && a > b
            && p.start < p.end
        {
            self.edits.push((p.start, p.end, b));
        }
        if let (Matrix(a, b), Matrix(m, n)) = (p.ty.shape(), dst)
            && a >= m
            && b >= n
            && (a, b) != (m, n)
            && p.start < p.end
        {
            self.edits.push((p.start, p.end, m * 4 + n));
        }
    }

    // Scalar promotion is implicit in both compilers. Non-scalar vector
    // operands are truncated to the smallest participating width in FXC.
    fn common(&mut self, args: &[Part<'a>]) -> Shape<'a> {
        let mut target = Vector(1);
        for p in args {
            target = match (target, p.ty.shape()) {
                (a, b) if a == b => a,
                (Vector(1), b) => b,
                (a, Vector(1)) => a,
                (Vector(a), Vector(b)) => Vector(a.min(b)),
                _ => return Unknown,
            };
        }
        if target != Vector(1) {
            for &p in args {
                self.convert(p, target);
            }
        }
        target
    }

    fn call(&mut self, name: &'a str, args: &[Part<'a>]) -> Shape<'a> {
        let dest = self.types.shape(name);
        if dest != Unknown {
            return dest;
        }
        if let Some(funcs) = self.types.functions.get(name) {
            let mut matching = funcs.iter().filter(|(_, p)| p.len() == args.len());
            let Some((ret, params)) = matching.next() else {
                return Unknown;
            };
            if matching.next().is_none() {
                for (&arg, &param) in args.iter().zip(params) {
                    self.convert(arg, param);
                }
            } else if funcs.iter().any(|(r, p)| p.len() == args.len() && r != ret) {
                return Unknown;
            }
            return *ret;
        }
        let first = args.first().map(|s| s.ty.shape()).unwrap_or_default();
        match name {
            "tex2D" | "tex1D" | "tex3D" | "texCUBE" | "tex2Dlod" | "tex1Dlod" | "tex3Dlod"
            | "texCUBElod" | "tex2Dbias" | "tex2Dgrad" | "tex2Dproj" | "texCUBEbias"
            | "tex3Dbias" | "tex3Dgrad" | "texCUBEgrad" | "tex3Dproj" | "texCUBEproj" => {
                let width = match name {
                    "tex1D" => 1,
                    "tex2D" | "tex2Dgrad" => 2,
                    "tex3D" | "texCUBE" | "tex3Dgrad" | "texCUBEgrad" => 3,
                    _ => 4,
                };
                // tex2D(s, uv, ddx, ddy) and tex2Dgrad have the same spatial
                // width for all three operands. LOD/projection retain w.
                for &operand in args.iter().skip(1) {
                    self.convert(operand, Vector(width));
                }
                Vector(4)
            }
            "mul" if args.len() == 2 => {
                let (a, b) = (args[0], args[1]);
                match (a.ty.shape(), b.ty.shape()) {
                    (Vector(1), r) | (r, Vector(1)) => r,
                    (Vector(n), Matrix(m, k)) => {
                        self.convert(a, Vector(m));
                        self.convert(b, Matrix(n, k));
                        Vector(k)
                    }
                    (Matrix(m, k), Vector(n)) => {
                        self.convert(b, Vector(k));
                        self.convert(a, Matrix(m, n));
                        Vector(m)
                    }
                    (Matrix(m, k), Matrix(n, l)) => {
                        self.convert(a, Matrix(m, n));
                        self.convert(b, Matrix(k, l));
                        Matrix(m, l)
                    }
                    (Vector(_), Vector(_)) => {
                        self.common(args);
                        Vector(1)
                    }
                    _ => Unknown,
                }
            }
            "transpose" => {
                if let Matrix(m, n) = first {
                    Matrix(n, m)
                } else {
                    Unknown
                }
            }
            "dot" | "distance" => {
                self.common(args);
                Vector(1)
            }
            "length" | "determinant" | "any" | "all" | "noise" => Vector(1),
            "cross" => {
                for &arg in args {
                    self.convert(arg, Vector(3));
                }
                Vector(3)
            }
            "refract" if args.len() == 3 => {
                self.convert(args[2], Vector(1));
                self.common(&args[..2])
            }
            "normalize" | "saturate" | "frac" | "floor" | "ceil" | "round" | "sign" | "abs"
            | "sin" | "cos" | "tan" | "asin" | "acos" | "atan" | "sqrt" | "rsqrt" | "exp"
            | "exp2" | "log" | "log2" | "log10" | "radians" | "degrees" | "ddx" | "ddy"
            | "fwidth" | "trunc" | "rcp" => first,
            "lerp" | "smoothstep" | "step" | "min" | "max" | "clamp" | "pow" | "atan2" | "fmod"
            | "reflect" | "faceforward" | "mad" => self.common(args),
            _ => Unknown,
        }
    }

    fn reduce(&mut self, stack: &mut Vec<Part<'a>>, op: &str) {
        let (Some(rhs), Some(lhs)) = (stack.pop(), stack.pop()) else {
            return;
        };
        if op == "?:" {
            let Some(condition) = stack.pop() else { return };
            let shape = self.common(&[lhs, rhs]);
            stack.push(Part::value(condition.start, rhs.end, shape));
            return;
        }
        let shape = match priority(op) {
            1 => {
                self.convert(rhs, lhs.ty.shape());
                lhs.ty.shape()
            }
            2 if op == "?" => rhs.ty.shape(),
            _ => self.common(&[lhs, rhs]),
        };
        stack.push(Part::value(lhs.start, rhs.end, shape));
    }

    // Parentheses and indexing have been reduced to a single part before
    // visiting the parent. Use explicit operand/operator stacks so generated
    // expressions do not consume the Rust call stack.
    fn expr(&mut self, line: &[Part<'a>]) -> Part<'a> {
        let mut values = Vec::<Part<'a>>::new();
        let mut ops = Vec::<&str>::new();
        let mut unary = Vec::<Part<'a>>::new();
        let mut needs_value = true;
        let mut returning = false;
        for &part in line {
            let symbol = part.text;
            if symbol == "return" {
                returning = true;
                values.clear();
                ops.clear();
                unary.clear();
                needs_value = true;
                continue;
            }
            if symbol == "(cast)"
                || matches!(symbol, "!" | "~" | "++" | "--" | "-" | "+") && needs_value
            {
                unary.push(part);
                continue;
            }
            let level = priority(symbol);
            if level != 0 && !needs_value {
                if symbol == ":" && ops.contains(&"?") {
                    // Close the true branch before binding the false branch.
                    // In a ? b ? c : d : e the inner arms must not be
                    // combined with e, or with the condition b.
                    while let Some(op) = ops.pop() {
                        if op == "?" {
                            break;
                        }
                        self.reduce(&mut values, op);
                    }
                    ops.push("?:");
                    needs_value = true;
                    continue;
                }
                while let Some(&top) = ops.last() {
                    if priority(top) < level || (level <= 2 && priority(top) == level) {
                        break;
                    }
                    ops.pop();
                    self.reduce(&mut values, top);
                }
                ops.push(symbol);
                needs_value = true;
                continue;
            }
            if !needs_value {
                if matches!(symbol, "++" | "--") {
                    continue;
                }
                // Declarations and control-flow prefixes do not participate
                // in the numeric expression that follows.
                values.clear();
                ops.clear();
            }
            let mut value = part;
            while let Some(prefix) = unary.pop() {
                if prefix.text == "(cast)" {
                    self.convert(value, prefix.ty.shape());
                    value.ty = prefix.ty;
                }
                value.start = prefix.start;
            }
            values.push(value);
            needs_value = false;
        }
        while let Some(op) = ops.pop() {
            self.reduce(&mut values, op);
        }
        let result = values.pop().unwrap_or_default();
        if returning {
            self.convert(result, self.result)
        }
        result
    }

    fn emit(mut self, src: Tokens<'a>) -> Cow<'a, [&'a str]> {
        if self.edits.is_empty() && self.substitutions.is_empty() {
            return Cow::Borrowed(src);
        }
        const MATRIX: [&str; 16] = [
            "float1x1", "float1x2", "float1x3", "float1x4", "float2x1", "float2x2", "float2x3",
            "float2x4", "float3x1", "float3x2", "float3x3", "float3x4", "float4x1", "float4x2",
            "float4x3", "float4x4",
        ];
        self.edits
            .sort_unstable_by_key(|&(start, end, n)| (start, std::cmp::Reverse(end), n));
        self.edits.dedup();
        let mut edits = self.edits.into_iter().peekable();
        let mut closings = Vec::<(usize, usize)>::new();
        let mut out = Vec::new();
        for (i, &s) in src.iter().enumerate() {
            while edits.peek().is_some_and(|e| e.0 == i) {
                let (_, end, n) = edits.next().unwrap();
                out.push("(");
                if n > 20 {
                    out.extend([["float", "float2", "float3", "float4"][n - 21], "("]);
                } else if n > 4 {
                    out.extend(["(", MATRIX[n - 5], ")", "("]);
                }
                closings.push((end, n));
            }
            if let Some(replacement) = self.substitutions.get(&i) {
                out.extend_from_slice(replacement);
            } else {
                out.push(s);
            }
            while closings.last().is_some_and(|e| e.0 == i + 1) {
                let (_, n) = closings.pop().unwrap();
                if n > 4 {
                    out.extend([")", ")"]);
                } else {
                    out.extend([")", ".", &"xyzw"[..n]]);
                }
            }
        }
        Cow::Owned(out)
    }
}

#[cfg(test)]
mod tests {
    use super::{super::lex, Types};

    #[test]
    fn grouped_declarations_nested_branches_and_gradients() {
        let mut types = Types::default();
        let fields = lex("struct Data { float3 norm , value ; } ;");
        types.declare(&fields);
        let globals = lex("float4 base , colors [ 2 ] ;");
        types.declare(&globals);
        let input = lex(
            "float2 test ( Data a , bool b , bool c ) { float2 one , two = colors [ 0 ] ; float4 uv , dx , dy ; two += tex2Dgrad ( s , uv , dx , dy ) ; return b ? c ? base : a . value : two ; }",
        );
        let body = types.function(&input).concat();
        assert!(body.contains("two=(colors[0]).xy;"), "{body}");
        assert!(
            body.contains("two+=(tex2Dgrad(s,(uv).xy,(dx).xy,(dy).xy)).xy;"),
            "{body}"
        );
        assert!(
            body.contains("returnb?(c?(base).xyz:a.value).xy:two;"),
            "{body}"
        );
        let legacy = lex("float4 read ( float4 uv ) { return tex2D ( s , uv , uv , uv ) ; }");
        assert!(types
            .function(&legacy)
            .concat()
            .contains("tex2Dgrad(s,(uv).xy,(uv).xy,(uv).xy)"));
    }

    #[test]
    fn sm3_repeat_guards_data_dependent_exit_not_constant_unroll() {
        let types = Types::default();
        // lex receives whitespace-separated tokens from the FX preprocessor.
        let unbounded = lex(
            "void draw ( ) { int end = 0 ; for ( int i = 1 ; i < 50 || ! end ; i ++ ) { if ( i == 50 ) end = 1 ; } }",
        );
        let body = types.function(&unbounded).concat();
        assert!(
            body.contains("for(inti=1,mmeLegacyRepeat=0;mmeLegacyRepeat++<255&&(i<50||!end);i++)"),
            "{body}"
        );
        let fixed = lex("void draw ( ) { for ( int i = 0 ; i < 330 ; i ++ ) { value += 1 ; } }");
        assert_eq!(&*types.function(&fixed), fixed.as_slice());
    }
}
