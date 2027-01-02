// All fixtures here are handcrafted word streams, independent of any FX asset.
use super::*;

fn descriptor_for(name: &str, kind: u32, class: u32, width: u32) -> Descriptor<'_> {
    Descriptor {
        kind,
        class,
        name,
        semantic: "",
        width,
        ty: if kind == 12 { "sampler2D" } else { "float" },
        elements: 0,
        rows: 1,
    }
}

fn bytes(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|v| v.to_le_bytes()).collect()
}

fn comment(out: &mut Vec<u32>, tag: &[u8; 4], words: &[u32]) {
    out.push(((words.len() as u32 + 1) << 16) | 0xfffe);
    out.push(u32::from_le_bytes(*tag));
    out.extend_from_slice(words);
}

const PS: u32 = 0xffff0300;
const END: u32 = 0xffff;
const DEF: u32 = 0x05000051;
const MOV: u32 = 0x02000001;
const COLOR: u32 = 0x800f0800;
const C0: u32 = 0xa0e40000;

// Anonymous technique and pass, with a reference to object 1.
fn effect(shader: &[u32]) -> Vec<u8> {
    let mut words = vec![
        0xfeff0901,
        28,
        0,
        15,
        4,
        0,
        0,
        0,
        1,
        0,
        1,
        0,
        2,
        0,
        0,
        1,
        0,
        0,
        1,
        147,
        0,
        4,
        24,
        0,
        1,
        0,
        0,
        u32::MAX,
        0,
        0,
        shader.len() as u32 * 4,
    ];
    words.extend_from_slice(shader);
    bytes(&words)
}
fn solid() -> Vec<u8> {
    effect(&[
        PS,
        DEF,
        0xa00f0000,
        1f32.to_bits(),
        0,
        0,
        1f32.to_bits(),
        MOV,
        COLOR,
        C0,
        END,
    ])
}

#[test]
fn reads_anonymous_pass_and_rejects_all_truncated_prefixes() {
    let data = solid();
    let source = decode(&data).unwrap();
    assert!(source.contains("PixelShader = compile ps_3_0"));
    assert!(source.contains("float4(1.0, 0.0, 0.0, 1.0)"));
    for end in 0..data.len() {
        assert!(decode(&data[..end]).is_err(), "{end}");
    }
}

fn shader_array_words() -> Vec<u32> {
    let mut w = vec![
        0xfeff0901,
        64,
        0,
        3,
        u32::from_le_bytes(*b"fx\0\0"),
        15,
        4,
        4,
        0,
        2,
        1,
        2,
        15,
        4,
        0,
        0,
        0,
        3,
        1,
        1,
        0,
        4,
        12,
        32,
        0,
        0,
        0,
        0,
        1,
        0,
        0,
        1,
        147,
        0,
        40,
        60,
        2,
        1,
    ];
    for id in [2, 1] {
        w.extend([
            id,
            44,
            PS,
            DEF,
            0xa00f0000,
            (id as f32).to_bits(),
            0,
            0,
            1f32.to_bits(),
            MOV,
            COLOR,
            C0,
            END,
        ]);
    }
    w
}

#[test]
fn pass_selects_named_shader_array_element_by_object_id() {
    let mut w = shader_array_words();
    w.extend([0, 0, u32::MAX, 0, 1, 6, u32::from_le_bytes(*b"fx[1"), 93]);
    let text = decode(&bytes(&w)).unwrap();
    assert!(text.contains("ps_3_0 m3fx_main2()"));
    assert!(text.contains("float4(2.0, 0.0, 0.0, 1.0)"));
    let tail = w.len() - 2;
    w[tail] = u32::from_le_bytes(*b"fx[2");
    assert!(decode(&bytes(&w)).is_err());
}

