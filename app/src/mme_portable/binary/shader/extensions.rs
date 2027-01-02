//! Small, self-contained token streams. No effect files are required.
use super::super::{Bindings, Descriptor, Reader, preshader};
use super::translate;
use anyhow::Result;

const PS: u32 = 0xffff0300;
const VS: u32 = 0xfffe0300;
const FX: u32 = 0x46580200;
const END: u32 = 0xffff;
const MOV: u32 = 0x02000001;
const DCL: u32 = 0x0200001f;
const COLOR: u32 = 0x800f0800;
const R: u32 = 0x80e40000;
const DST: u32 = 0x800f0000;
const C: u32 = 0xa0e40000;
const CALL: u32 = 0x01000019;
const LABEL: u32 = 0x0100001e;
const L: u32 = 0xa0e41003;
const DEF: [u32; 6] = [0x05000051, 0xa00f0000, 0, 1f32.to_bits(), 0, 1f32.to_bits()];

fn bytes(w: &[u32]) -> Vec<u8> {
    w.iter().flat_map(|x| x.to_le_bytes()).collect()
}
fn chunk(dst: &mut Vec<u32>, tag: &[u8; 4], data: &[u32]) {
    dst.extend([
        ((data.len() as u32 + 1) << 16) | 0xfffe,
        u32::from_le_bytes(*tag),
    ]);
    dst.extend_from_slice(data);
}
fn pixel(body: &[u32]) -> Result<String> {
    let mut words = vec![PS];
    words.extend(DEF);
    words.extend_from_slice(body);
    words.push(END);
    translate(&bytes(&words), false, "frag", &Bindings::new())
}

fn record(model: u32, d: Descriptor, slot: u32, count: u32) -> Vec<u32> {
    vec![
        28,
        0,
        model,
        1,
        28,
        0,
        0,
        48,
        slot,
        count,
        52,
        0,
        u32::from_le_bytes(*b"abc\0"),
        (d.kind << 16) | d.class,
        (d.width.max(1) << 16) | d.rows,
        d.elements.max(1),
        0,
    ]
}
fn parameter() -> Descriptor<'static> {
    Descriptor {
        name: "abc",
        kind: 2,
        class: 0,
        width: 1,
        rows: 1,
        elements: 0,
        semantic: "",
        ty: "int",
    }
}

#[test]
fn sampler_registers_follow_the_fx_array_even_when_the_tail_is_trimmed() -> Result<()> {
    let d = Descriptor {
        kind: 12,
        class: 4,
        ty: "sampler2D",
        width: 0,
        elements: 3,
        ..parameter()
    };
    let bindings = Bindings::from([(d.name, d)]);
    let mut ps = vec![PS];
    chunk(&mut ps, b"CTAB", &record(PS, d, 0x30003, 2));
    ps.extend([DCL, 0x90000000, 0xa00f0804]);
    ps.extend(DEF);
    ps.extend([0x0300005f, COLOR, C, 0xa0e40804, END]);
    assert!(translate(&bytes(&ps), false, "frag", &bindings)?.contains("tex2Dlod(m3fx_abc_1,"));
    for count in [0, 4] {
        assert!(preshader::table(Reader(&bytes(&record(PS, d, 3, count))), PS, &bindings).is_err());
    }
    let tab = preshader::table(Reader(&bytes(&record(PS, d, 3, 1))), PS, &bindings)?;
    assert_eq!(tab.samplers[&0], ("m3fx_abc_0".into(), 12));
    Ok(())
}

fn selector(d: Descriptor, ops: &[u32]) -> Vec<u8> {
    let mut words = vec![FX];
    chunk(&mut words, b"CTAB", &record(FX, d, 2, d.elements.max(1)));
    chunk(&mut words, b"CLIT", &[2, 0, 0x3ff00000, 0, 0x40000000]);
    let mut code = ops.to_vec();
    code.extend([0xf0f0f0f0, 0x0f0f0f0f]);
    chunk(&mut words, b"FXLC", &code);
    words.push(END);
    bytes(&words)
}

