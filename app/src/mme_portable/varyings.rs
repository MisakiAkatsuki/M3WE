//! SM3 packs array varyings into consecutive semantic slots. WGSL only
//! permits numeric scalars and vectors at a location. Adapt the interface
//! after linking: the original functions keep their arrays, dynamic indices
//! and early returns. Other entry points do not need a wrapper.
use anyhow::{Context, Result, ensure};
use wgpu::naga::{
    self, ArraySize, Binding, Expression as E, Function, Handle, Span, Statement as S, Type,
    TypeInner,
};

const SPAN: Span = Span::UNDEFINED;
type Value = Handle<E>;
type Field = Option<(Handle<Type>, u32)>;
struct Interface {
    original: Handle<Type>,
    flat: Handle<Type>,
    fields: Vec<Field>,
}

fn interface(module: &mut naga::Module, ty: Handle<Type>, limit: u32) -> Result<Option<Interface>> {
    let TypeInner::Struct { members, span } = &module.types[ty].inner else {
        return Ok(None);
    };
    let mut output = Vec::new();
    let mut fields = Vec::new();
    for m in members {
        if let Some(Binding::Location { location, .. }) = m.binding
            && let TypeInner::Array {
                base,
                size: ArraySize::Constant(n),
                stride,
            } = module.types[m.ty].inner
        {
            // Even one scalar per element must fit the actual device.
            ensure!(n.get() <= limit, "補間配列が GPU の上限を超えています");
            fields.push(Some((m.ty, n.get())));
            for i in 0..n.get() {
                let mut elem = m.clone();
                elem.name = None;
                elem.ty = base;
                // Naga cannot infer interpolation while the declared type
                // is an array. Infer it from the actual scalar/vector now.
                if let Some(binding) = &mut elem.binding {
                    binding.apply_default_interpolation(&module.types[base].inner);
                }
                elem.offset = i
                    .checked_mul(stride)
                    .and_then(|d| m.offset.checked_add(d))
                    .context("補間配列のオフセットが不正です")?;
                if let Some(Binding::Location { location: slot, .. }) = &mut elem.binding {
                    *slot = location
                        .checked_add(i)
                        .context("補間配列の位置が不正です")?;
                }
                output.push(elem);
            }
        } else {
            fields.push(None);
            output.push(m.clone());
        }
    }
    if fields.iter().all(Option::is_none) {
        return Ok(None);
    }
    let inner = TypeInner::Struct {
        members: output,
        span: *span,
    };
    let flat = module.types.insert(Type { name: None, inner }, SPAN);
    Ok(Some(Interface {
        original: ty,
        flat,
        fields,
    }))
}

fn at(f: &mut Function, base: Value, index: u32) -> Value {
    f.expressions.append(E::AccessIndex { base, index }, SPAN)
}
fn pack(f: &mut Function, ty: Handle<Type>, components: Vec<Value>) -> Value {
    f.expressions.append(E::Compose { ty, components }, SPAN)
}
fn emit(f: &mut Function, start: usize) {
    if start < f.expressions.len() {
        f.body.push(S::Emit(f.expressions.range_from(start)), SPAN);
    }
}
impl Interface {
    fn read(&self, f: &mut Function, input: Value) -> Value {
        let mut index = 0;
        let mut fields = Vec::new();
        for &array in &self.fields {
            if let Some((ty, count)) = array {
                let elements = (index..index + count).map(|i| at(f, input, i)).collect();
                fields.push(pack(f, ty, elements));
                index += count;
            } else {
                fields.push(at(f, input, index));
                index += 1;
            }
        }
        pack(f, self.original, fields)
    }
    fn write(&self, f: &mut Function, output: Value) -> Value {
        let mut fields = Vec::new();
        for (i, &array) in self.fields.iter().enumerate() {
            let arg = at(f, output, i as u32);
            if let Some((_, count)) = array {
                fields.extend((0..count).map(|j| at(f, arg, j)));
            } else {
                fields.push(arg);
            }
        }
        pack(f, self.flat, fields)
    }
}

pub(super) fn adapt(module: &mut naga::Module, limit: u32) -> Result<()> {
    for i in 0..module.entry_points.len() {
        let fun = &module.entry_points[i].function;
        let args: Vec<_> = fun.arguments.iter().map(|a| a.ty).collect();
        let result = fun.result.as_ref().map(|r| r.ty);
        let inputs = args
            .into_iter()
            .map(|ty| interface(module, ty, limit))
            .collect::<Result<Vec<_>>>()?;
        let output = result
            .map(|ty| interface(module, ty, limit))
            .transpose()?
            .flatten();
        if output.is_none() && inputs.iter().all(Option::is_none) {
            continue;
        }
        let f = &mut module.entry_points[i].function;
        let mut original = std::mem::take(f);
        f.name.clone_from(&original.name);
        f.arguments.clone_from(&original.arguments);
        f.result.clone_from(&original.result);
        for a in &mut original.arguments {
            a.binding = None;
        }
        if let Some(r) = original.result.as_mut() {
            r.binding = None;
        }
        let mut args: Vec<_> = (0..inputs.len() as u32)
            .map(|i| f.expressions.append(E::FunctionArgument(i), SPAN))
            .collect();
        let start = f.expressions.len();
        for (i, input) in inputs.into_iter().enumerate() {
            if let Some(input) = input {
                f.arguments[i].ty = input.flat;
                args[i] = input.read(f, args[i]);
            }
        }
        emit(f, start);
        let function = module.functions.append(original, SPAN);
        let mut value = result.map(|_| f.expressions.append(E::CallResult(function), SPAN));
        f.body.push(
            S::Call {
                function,
                arguments: args,
                result: value,
            },
            SPAN,
        );
        if let (Some(out), Some(r), Some(v)) = (output, &mut f.result, value) {
            r.ty = out.flat;
            let start = f.expressions.len();
            value = Some(out.write(f, v));
            emit(f, start);
        }
        f.body.push(S::Return { value }, SPAN);
    }
    Ok(())
}