#[test]
fn shader_array_uses_fx20_selector_at_draw_time() -> Result<()> {
    let mut w = shader_array_words();
    let mut payload = vec![4, u32::from_le_bytes(*b"fx\0\0"), 0x46580200];
    comment(&mut payload, b"CLIT", &[1, 0, 0x3ff00000]);
    comment(
        &mut payload,
        b"FXLC",
        &[1, 0x10000001, 1, 0, 1, 0, 0, 4, 0, 0xf0f0f0f0, 0x0f0f0f0f],
    );
    payload.push(END);
    w.extend([0, 0, u32::MAX, 0, 2, payload.len() as u32 * 4]);
    w.extend(payload);
    let source = decode(&bytes(&w))?;
    assert!(source.contains("m3fx_choice == 0") && source.contains("m3fx_choice == 1"));
    assert!(source.contains("return m3fx_main3_variant1();"));
    assert!(source.contains("ps_3_0 m3fx_main3()"));
    w.pop();
    assert!(decode(&bytes(&w)).is_err());
    Ok(())
}

#[test]
fn object_arrays_keep_each_sampler_state_and_string_in_order() {
    let pool = [
        0,
        4,
        u32::from_le_bytes(*b"tex\0"),
        4,
        u32::from_le_bytes(*b"msg\0"),
        12,
        4,
        4,
        0,
        2,
        4,
        4,
        12,
        0,
        2,
        2,
        2,
        0,
        0,
        0,
        1,
        1,
        1,
        170,
        256,
        60,
        128,
        1,
        170,
        256,
        60,
        132,
        1,
        2,
        1,
        2,
    ];
    let mut w = vec![0xfeff0901, pool.len() as u32 * 4];
    w.extend(pool);
    w.extend([
        2, 1, 0, 3, 20, 88, 0, 0, 40, 136, 1, 0, 0, 0, 0, 2, 0, 2, 2, 66, 1, 2, 65,
    ]);
    let text = decode(&bytes(&w)).unwrap();
    assert!(text.contains("m3fx_tex_0 = sampler_state { MinFilter = POINT;"));
    assert!(text.contains("m3fx_tex_1 = sampler_state { MinFilter = LINEAR;"));
    assert!(text.contains("shared string msg[2] = { \"A\", \"B\" }"));
    w[11] = u32::MAX;
    assert!(decode(&bytes(&w)).is_err());
}
#[test]
fn rejects_out_of_bounds_counts_offsets_and_state_indices() {
    for word in [1, 3, 9, 10, 12, 15, 18, 21, 22, 23, 24, 26, 28, 30] {
        let mut data = solid();
        data[word * 4..word * 4 + 4].copy_from_slice(&0xfffffffc_u32.to_le_bytes());
        assert!(decode(&data).is_err(), "bad field {word}");
    }
    let mut data = solid();
    data.extend_from_slice(&[0; 4]);
    assert!(decode(&data).is_err());
}
#[test]
fn does_not_silently_skip_an_unknown_opcode_or_modifier() {
    for shader in [
        &[PS, 0x0100dead, COLOR, END][..],
        &[PS, 0x01000001, COLOR, END],
        &[PS, MOV, COLOR, C0 | 0x2000, END],
        &[PS, 0x00000027, END],
        &[PS, 0x7ffffffe, END],
        &[PS, DEF, 0xa00f0000, 0, 0, 0, f32::NAN.to_bits(), END],
        &[0xfffe0300, END],
    ] {
        assert!(decode(&effect(shader)).is_err());
    }
}
#[test]
fn keeps_masks_swizzles_loops_and_comparison_order() {
    let src = decode(&effect(&[
        PS,
        0x05000030,
        0xf00f0001,
        8,
        0,
        0,
        0,
        DEF,
        0xa00f0000,
        0,
        1f32.to_bits(),
        0,
        0,
        MOV,
        0x800f0001,
        C0,
        0x01000026,
        0xf0e40001,
        0x0204002d,
        0x80000001,
        0xa0550000,
        0x03000002,
        0x800c0001,
        0x80440001,
        0xa1000000,
        0x27,
        MOV,
        COLOR,
        0x80e40001,
        END,
    ]))
    .unwrap();
    assert!(src.contains("m3fx_i0 < 8"));
    assert!(src.contains("m3fx_r1.xxxx).x < (m3fx_c0.yyyy).x"));
    assert!(src.contains("m3fx_r1.zw = (m3fx_r1.xyxy + (-m3fx_c0.xxxx)).zw;"));
}
#[test]
fn preshader_broadcasts_scalar_and_commits_overlapping_moves_together() {
    let mut pres = vec![0x46580201];
    comment(&mut pres, b"CTAB", &[28, 0, 0x46580201, 0, 0, 0, 0]);
    comment(&mut pres, b"PRSI", &[0, 0, 0, 1, 0, 0, 1, 0, 1, 0, 0]);
    comment(&mut pres, b"CLIT", &[2, 0, 0x40000000, 0, 0x40080000]);
    comment(
        &mut pres,
        b"FXLC",
        &[
            3, 0x10000002, 1, 0, 1, 0, 0, 7, 0, 0xa0500002, 2, 0, 1, 1, 0, 7, 0, 0, 7, 1,
            0x10000002, 1, 0, 7, 1, 0, 4, 0, 0xf0f0f0f0, 0x0f0f0f0f,
        ],
    );
    pres.push(END);
    let mut ps = vec![PS];
    comment(&mut ps, b"PRES", &pres);
    ps.extend([MOV, COLOR, 0xa0440000, END]);
    let text = decode(&effect(&ps)).unwrap();
    assert!(text.contains("m3fx_p1_1 = 3.0 * m3fx_p0_1;"));
    assert!(text.contains("float4(m3fx_p2_0, m3fx_p2_1, 0.0, 0.0)"));
    let op = ps.iter().position(|&v| v == 0xa0500002).unwrap();
    for (i, v) in [
        (0, 0xdead0002),
        (1, u32::MAX),
        (2, 1),
        (4, 2),
        (7, u32::MAX),
        (9, 5),
    ] {
        let mut bad = ps.clone();
        bad[op + i] = v;
        assert!(decode(&effect(&bad)).is_err());
    }
}
#[test]
fn validates_parameter_identity_before_using_ctab_names() {
    let mut words = vec![
        28,
        0,
        PS,
        1,
        28,
        0,
        0,
        48,
        2,
        1,
        52,
        0,
        u32::from_le_bytes(*b"abc\0"),
        0x00030000,
        0x10001,
        1,
        0,
    ];
    let bindings = Bindings::from([("abc", descriptor_for("abc", 3, 0, 1))]);
    assert!(preshader::table(Reader(&bytes(&words)), PS, &Bindings::new()).is_err());
    assert_eq!(
        preshader::table(Reader(&bytes(&words)), PS, &bindings)
            .unwrap()
            .floats[&0],
        "abc"
    );
    words[7] = 0xfffffffc;
    assert!(preshader::table(Reader(&bytes(&words)), PS, &bindings).is_err());
}
#[test]
fn validates_generated_source_boundaries() {
    assert!(identifier(b"t;pass").is_err());
    assert!(identifier(b"7bad").is_err());
    assert!(quoted(b"hi\"; };\0").is_err());
    assert!(quoted(b"a\0b\0").is_err());
    assert!(quoted(b"no terminator").is_err());
    assert_eq!(quoted(b"Draw=Buffer;\0").unwrap(), "\"Draw=Buffer;\"");
}

