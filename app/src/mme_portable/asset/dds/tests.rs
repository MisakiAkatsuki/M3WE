use super::*;

const DX10: u32 = u32::from_le_bytes(*b"DX10");

fn file(fields: &[(usize, u32)], data: &[u8]) -> Vec<u8> {
    let extended = fields.contains(&(84, DX10));
    let mut out = vec![0; if extended { 148 } else { 128 }];
    out[..4].copy_from_slice(b"DDS ");
    let header = [
        (4, 124u32),
        (8, 0x1007),
        (12, 1),
        (16, 1),
        (76, 32),
        (80, 4),
        (108, 0x1000),
    ];
    if extended {
        out[132] = 3;
        out[140] = 1;
    }
    for &(i, v) in header.iter().chain(fields) {
        out[i..i + 4].copy_from_slice(&v.to_le_bytes());
    }
    out.extend(data);
    out
}

fn decode_2d(raw: &[u8]) -> Result<Vec<u8>> {
    Dds::read(raw, View::D2, true)?.unpack(0)
}

fn floats(data: &[u8]) -> Vec<f32> {
    data.chunks_exact(4).map(|v| Float.read(v)).collect()
}

#[test]
fn texture_rules_dds_channels() -> Result<()> {
    for (flags, bits, r, a, pixel, expected) in [
        (2, 8, 0, 255, vec![39], [0, 0, 0, 39]),
        (0x20000, 8, 255, 0, vec![39], [39, 39, 39, 255]),
        (0x20001, 16, 255, 0xff00, vec![39, 91], [39, 39, 39, 91]),
        (0x20001, 8, 15, 240, vec![0x82], [34, 34, 34, 136]),
    ] {
        let raw = file(&[(80, flags), (88, bits), (92, r), (104, a)], &pixel);
        assert_eq!(decode_2d(&raw)?, expected);
    }
    let raw = file(&[(84, DX10), (128, 61)], &[39]);
    assert_eq!(Dds::read(&raw, View::D2, true)?.format(), Format::R8Unorm);
    assert_eq!(decode_2d(&raw)?, [39]);
    assert_eq!(
        decode_2d(&file(&[(84, DX10), (128, 65)], &[39]))?,
        [0, 0, 0, 39]
    );
    assert_eq!(
        decode_2d(&file(&[(84, DX10), (128, 87), (144, 3)], &[4, 5, 6, 7]))?,
        [6, 5, 4, 255]
    );
    let raw = file(&[(80, 0x20000), (88, 16), (92, 65535)], &[1, 0]);
    let level = 1. / 65535.;
    assert_eq!(floats(&decode_2d(&raw)?), [level, level, level, 1.]);
    Ok(())
}

#[test]
fn texture_rules_dds_precision() -> Result<()> {
    let values = [-1.25f32, 2., 0.50001, 65536.];
    let single = values.map(f32::to_le_bytes).concat();
    let half = [-1.25f32, 2., 0.375, 8.]
        .map(|v| f16::from_f32(v).to_le_bytes())
        .concat();
    for (i, n) in [1, 2, 4].into_iter().enumerate() {
        for (id, bytes) in [
            (111 + i as u32, &half[..2 * n]),
            (114 + i as u32, &single[..4 * n]),
        ] {
            assert_eq!(decode_2d(&file(&[(84, id)], bytes))?, bytes);
        }
    }
    let rgb = file(&[(84, DX10), (128, 6)], &single[..12]);
    assert_eq!(floats(&decode_2d(&rgb)?), [-1.25, 2., 0.50001, 1.]);
    let fallback = Dds::read(&rgb, View::D2, false)?;
    assert_eq!(fallback.format(), Format::Rgba16Float);
    assert_eq!(&fallback.unpack(0)?[..4], &half[..4]);
    let u = [1u16, 32768, 32769, 65535];
    let bytes = u.map(u16::to_le_bytes).concat();
    for fields in [vec![(84, 36)], vec![(84, DX10), (128, 11)]] {
        let raw = file(&fields, &bytes);
        assert_eq!(floats(&decode_2d(&raw)?), u.map(|v| v as f32 / 65535.));
        assert!(Dds::read(&raw[..raw.len() - 1], View::D2, true).is_err());
    }
    let rg = file(
        &[(80, 0x40), (88, 32), (92, 65535), (96, 0xffff0000)],
        &bytes[..4],
    );
    assert_eq!(floats(&decode_2d(&rg)?), [1. / 65535., 32768. / 65535.]);
    let signed = [-32768i16, -1, 0, 32767].map(i16::to_le_bytes).concat();
    assert_eq!(
        floats(&decode_2d(&file(&[(84, 110)], &signed))?),
        [-1., -1. / 32767., 0., 1.]
    );
    assert_eq!(
        floats(&decode_2d(&file(&[(84, DX10), (128, 14)], &signed))?),
        [-32768., -1., 0., 32767.]
    );
    Ok(())
}

