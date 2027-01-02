//! D3D9 coverage and depth precision at the compiled stage interfaces.
//! A single epilogue covers early returns, alpha tests and every color target.
use anyhow::{Context, Result, ensure};
#[path = "varyings.rs"]
mod varyings;
use wgpu::naga::{
    self, Binding, BuiltIn, Expression as E, FunctionResult, Literal, Scalar, Span, Statement as S,
    StructMember, Type, TypeInner,
};

pub(super) fn shader(
    mut code: String,
    pass: &super::effect::Pass,
    samples: u32,
    targets: &[Option<wgpu::ColorTargetState>],
    rounding: Option<&str>,
    varying_limit: u32,
) -> Result<wgpu::ShaderSource<'static>> {
    let active = u32::MAX >> (32 - samples);
    let bits = pass.sample_mask & active;
    let masked = samples > 1 && bits != active;
    let separate = cfg!(target_os = "macos") && pass.mesh && samples > 1;
    // Single-sample D3D9 color writes round half steps toward the lower
    // byte. MSAA stores each covered sample before the linear resolve.
    // Never round a blend source or a floating-point map.
    let mut rgb8 = 0u32;
    if samples == 1 || pass.mesh {
        for (i, t) in targets.iter().enumerate() {
            if let Some(t) = t
                && t.blend.is_none()
                && matches!(
                    t.format,
                    wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Rgba8Unorm
                )
            {
                rgb8 |= 1 << i;
            }
        }
    }
    let arrays = code.lines().any(|l| l.contains("@location(") && l.contains("array<"));
    if !separate && !masked && rounding.is_none() && rgb8 == 0 && !arrays {
        return Ok(wgpu::ShaderSource::Wgsl(code.into()));
    }
    // Keep format-specific arithmetic in a separate function. Calling the
    // original entry point also preserves discard and explicit oDepth writes.
    let mut helper = "mmeStoreDepth".to_owned();
    if let Some(body) = rounding {
        while code.contains(&helper) {
            helper.push('Z');
        }
        code.push_str(&format!(
            "\nfn {helper}(v:f32)->f32 {{ let z=clamp(v,0.0,1.0); {body} }}\n"
        ));
    }
    let mut module = naga::front::wgsl::parse_str(&code)
        .map_err(|e| anyhow::anyhow!("{}", e.emit_to_string(&code)))?;
    if arrays {
        varyings::adapt(&mut module, varying_limit)?;
    }
    let quantize = if rounding.is_some() {
        Some(
            module
                .functions
                .iter()
                .find(|(_, f)| f.name.as_deref() == Some(helper.as_str()))
                .context("深度の変換式が見つかりません")?
                .0,
        )
    } else {
        None
    };
    let fragment = module
        .entry_points
        .iter()
        .position(|ep| ep.stage == naga::ShaderStage::Fragment && ep.name == pass.ps)
        .context("ピクセルシェーダーが見つかりません")?;
    let mut coverage = masked.then_some(Coverage::Fixed(bits));
    if separate && let Some((vertex, binding)) = flat_channel(&module) {
        epilogue(
            &mut module,
            vertex,
            Some(Coverage::Send(bits, binding.clone())),
            None,
            0,
            false,
        )?;
        coverage = Some(Coverage::Receive(binding));
    }
    if coverage.is_some() || quantize.is_some() || rgb8 != 0 {
        epilogue(&mut module, fragment, coverage, quantize, rgb8, samples == 1)?;
    }
    Ok(wgpu::ShaderSource::Naga(std::borrow::Cow::Owned(module)))
}

enum Coverage {
    Fixed(u32),
    Send(u32, Binding),
    Receive(Binding),
}

// On Metal, adjacent indexed triangles under MSAA can share interpolated
// values at a pixel. Carry the actual D3D9 sample mask as a flat varying
// to keep the two interpolation planes separate without changing _INDEX.
fn flat_channel(module: &naga::Module) -> Option<(usize, Binding)> {
    let vertex = module
        .entry_points
        .iter()
        .position(|ep| ep.stage == naga::ShaderStage::Vertex)?;
    let result = module.entry_points[vertex].function.result.as_ref()?;
    let TypeInner::Struct { members, .. } = &module.types[result.ty].inner else {
        return None;
    };
    let last = members
        .iter()
        .filter_map(|m| match m.binding {
            Some(Binding::Location { location, .. }) => Some(location),
            _ => None,
        })
        .max()?;
    Some((
        vertex,
        Binding::Location {
            location: last.checked_add(1)?,
            second_blend_source: false,
            interpolation: Some(naga::Interpolation::Flat),
            sampling: None,
        },
    ))
}