#[test]
fn undefined_register_lanes_are_not_substituted_with_zero() {
    let data = effect(&[
        PS, DEF, 0xa00f0000, 0, 0, 0, 0, MOV, 0x80010000, C0, MOV, COLOR, 0x80e40000, END,
    ]);
    assert!(decode(&data).unwrap_err().to_string().contains("未定義"));
}

#[test]
fn sampler_name_comes_from_register_binding_and_lod_survives() {
    let mut words = vec![PS];
    comment(
        &mut words,
        b"CTAB",
        &[
            28,
            0,
            PS,
            1,
            28,
            0,
            0,
            48,
            0x00030003,
            1,
            52,
            0,
            u32::from_le_bytes(*b"img\0"),
            0x000c0004,
            0x10001,
            1,
            0,
        ],
    );
    words.extend([
        0x0200001f, 0x90000000, 0xa00f0803, DEF, 0xa00f0000, 0, 0, 0, 0, 0x0300005f, COLOR, C0,
        0xa0e40803, END,
    ]);
    let bindings = Bindings::from([("img", descriptor_for("img", 12, 4, 0))]);
    let src = shader::translate(&bytes(&words), false, "demo", &bindings).unwrap();
    assert!(src.contains("tex2Dlod(img, m3fx_c0.xyzw)"));
    words.pop();
    words.pop();
    words.extend([0xa0e40800, END]);
    assert!(shader::translate(&bytes(&words), false, "demo", &bindings).is_err());
}