#[test]
fn fx20_selector_reads_oc0_x_and_requires_complete_sections() -> Result<()> {
    let d = parameter();
    let vars = Bindings::from([(d.name, d)]);
    let mut ops = [1, 0x10000001, 1, 0, 2, 0, 0, 4, 0];
    let raw = selector(d, &ops);
    let (code, out) = preshader::expression(Reader(&raw), &vars)?;
    assert_eq!(code, "float m3fx_p0_0 = float(abc);\n");
    assert_eq!(out, "m3fx_p0_0");
    for n in 0..raw.len() {
        assert!(preshader::expression(Reader(&raw[..n]), &vars).is_err());
    }
    ops[8] = 1;
    assert!(preshader::expression(Reader(&selector(d, &ops)), &vars).is_err());
    Ok(())
}

#[test]
fn fx20_relative_inputs_and_dot_use_register_offsets_and_scalar_output() -> Result<()> {
    let d = Descriptor {
        elements: 3,
        ..parameter()
    };
    let vars = Bindings::from([(d.name, d)]);
    let raw = selector(
        d,
        &[
            2, 0x10000001, 1, 1, 1, 0, 2, 4, 0, 7, 0, 0xd0000002, 2, 0, 7, 0, 0, 1, 0, 0, 4, 0,
        ],
    );
    let (code, out) = preshader::expression(Reader(&raw), &vars)?;
    assert!(code.contains("m3fx_packed[4]"));
    assert!(code.contains("+ 1u) & 3u].x"));
    assert!(code.contains("(m3fx_p0_0 * 1.0) + (m3fx_p0_0 * 2.0)"));
    assert_eq!(out, "m3fx_p1_0");
    Ok(())
}

#[test]
fn labels_are_lowered_once_and_checked_at_every_call_site() -> Result<()> {
    let body = [
        MOV,
        DST,
        C,
        CALL,
        L,
        CALL,
        L,
        MOV,
        COLOR,
        R,
        28,
        LABEL,
        L,
        CALL,
        L + 1,
        28,
        LABEL,
        L + 1,
        0x03000002,
        DST,
        R,
        C,
        28,
    ];
    let text = pixel(&body)?;
    assert_eq!(text.matches("void frag_label3(").count(), 1);
    assert_eq!(text.matches("frag_label3(").count(), 3);
    assert!(text.contains("void frag_label4(inout float4 m3fx_r0, float4 m3fx_c0)"));
    assert!(pixel(&body[3..]).is_err());
    assert!(pixel(&body[..body.len() - 1]).is_err());
    for invalid in [
        &[CALL, L, MOV, COLOR, C][..],
        &[MOV, COLOR, C, 28, LABEL, L, CALL, L, 28],
        &[MOV, COLOR, C, 28, LABEL, L, 28, LABEL, L, 28],
        &[MOV, COLOR, C, 28, LABEL, L, 28, LABEL, L + 1, CALL, L, 28],
        &[MOV, COLOR, C, LABEL, L, 28],
    ] {
        assert!(pixel(invalid).is_err());
    }
    Ok(())
}

#[test]
fn late_loop_constants_and_inherited_al_reach_the_callee() -> Result<()> {
    // The definition after MOV belongs to the stage. The counter itself
    // is live only while the caller is inside its LOOP.
    let mut w = vec![VS, DCL, 0x80000000, 0xe00f0000];
    w.extend(DEF);
    w.extend([MOV, DST, C, 0x05000030, 0xf00f0000, 1, 0, 1, 0]);
    let begin = w.len();
    w.extend([
        0x0200001b,
        0xf0e40800,
        0xf0e40000,
        CALL,
        L,
        29,
        MOV,
        0xe00f0000,
        R,
        28,
        LABEL,
        L,
        0x03000001,
        DST,
        C | 0x2000,
        0xf0000800,
        28,
        END,
    ]);
    let lower = |v: &[u32]| translate(&bytes(v), true, "vert", &Bindings::new());
    let text = lower(&w)?;
    assert!(text.contains("int m3fx_outer_al"));
    assert!(text.contains("vert_label3(m3fx_r0, m3fx_al0, m3fx_constants);"));
    w.drain(begin..begin + 6);
    w.splice(begin..begin, [CALL, L]);
    assert!(lower(&w).is_err());
    Ok(())
}

#[test]
fn conditional_call_cannot_initialize_an_unwritten_temp() -> Result<()> {
    let mut p = vec![0x0200002f, 0xe00f0800, 1, MOV, DST, C];
    p.extend([
        0x0200001a, L, 0xe0e40800, MOV, COLOR, R, 28, LABEL, L, MOV, DST, C, 28,
    ]);
    let text = pixel(&p)?;
    assert!(text.contains("if (true) {\nfrag_label3("));
    p.drain(3..6);
    assert!(pixel(&p).is_err());
    Ok(())
}