fn epilogue(
    module: &mut naga::Module,
    index: usize,
    mask: Option<Coverage>,
    quantize: Option<naga::Handle<naga::Function>>,
    rgb8: u32,
    half_down: bool,
) -> Result<()> {
    let ep = &mut module.entry_points[index];
    let mut original = std::mem::take(&mut ep.function);
    let f = &mut ep.function;
    f.name = original.name.clone();
    f.arguments.clone_from(&original.arguments);
    let nargs = f.arguments.len();
    for arg in &mut original.arguments {
        arg.binding = None;
    }
    let result = original
        .result
        .as_mut()
        .context("シェーダーの出力を確認してください")?;
    let single = result.binding.is_some();
    let (mut members, mut offset) = if single {
        (
            vec![StructMember {
                name: None,
                ty: result.ty,
                binding: result.binding.take(),
                offset: 0,
            }],
            16,
        )
    } else if let TypeInner::Struct { members, span } = &module.types[result.ty].inner {
        (members.clone(), *span)
    } else {
        anyhow::bail!("シェーダーの出力形式を確認してください")
    };
    let loc = Span::UNDEFINED;
    let count = members.len();
    let depth_binding = Some(Binding::BuiltIn(BuiltIn::FragDepth));
    let written = members.iter().position(|m| m.binding == depth_binding);
    // If the FX leaves depth to the rasterizer, read the actual fragment
    // position. Slang can expose it as either an argument or a struct field.
    let position = if quantize.is_some() && written.is_none() {
        let is_pos = |binding: &Option<Binding>| {
            matches!(binding, Some(Binding::BuiltIn(BuiltIn::Position { .. })))
        };
        let existing = f.arguments.iter().enumerate().find_map(|(i, a)| {
            if is_pos(&a.binding) {
                return Some((i, None));
            }
            if let TypeInner::Struct { members, .. } = &module.types[a.ty].inner {
                return members
                    .iter()
                    .position(|m| is_pos(&m.binding))
                    .map(|j| (i, Some(j as u32)));
            }
            None
        });
        let pos = existing.unwrap_or_else(|| {
            let ty = module.types.insert(
                Type {
                    name: None,
                    inner: TypeInner::Vector {
                        size: naga::VectorSize::Quad,
                        scalar: Scalar::F32,
                    },
                },
                loc,
            );
            f.arguments.push(naga::FunctionArgument {
                name: None,
                ty,
                binding: Some(Binding::BuiltIn(BuiltIn::Position { invariant: false })),
            });
            (nargs, None)
        });
        let ty = module.types.insert(
            Type {
                name: None,
                inner: TypeInner::Scalar(Scalar::F32),
            },
            loc,
        );
        members.push(StructMember {
            name: None,
            ty,
            binding: depth_binding,
            offset,
        });
        offset += 4;
        Some(pos)
    } else {
        None
    };
    // Metal has no fixed-function sample-mask property on the descriptor.
    let args = (0..f.arguments.len())
        .map(|i| f.expressions.append(E::FunctionArgument(i as u32), loc))
        .collect::<Vec<_>>();
    let coverage = if let Some(mode) = mask {
        let binding = Some(match &mode {
            Coverage::Send(_, binding) => binding.clone(),
            _ => Binding::BuiltIn(BuiltIn::SampleMask),
        });
        ensure!(
            !members.iter().any(|m| m.binding == binding),
            "サンプルマスクが二重に指定されています"
        );
        let ty = module.types.insert(
            Type {
                name: None,
                inner: TypeInner::Scalar(Scalar::U32),
            },
            loc,
        );
        members.push(StructMember {
            name: None,
            ty,
            binding,
            offset,
        });
        offset += 4;
        let value = match mode {
            Coverage::Fixed(bits) | Coverage::Send(bits, _) => E::Literal(Literal::U32(bits)),
            Coverage::Receive(input) => {
                let i = f.arguments.len() as u32;
                f.arguments.push(naga::FunctionArgument {
                    name: None,
                    ty,
                    binding: Some(input),
                });
                E::FunctionArgument(i)
            }
        };
        Some(f.expressions.append(value, loc))
    } else {
        None
    };
    let ty = module.types.insert(
        Type {
            name: None,
            inner: TypeInner::Struct {
                members,
                span: offset.next_multiple_of(16),
            },
        },
        loc,
    );
    f.result = Some(FunctionResult { ty, binding: None });
    let function = module.functions.append(original, loc);
    let out = f.expressions.append(E::CallResult(function), loc);
    f.body.push(
        S::Call {
            function,
            arguments: args[..nargs].to_vec(),
            result: Some(out),
        },
        loc,
    );
    // Literals are in scope immediately and must stay outside Emit ranges.
    let scale = (rgb8 != 0)
        .then(|| [255.0, 0.5].map(|v| f.expressions.append(E::Literal(Literal::F32(v)), loc)));
    let mut start = f.expressions.len();
    let mut components = Vec::with_capacity(count + 2);
    if single {
        components.push(out);
    } else {
        for index in 0..count as u32 {
            components.push(
                f.expressions
                    .append(E::AccessIndex { base: out, index }, loc),
            );
        }
    }
    if let Some(q) = quantize {
        let input = if let Some((i, member)) = position {
            let mut base = args[i];
            if let Some(index) = member {
                base = f.expressions.append(E::AccessIndex { base, index }, loc);
            }
            f.expressions.append(E::AccessIndex { base, index: 2 }, loc)
        } else {
            components[written.context("深度の出力先がありません")?]
        };
        if start < f.expressions.len() {
            f.body.push(S::Emit(f.expressions.range_from(start)), loc);
        }
        let d = f.expressions.append(E::CallResult(q), loc);
        f.body.push(
            S::Call {
                function: q,
                arguments: vec![input],
                result: Some(d),
            },
            loc,
        );
        if let Some(i) = written {
            components[i] = d;
        } else {
            components.push(d);
        }
        start = f.expressions.len();
    }
    if let Some(scale) = scale
        && let TypeInner::Struct { members, .. } = &module.types[ty].inner
    {
        for (slot, m) in components.iter_mut().zip(members) {
            if let Some(Binding::Location { location, .. }) = m.binding
                && rgb8 & (1u32.checked_shl(location).unwrap_or(0)) != 0
            {
                let lanes = match module.types[m.ty].inner {
                    TypeInner::Scalar(Scalar::F32) => None,
                    TypeInner::Vector {
                        size,
                        scalar: Scalar::F32,
                    } => Some(size),
                    _ => continue,
                };
                *slot = round_rgb8(f, *slot, lanes, m.ty, scale, half_down);
            }
        }
    }
    if let Some(mask) = coverage {
        components.push(mask);
    }
    let value = f.expressions.append(E::Compose { ty, components }, loc);
    f.body.push(S::Emit(f.expressions.range_from(start)), loc);
    f.body.push(S::Return { value: Some(value) }, loc);
    Ok(())
}