#[test]
fn vertex_declaration_routes_registers_to_their_semantics() {
    let words = [
        0xfffe0300, 0x0200001f, 0x80000000, 0x900f0002, 0x0200001f, 0x80000000, 0xe00f0001, MOV,
        0xe00f0001, 0x90e40002, END,
    ];
    let src = shader::translate(&bytes(&words), true, "demo", &Bindings::new()).unwrap();
    assert!(src.contains("float4 o1 : POSITION;"));
    assert!(src.contains("float4 m3fx_a2 : POSITION"));
    assert!(src.contains("m3fx_result.o1 = m3fx_o1.xyzw;"));
}

const VS: u32 = 0xfffe0300;
const DCL: u32 = 0x0200001f;
const R0: u32 = 0x80e40000;
const D0: u32 = 0x800f0000;

fn table_record(model: u32, d: Descriptor<'_>, register: u32, count: u32) -> Vec<u32> {
    vec![
        28,
        0,
        model,
        1,
        28,
        0,
        0,
        48,
        register,
        count,
        52,
        0,
        u32::from_le_bytes(*b"abc\0"),
        (d.kind << 16) | d.class,
        // In CTAB an object uses 1×1, with no numeric values in the FX pool.
        (d.width.max(1) << 16) | d.rows,
        d.elements.max(1),
        0,
    ]
}

// Combine a real parameter record and packed initializers with the shader's
// independently addressed table. There is no source-text fallback.
fn array_effect() -> Vec<u8> {
    let d = Descriptor {
        elements: 2,
        ..descriptor_for("abc", 3, 1, 4)
    };
    let mut ps = vec![PS];
    comment(&mut ps, b"CTAB", &table_record(PS, d, 2, 2));
    ps.extend([MOV, COLOR, C0 + 1, END]);
    let original = effect(&ps);
    let mut out = original[..9 * 4].to_vec();
    out[4..8].copy_from_slice(&96u32.to_le_bytes());
    out.extend(bytes(&[
        4,
        u32::from_le_bytes(*b"abc\0"),
        3,
        1,
        28,
        0,
        2,
        4,
        1,
    ]));
    out.extend(bytes(&[
        0,
        0,
        0,
        1f32.to_bits(),
        0,
        1f32.to_bits(),
        0,
        1f32.to_bits(),
    ]));
    out.extend(bytes(&[1, 1, 0, 2, 36, 64, 0, 0]));
    out.extend(&original[13 * 4..]);
    out
}

#[test]
fn array_initializers_and_padded_registers_have_distinct_strides() {
    let data = array_effect();
    let text = decode(&data).unwrap();
    assert!(
        text.contains("float4 abc[2] = { float4(0.0, 0.0, 0.0, 1.0), float4(0.0, 1.0, 0.0, 1.0) }")
    );
    assert!(text.contains("m3fx_c1 = float4(abc[1].x, abc[1].y, abc[1].z, abc[1].w)"));
    for (word, change) in [(15, 3u32), (15, u32::MAX), (16, 5), (17, 0), (17, 2)] {
        let mut bad = data.clone();
        bad[word * 4..word * 4 + 4].copy_from_slice(&change.to_le_bytes());
        assert!(decode(&bad).is_err(), "field {word} accepted {change}");
    }
    let d = Descriptor {
        elements: 380,
        ..descriptor_for("abc", 3, 1, 2)
    };
    let table = bytes(&table_record(0x46580201, d, 2, 380));
    let values =
        preshader::table(Reader(&table), 0x46580201, &Bindings::from([("abc", d)])).unwrap();
    assert_eq!(values.floats[&(379 * 4 + 1)], "abc[379].y");
    assert!(!values.floats.contains_key(&2));
}