fn predicated_shader() -> Result<String> {
    pixel(&[
        0x0301005e, 0xb00f1000, C, 0xa0000000, 0x13000001, DST, 0xb0e41000, C, 0x13000001, DST,
        0xbde41000, 0xa0550000, CALL, L, MOV, COLOR, R, 28, LABEL, L, 0x13000001, DST, 0xb0e41000,
        0x801b0000, 28,
    ])
}

#[test]
fn paired_predicates_cover_lanes_and_snapshot_swizzles_before_writes() -> Result<()> {
    let text = predicated_shader()?;
    assert!(text.contains("float4 m3fx_value = m3fx_r0.wzyx;"));
    assert!(text.contains("if (!m3fx_pred.w)"));
    assert!(
        pixel(&[
            0x0301005e, 0xb00f1000, C, C, 0x13000001, DST, 0xb0e41000, C, MOV, COLOR, R
        ])
        .is_err()
    );
    assert!(pixel(&[MOV, DST, C, 0x13000001, DST, 0xb0e41000, C, MOV, COLOR, R]).is_err());
    Ok(())
}

#[test]
fn pixel_position_facing_centroid_mrt_and_depth_are_distinct() -> Result<()> {
    let text = pixel(&[
        DCL,
        0x80000000,
        0x90031000,
        DCL,
        0x80000000,
        0x90011001,
        DCL,
        0x80000005,
        0x904f0000,
        MOV,
        COLOR,
        0x90e40000,
        MOV,
        COLOR + 1,
        0x90001001,
        MOV,
        0x900f0800,
        0x90001000,
    ])?;
    for pattern in [
        "SV_Position",
        "m3fx_pixel.xy - 0.5",
        "SV_IsFrontFace",
        "centroid float4",
        "float4 o1 : COLOR1;",
        "float o4 : DEPTH;",
    ] {
        assert!(text.contains(pattern), "{pattern}");
    }
    assert!(pixel(&[MOV, COLOR, C, MOV, COLOR + 4, C]).is_err());
    assert!(pixel(&[MOV, COLOR, 0x90001001]).is_err());
    Ok(())
}

#[test]
fn relative_outputs_cover_exactly_the_loop_sequence() -> Result<()> {
    let mut p = vec![
        VS, DCL, 0x80000000, 0xe00f0000, DCL, 0x80000005, 0xe00f0001, DCL, 0x80010005, 0xe00f0002,
    ];
    p.extend(DEF);
    let count = p.len() + 2;
    p.extend([
        0x05000030, 0xf00f0000, 2, 0, 1, 0, 0x0200004e, DST, C, 0x0200004f, 0xe00f0000, R,
        0x0200001b, 0xf0e40800, 0xf0e40000, 0x03000001, 0xe00f2001, 0xf0000800, C, 29, END,
    ]);
    let lower = |w: &[u32]| translate(&bytes(w), true, "vert", &Bindings::new());
    let text = lower(&p)?;
    assert!(text.contains("exp2(") && text.contains("log2(abs("));
    assert!(text.contains("if (m3fx_al0 == 1)"));
    for n in [0, 1, 3] {
        p[count] = n;
        assert!(lower(&p).is_err());
    }
    Ok(())
}

#[test]
#[ignore = "Requires the portable Slang compiler"]
fn translated_subroutine_and_predicates_compile_with_slang() -> Result<()> {
    use super::super::super::{Options, compiler::Slang, effect::Effect};
    let dir = tempfile::tempdir()?;
    let root = dir.path().canonicalize()?;
    let file = root.join("predicates.fx");
    let mut text = predicated_shader()?;
    text += "float4 demo(float4 p : POSITION) : POSITION { return p; }\n";
    text += "technique T { pass P { VertexShader=compile vs_3_0 demo(); PixelShader=compile ps_3_0 frag(); } }";
    std::fs::write(&file, text)?;
    let compiler = Slang::new(None)?;
    let source = compiler.preprocess(&file, &root)?;
    let fx = Effect::parse(
        &source,
        &Options {
            file,
            root,
            w: 32,
            h: 32,
            ..Default::default()
        },
    )?;
    assert!(
        compiler
            .shader(0, &fx, &fx.passes[0])?
            .contains("@fragment")
    );
    Ok(())
}