// Do the conversion in f32. The fixed-function conversion can discard
// low bits before rounding or use ties-to-even. Keep alpha untouched.
fn round_rgb8(
    f: &mut naga::Function,
    input: naga::Handle<E>,
    lanes: Option<naga::VectorSize>,
    ty: naga::Handle<Type>,
    scale: [naga::Handle<E>; 2],
    half_down: bool,
) -> naga::Handle<E> {
    use naga::{BinaryOperator as Op, MathFunction as Math, SwizzleComponent as C, VectorSize};
    let mut emit = |expr| f.expressions.append(expr, Span::UNDEFINED);
    let math = |fun, arg| E::Math {
        fun,
        arg,
        arg1: None,
        arg2: None,
        arg3: None,
    };
    let [unit, half] = scale.map(|value| match lanes {
        Some(size) => emit(E::Splat { size, value }),
        None => value,
    });
    let mut v = emit(math(Math::Saturate, input));
    v = emit(E::Binary {
        op: Op::Multiply,
        left: v,
        right: unit,
    });
    v = emit(E::Binary {
        op: if half_down { Op::Subtract } else { Op::Add },
        left: v,
        right: half,
    });
    v = emit(math(if half_down { Math::Ceil } else { Math::Floor }, v));
    v = emit(E::Binary {
        op: Op::Divide,
        left: v,
        right: unit,
    });
    if lanes != Some(VectorSize::Quad) {
        return v;
    }
    let rgb = emit(E::Swizzle {
        size: VectorSize::Tri,
        vector: v,
        pattern: [C::X, C::Y, C::Z, C::W],
    });
    let alpha = emit(E::AccessIndex {
        base: input,
        index: 3,
    });
    emit(E::Compose {
        ty,
        components: vec![rgb, alpha],
    })
}