#[test]
fn matrix_array_maps_rows_columns_and_trimmed_tail() {
    let d = Descriptor {
        elements: 2,
        rows: 2,
        ..descriptor_for("abc", 3, 2, 3)
    };
    let bindings = Bindings::from([("abc", d)]);
    let read = |class, count| {
        let words = table_record(VS, Descriptor { class, ..d }, (3 << 16) | 2, count);
        preshader::table(Reader(&bytes(&words)), VS, &bindings)
    };
    let rows = read(2, 4).unwrap().floats;
    assert_eq!(rows[&(6 * 4 + 2)], "abc[1][1][2]");
    assert!(!rows.contains_key(&(3 * 4 + 3)));
    let cols = read(3, 5).unwrap().floats;
    assert_eq!(cols[&(7 * 4 + 1)], "abc[1][1][1]");
    assert!(!cols.contains_key(&(8 * 4)));
    assert!(read(3, 7).is_err());
    assert!(read(2, u32::MAX).is_err());
    let i = descriptor_for("abc", 2, 1, 3);
    let iv = bytes(&table_record(VS, i, 1, 1));
    let vals = preshader::table(Reader(&iv), VS, &Bindings::from([("abc", i)])).unwrap();
    assert_eq!(vals.integers[&0], ["abc.x", "abc.y", "abc.z", "0"]);
    let b = descriptor_for("abc", 1, 1, 2);
    let bv = bytes(&table_record(PS, b, 0, 2));
    let vals = preshader::table(Reader(&bv), PS, &Bindings::from([("abc", b)])).unwrap();
    assert_eq!(vals.booleans[&1], "abc.y");
}

fn vertex_words() -> Vec<u32> {
    vec![
        VS,
        DCL,
        0x80000000,
        0x900f0000,
        DCL,
        0x80000000,
        0xe00f0000,
        DEF,
        0xa00f0000,
        0,
        0,
        0,
        1f32.to_bits(),
        DEF,
        0xa00f0001,
        0,
        1f32.to_bits(),
        0,
        1f32.to_bits(),
    ]
}

fn vs_text(words: &[u32]) -> Result<String> {
    shader::translate(&bytes(words), true, "demo", &Bindings::new())
}

#[test]
fn relative_addresses_preserve_offset_and_innermost_loop_scope() {
    let mut vs = vertex_words();
    vs.extend([
        0x0200002e,
        0xb0010000,
        0x90000000,
        0x03000001,
        D0,
        C0 | 0x2001,
        0xb0000000,
        0x05000030,
        0xf00f0000,
        2,
        1,
        u32::MAX,
        0,
        0x0200001b,
        0xf0e40800,
        0xf0e40000,
        0x01000026,
        0xf0e40000,
        0x04000002,
        D0,
        R0,
        C0 | 0x2000,
        0xf0000800,
        39,
        29,
        MOV,
        0xe00f0000,
        R0,
        END,
    ]);
    let text = vs_text(&vs).unwrap();
    assert!(text.contains("float4 m3fx_constants[2] = {m3fx_c0, m3fx_c1}"));
    assert!(text.contains("m3fx_a0addr.x >= -1"));
    assert!(text.contains("m3fx_al0 = (1) + m3fx_i0 * (-1)"));
    assert!(text.contains("m3fx_constants[clamp(m3fx_al0"));
    let a = vs.iter().position(|&x| x == 0xb0000000).unwrap();
    for invalid in [0xb0550000, 0xf0000800, 0x90000000, 0xb0002000] {
        let mut bad = vs.clone();
        bad[a] = invalid;
        assert!(vs_text(&bad).is_err());
    }
}

#[test]
fn bool_comparison_predicate_and_control_flow_nesting() {
    let mut ps = vec![
        PS,
        0x0200002f,
        0xe00f0800,
        1,
        DEF,
        0xa00f0000,
        0,
        1f32.to_bits(),
        0,
        0,
        0x0301005e,
        0xb0011000,
        0xa0550000,
        0xa0000000,
        0x01000028,
        0xe0e40800,
        0x01000028,
        0xbd001000,
        MOV,
        D0,
        C0,
        42,
        MOV,
        D0,
        0xa0550000,
        43,
        42,
        MOV,
        D0,
        C0,
        43,
        MOV,
        COLOR,
        R0,
        END,
    ];
    let text = decode(&effect(&ps)).unwrap();
    assert!(text.contains("m3fx_pred.x = (m3fx_c0.yyyy).x > (m3fx_c0.xxxx).x"));
    assert!(text.contains("if (!(m3fx_pred.x))"));
    for v in [0x0100002c, 42, 39, 29, 44] {
        ps[30] = v;
        assert!(decode(&effect(&ps)).is_err());
    }
}