#[test]
fn texture_rules_dds_pitched_subresources() -> Result<()> {
    for aligned in [false, true] {
        let mut data = Vec::new();
        for face in 0..6 {
            data.extend([face, 11, 255, 255, face + 6, 12, 255, 255, face + 20]);
            if aligned {
                data.extend([255; 3]);
            }
        }
        let raw = file(
            &[
                (8, 0x2100f),
                (12, 2),
                (16, 2),
                (20, 4),
                (28, 2),
                (84, DX10),
                (128, 61),
                (136, 4),
            ],
            &data,
        );
        let dds = Dds::read(&raw, View::Cube, true)?;
        assert_eq!(dds.size(), [2, 2, 6]);
        assert_eq!(
            dds.unpack(0)?,
            (0..6).flat_map(|i| [i, 11, i + 6, 12]).collect::<Vec<_>>()
        );
        assert_eq!(dds.unpack(1)?, [20, 21, 22, 23, 24, 25]);
        assert!(Dds::read(&raw[..148 + 29], View::Cube, true).is_err());
        assert!(Dds::read(&raw, View::D2, true).is_err());
    }
    let data = [-3f32, 99., 7., 99., -9.].map(f32::to_le_bytes).concat();
    let raw = file(
        &[
            (8, 0x82100f),
            (20, 8),
            (24, 2),
            (28, 2),
            (84, 114),
            (112, 0x200000),
        ],
        &data,
    );
    let dds = Dds::read(&raw, View::D3, true)?;
    assert_eq!(dds.size(), [1, 1, 2]);
    assert_eq!(floats(&dds.unpack(0)?), [-3., 7.]);
    assert_eq!(floats(&dds.unpack(1)?), [-9.]);
    assert!(Dds::read(&raw[..raw.len() - 1], View::D3, true).is_err());
    Ok(())
}

#[test]
fn texture_rules_dds_resize() -> Result<()> {
    let t = Transfer(Float, 1);
    let src = [-6f32, -2., 2., 8.].map(f32::to_le_bytes).concat();
    let dst = t.resize(&src, [2, 1, 2], [1, 3, 2])?;
    for (a, b) in floats(&dst).into_iter().zip([-4., -4., -4., 5., 5., 5.]) {
        assert!((a - b).abs() < 0.00001);
    }
    let mip = t.resize(&src, [2, 1, 2], [1, 1, 1])?;
    assert_eq!(floats(&mip), [0.5]);
    assert!(t.resize(&src, [2, 1, 2], [u32::MAX; 3]).is_err());
    Ok(())
}