#[test]
fn scalar_math_dot_masks_derivatives_and_kill_match_consumed_lanes() {
    let data = effect(&[
        PS,
        DEF,
        0xa00f0000,
        0,
        1f32.to_bits(),
        0,
        0,
        MOV,
        0x80070000,
        C0,
        0x01000041,
        D0,
        0x03000008,
        0x80080000,
        R0,
        C0,
        0x02000007,
        D0,
        0x80ff0000,
        0x0200005b,
        D0,
        R0,
        0x0200005c,
        D0,
        R0,
        0x0400005a,
        COLOR,
        R0,
        C0,
        0xa0550000,
        END,
    ]);
    let text = decode(&data).unwrap();
    for part in [
        "clip((m3fx_r0.xyzw).xyz)",
        "dot((m3fx_r0.xyzw).xyz",
        "rsqrt(abs(",
        "ddx(",
        "ddy(",
        " + (m3fx_c0.yyyy).x",
    ] {
        assert!(text.contains(part), "{part}");
    }
    let mut vs = vertex_words();
    vs.extend([
        0x03000018,
        0x80030000,
        0x90e40000,
        C0,
        0x04000022,
        0x800c0000,
        0x90e40000,
        R0 + 1,
        R0 + 2,
        MOV,
        0xe00f0000,
        R0,
        END,
    ]);
    let text = vs_text(&vs).unwrap();
    assert_eq!(text.matches("dot(").count(), 2);
    assert!(text.contains("sign(m3fx_v0.xyzw)"));
}

#[test]
fn mutually_exclusive_branches_do_not_share_undefined_lanes() {
    let mut ps = vec![
        PS, 0x0200002f, 0xe00f0800, 1, DEF, 0xa00f0000, 0, 0, 0, 0, 0x01000028, 0xe0e40800, MOV,
        D0, C0, 42, MOV, D0, R0, 43, MOV, COLOR, R0, END,
    ];
    assert!(decode(&effect(&ps)).is_err());
    ps[18] = C0;
    assert!(decode(&effect(&ps)).is_ok());
    ps[17] = 0x80070000;
    assert!(decode(&effect(&ps)).is_err());
}

#[test]
fn sampler_dimensions_gradient_channels_and_partial_precision() {
    for (kind, usage, name, axes) in [
        (12, 0x90000000, "2D", "xy"),
        (13, 0xa0000000, "3D", "xyz"),
        (14, 0x98000000, "CUBE", "xyz"),
    ] {
        let d = descriptor_for("abc", kind, 4, 0);
        let bindings = Bindings::from([("abc", d)]);
        let mut head = vec![PS];
        comment(&mut head, b"CTAB", &table_record(PS, d, 3, 1));
        let mut ps = head.clone();
        ps.extend([
            DCL,
            usage,
            0xa00f0800,
            DEF,
            0xa00f0000,
            0,
            0,
            0,
            0,
            0x0500005d,
            D0 | 0x200000,
            C0,
            0xa0c60800,
            C0,
            C0,
            MOV,
            COLOR,
            R0,
            END,
        ]);
        let text = shader::translate(&bytes(&ps), false, "demo", &bindings).unwrap();
        assert!(text.contains(&format!("tex{name}grad(abc, (m3fx_c0.xyzw).{axes}")));
        assert!(text.contains(".zyxw"));
        ps[head.len() + 1] = if kind == 12 { 0x98000000 } else { 0x90000000 };
        assert!(shader::translate(&bytes(&ps), false, "demo", &bindings).is_err());
    }
}

#[test]
fn pass_and_sampler_states_accept_single_value_matrix_records() {
    // Integer stored with matrix layout, one column, one row.
    let mut pool = vec![0, 2, 2, 0, 0, 0, 1, 1, 2];
    for (rows, cols, elements) in [(1, 1, 0), (1, 2, 0), (2, 1, 0), (1, 1, 1)] {
        pool[5] = elements;
        pool[6] = cols;
        pool[7] = rows;
        let valid = rows == 1 && cols == 1 && elements == 0;
        let raw = bytes(&pool);
        let fx = Effect {
            pool: Reader(&raw),
            objects: BTreeMap::new(),
            params: vec![],
            techniques: vec![Group {
                name: 0,
                annotations: vec![],
                items: vec![Group {
                    name: 0,
                    annotations: vec![],
                    items: vec![State {
                        key: 13,
                        index: 0,
                        value: Value {
                            desc: 4,
                            offset: 32,
                        },
                    }],
                }],
            }],
        };
        let s = State {
            key: 169,
            index: 0x100,
            value: Value {
                desc: 4,
                offset: 32,
            },
        };
        let sampler = fx.sampler(&[s], &Bindings::new());
        let text = fx.source();
        assert_eq!(sampler.is_ok(), valid);
        assert_eq!(text.is_ok(), valid);
        if valid {
            assert!(sampler.unwrap().contains("MagFilter = LINEAR;"));
            assert!(text.unwrap().contains(" = 2;"));
        }
    }
}

#[test]
fn separate_semantics_share_only_disjoint_varying_lanes() {
    let mut vs = vertex_words();
    let begin = vs.len();
    vs.extend([
        DCL, 0x80000005, 0xe0030001, DCL, 0x80010005, 0xe00c0001, MOV, 0xe00f0000, 0x90e40000, MOV,
        0xe00f0001, C0, END,
    ]);
    let src = vs_text(&vs).unwrap();
    assert!(src.contains("float2 o1_zw : TEXCOORD1;"));
    assert!(src.contains("m3fx_result.o1_zw = m3fx_o1.zw;"));
    vs[begin + 5] = 0xe0060001;
    assert!(vs_text(&vs).is_err());
    let ps = [
        PS, DCL, 0x80000005, 0x90030000, DCL, 0x80010005, 0x900c0000, MOV, COLOR, 0x90e40000, END,
    ];
    let src = decode(&effect(&ps)).unwrap();
    assert!(src.contains("m3fx_v0.xy = m3fx_a0_xy;"));
    assert!(src.contains("m3fx_v0.zw = m3fx_a0_zw;"));
}

#[test]
#[ignore = "Requires the portable Slang compiler"]
fn compiled_effect_reaches_the_portable_compiler() -> Result<()> {
    use super::super::{Options, compiler::Slang, effect::Effect};
    let dir = tempfile::tempdir()?;
    let root = dir.path().canonicalize()?;
    let file = root.join("array.fx");
    std::fs::write(&file, array_effect())?;
    let compiler = Slang::new(None)?;
    let source = compiler.preprocess(&file, &root)?;
    let options = Options {
        file,
        root,
        w: 32,
        h: 32,
        ..Default::default()
    };
    let fx = Effect::parse(&source, &options)?;
    let pass = fx
        .passes
        .iter()
        .find(|p| p.ps.contains("m3fx_main1") || p.source.contains("m3fx_main1"))
        .context("compiled PS")?;
    assert!(compiler.shader(0, &fx, pass)?.contains("@fragment"));
    let mut vs = vertex_words();
    vs.extend([
        0x0200002e,
        0xb0010000,
        0x90000000,
        0x03000001,
        D0,
        C0 | 0x2000,
        0xb0000000,
        0x03000002,
        0xe00f0000,
        0x90e40000,
        R0,
        END,
    ]);
    let mut text = vs_text(&vs)?;
    let ps = bytes(&[
        PS,
        DEF,
        0xa00f0000,
        1f32.to_bits(),
        0,
        0,
        1f32.to_bits(),
        0x03000009,
        D0,
        C0,
        C0,
        0x02000007,
        COLOR,
        R0,
        END,
    ]);
    text += &shader::translate(&ps, false, "frag", &Bindings::new())?;
    text += "technique T { pass P { VertexShader=compile vs_3_0 demo(); PixelShader=compile ps_3_0 frag(); } }";
    let other = options.root.join("indexed.fx");
    std::fs::write(&other, text)?;
    let source = compiler.preprocess(&other, &options.root)?;
    let fx = Effect::parse(
        &source,
        &Options {
            file: other,
            ..options
        },
    )?;
    assert!(compiler.shader(1, &fx, &fx.passes[0])?.contains("@vertex"));
    Ok(())
}