#[test]
fn texture_rules_dds_blocks_and_packed() -> Result<()> {
    let bc1 = file(&[(84, DX10), (128, 71)], &[0, 248, 0, 0, 0, 0, 0, 0]);
    assert_eq!(decode_2d(&bc1)?, [255, 0, 0, 255]);
    let mut bc5 = [0; 16];
    bc5[0] = 128;
    bc5[8] = 127;
    assert_eq!(
        floats(&decode_2d(&file(&[(84, DX10), (128, 84)], &bc5))?),
        [-1., 1.]
    );
    let packed = 0x3ffu32 | (1 << 10) | (511 << 20) | (2 << 30);
    let raw = file(&[(84, DX10), (128, 24)], &packed.to_le_bytes());
    assert_eq!(
        floats(&decode_2d(&raw)?),
        [1., 1. / 1023., 511. / 1023., 2. / 3.]
    );
    for (id, word) in [
        (26, (15u32 << 6) | (16 << 17) | (17 << 27)),
        (67, (18u32 << 27) | 64 | (128 << 9) | (256 << 18)),
    ] {
        let raw = file(&[(84, DX10), (128, id)], &word.to_le_bytes());
        assert_eq!(
            decode_2d(&raw)?,
            [1f32, 2., 4., 1.]
                .map(|x| f16::from_f32(x).to_le_bytes())
                .concat()
        );
    }
    Ok(())
}

#[test]
fn texture_rules_dds_bad_headers_and_ranges() {
    let raw = file(&[(84, DX10), (128, 2)], &[0; 16]);
    for n in 0..raw.len() {
        assert!(decode_2d(&raw[..n]).is_err());
    }
    for (field, value) in [
        (4, 0),
        (12, 0),
        (16, 8193),
        (24, 2),
        (28, 2),
        (128, 0),
        (132, 4),
        (136, 4),
        (140, 0),
        (140, 2),
        (144, 9),
    ] {
        let mut bad = raw.clone();
        bad[field..field + 4].copy_from_slice(&u32::to_le_bytes(value));
        assert!(decode_2d(&bad).is_err(), "{field} {value}");
    }
    for pitch in [0, 3, u32::MAX] {
        let raw = file(&[(8, 0x100f), (20, pitch), (84, 114)], &[0; 4]);
        assert!(decode_2d(&raw).is_err());
    }
    for green in [0, 0xff, 0x0500, 0xff0000] {
        let raw = file(
            &[(80, 64), (88, 16), (92, 31), (96, green), (100, 0xf800)],
            &[0; 2],
        );
        assert!(decode_2d(&raw).is_err());
    }
    let cube = file(&[(84, 28), (112, 0x600)], &[0; 6]);
    assert!(Dds::read(&cube, View::Cube, true).is_err());
    let cube = file(&[(84, 28), (112, 0xfe00)], &[0; 5]);
    assert!(Dds::read(&cube, View::Cube, true).is_err());
    let deep = file(&[(84, 28), (24, 2049), (112, 0x200000)], &[0; 2049]);
    assert!(Dds::read(&deep, View::D3, true).is_ok());
    let bad = file(
        &[
            (84, 116),
            (12, u32::MAX),
            (16, u32::MAX),
            (24, u32::MAX),
            (112, 0x200000),
        ],
        &[],
    );
    assert!(Dds::read(&bad, View::D3, true).is_err());
    for v in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        assert!(decode_2d(&file(&[(84, 114)], &v.to_le_bytes())).is_err());
    }
    let fallback = file(&[(84, 114)], &65536f32.to_le_bytes());
    assert!(
        Dds::read(&fallback, View::D2, false)
            .unwrap()
            .unpack(0)
            .is_err()
    );
}

#[test]
fn texture_rules_dds_full_mip_chain() -> Result<()> {
    let data = vec![0x7f; (1 << 15) - 1];
    let raw = file(&[(84, 28), (16, 16384), (28, 15)], &data);
    let dds = Dds::read(&raw, View::D2, true)?;
    assert_eq!(dds.unpack(0)?.len(), 16384 * 4);
    assert_eq!(dds.unpack(14)?, [0, 0, 0, 127]);
    assert!(Dds::read(&raw[..raw.len() - 1], View::D2, true).is_err());
    Ok(())
}
