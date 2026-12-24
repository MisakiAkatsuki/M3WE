//! Merge one PMM 0002 key table. The caller matches channel order and maps
//! model references in both encoded snapshots back to the source model IDs.
use anyhow::{Context, Result, ensure};
use std::collections::HashMap;

use super::{LIMIT, MAX_KEYS};

struct Row {
    channel: u32,
    frame: u32,
    offset: u32,
}

fn word(bytes: &[u8], start: usize) -> Result<u32> {
    let field = bytes.get(start..start + 4).context("PMM のキー情報が途切れています")?;
    Ok(u32::from_le_bytes(field.try_into()?))
}

// A channel starts at its positional head. Extra records may be interleaved
// and numbered sparsely. Consume each exactly once in logical frame order.
fn index(bytes: &[u8], channels: usize, width: usize) -> Result<Vec<Row>> {
    ensure!(bytes.len() <= LIMIT && channels <= 65535, "PMM のキー表が大きすぎます");
    let heads = channels.checked_mul(width).filter(|&n| n <= bytes.len())
        .context("PMM の初期キーが不足しています")?;
    let extra = word(bytes, heads)? as usize;
    let records = &bytes[heads + 4..];
    ensure!(
        extra <= MAX_KEYS - channels && extra.checked_mul(width + 4) == Some(records.len()),
        "PMM の追加キーの数と長さが一致しません"
    );
    let mut offsets = HashMap::with_capacity(extra);
    for (i, record) in records.chunks_exact(width + 4).enumerate() {
        let id = word(record, 0)?;
        let start = heads + 8 + i * (width + 4);
        ensure!(
            id >= channels as u32 && offsets.insert(id, start).is_none(),
            "PMM のキー番号が重複しています"
        );
    }
    let mut rows = Vec::with_capacity(channels + extra);
    for channel in 0..channels as u32 {
        let mut at = channel as usize * width;
        let mut id = channel;
        let mut last = None;
        loop {
            let frame = word(bytes, at)?;
            ensure!(frame <= 1_000_000, "PMM のキー時刻が範囲外です");
            if let Some((previous, time)) = last {
                ensure!(
                    word(bytes, at + 4)? == previous && time < frame,
                    "PMM のキーの前後関係が不正です"
                );
            }
            rows.push(Row { channel, frame, offset: at as u32 });
            let next = word(bytes, at + 8)?;
            if next == 0 {
                break;
            }
            last = Some((id, frame));
            id = next;
            at = offsets.remove(&next).context("PMM のキー参照に欠落または循環があります")?;
        }
    }
    ensure!(offsets.is_empty(), "PMM に未接続のキーがあります");
    Ok(rows)
}

fn same_times(a: &[Row], b: &[Row]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| (x.channel, x.frame) == (y.channel, y.frame))
}

/// PMD's reference shape is not an editable morph. A PMM can still store
/// additional keys for it. Include their times in both normalized copies so
/// rebuilding a different morph channel preserves the entire reference row.
pub(super) fn reference_morph(bytes: &[u8], channels: usize) -> Result<Vec<crate::motion::FaceKey>> {
    let key = |at| -> Result<_> {
        Ok(crate::motion::FaceKey {
            frame: word(bytes, at)?,
            value: f32::from_bits(word(bytes, at + 12)?),
        })
    };
    // Normally there is just the implicit head. Avoid indexing all morphs.
    if word(bytes, 8)? == 0 {
        return Ok(vec![key(0)?]);
    }
    index(bytes, channels, 17)?.into_iter()
        .take_while(|row| row.channel == 0)
        .map(|row| key(row.offset as usize))
        .collect()
}

fn patch(out: &mut [u8], base: &[u8], edit: &[u8], ik_count: Option<usize>) {
    // Each range describes (start, end, field size). Replace a full float,
    // quaternion or parent pair when edited. The raw source may differ from
    // its normalized encoding even in bytes common to both snapshots.
    let fields: &[(usize, usize, usize)] = match (ik_count, out.len()) {
        (Some(n), width) => &[(12, 13 + n, 1), (13 + n, width - 1, 8)],
        // Bone selection is at 56. Physics at 57 is editable.
        (_, 58) => &[(12, 28, 1), (28, 40, 4), (40, 56, 16), (57, 58, 1)],
        (_, 17) => &[(12, 16, 4)], // morph
        (_, 78) => &[(12, 40, 4), (40, 48, 8), (48, 73, 1), (73, 77, 4)], // camera
        (_, 37) => &[(12, 36, 4)], // light
        (_, 51) => {
            // Accessory visibility and opacity share the same byte.
            let changed = base[12] ^ edit[12];
            let mask = (changed & 1) | if changed & 0xfe != 0 { 0xfe } else { 0 };
            out[12] = (out[12] & !mask) | (edit[12] & mask);
            &[(13, 21, 8), (21, 49, 4), (49, 50, 1)]
        }
        (_, 34) => &[(12, 13, 1), (13, 33, 4)], // gravity
        (_, 18) => &[(12, 13, 1), (13, 17, 4)], // self shadow
        _ => unreachable!("record widths checked by merge"),
    };
    for &(start, end, size) in fields {
        for i in (start..end).step_by(size) {
            if base[i..i + size] != edit[i..i + size] {
                out[i..i + size].copy_from_slice(&edit[i..i + size]);
            }
        }
    }
}

fn merge_table(
    original: &[u8],
    base: &[u8],
    edit: &[u8],
    channels: usize,
    width: usize,
    ik_count: Option<usize>,
) -> Result<Vec<u8>> {
    let source = index(original, channels, width)?;
    let before = index(base, channels, width)?;
    if base == edit {
        return Ok(original.to_vec());
    }
    ensure!(
        same_times(&source, &before),
        "元の PMM と読み込み時のキー構成が一致しません。M3WE 形式で保存してください"
    );
    let after = index(edit, channels, width)?;
    if !same_times(&before, &after) {
        // Use the new links, but preserve selection and unedited fields on
        // surviving keys. Both indexes are ordered by channel then time.
        let mut out = edit.to_vec();
        let mut prior_rows = source.iter().zip(&before).peekable();
        for new in after {
            let key = (new.channel, new.frame);
            while prior_rows.peek().is_some_and(|(old, _)| (old.channel, old.frame) < key) {
                prior_rows.next();
            }
            let Some((raw, old)) = prior_rows.next_if(|(r, _)| (r.channel, r.frame) == key) else {
                continue;
            };
            let at = raw.offset as usize;
            let b = old.offset as usize;
            let e = new.offset as usize;
            out[e + 12..e + width].copy_from_slice(&original[at + 12..at + width]);
            patch(&mut out[e..e + width], &base[b..b + width], &edit[e..e + width], ik_count);
        }
        return Ok(out);
    }
    let mut out = original.to_vec();
    for ((raw, old), new) in source.iter().zip(&before).zip(&after) {
        let at = raw.offset as usize;
        let b = old.offset as usize;
        let e = new.offset as usize;
        let prior = &base[b..b + width];
        let changed = &edit[e..e + width];
        if prior[12..] != changed[12..] {
            patch(&mut out[at..at + width], prior, changed, ik_count);
        }
    }
    Ok(out)
}

pub(super) fn merge(
    original: &[u8],
    base: &[u8],
    edit: &[u8],
    channels: usize,
    width: usize,
) -> Result<Vec<u8>> {
    ensure!(
        matches!(width, 58 | 17) || (channels == 1 && matches!(width, 78 | 37 | 51 | 34 | 18)),
        "未対応の PMM キー形式です"
    );
    merge_table(original, base, edit, channels, width, None)
}

pub(super) fn merge_switches(
    original: &[u8],
    base: &[u8],
    edit: &[u8],
    channels: usize,
    width: usize,
    ik_count: usize,
) -> Result<Vec<u8>> {
    ensure!(
        channels == 1 && ik_count <= 65535 && width >= 14 + ik_count
            && width <= 14 + ik_count + 8 * 65535 && (width - 14 - ik_count) % 8 == 0,
        "PMM の表示・IK・外部親キーの長さが不正です"
    );
    merge_table(original, base, edit, channels, width, Some(ik_count))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(bytes: &mut [u8], at: usize, value: u32) {
        bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn morph_table(ids: [u32; 2], order: [usize; 2]) -> Vec<u8> {
        let mut bytes = vec![0; 17 * 2 + 4 + 21 * 2];
        put(&mut bytes, 34, 2);
        for (i, channel) in order.into_iter().enumerate() {
            put(&mut bytes, channel * 17 + 8, ids[channel]);
            let at = 38 + i * 21;
            put(&mut bytes, at, ids[channel]);
            put(&mut bytes, at + 4, 12);
            put(&mut bytes, at + 8, channel as u32);
        }
        bytes
    }

    #[test]
    fn pmm_reference_morph_survives_editing_other_face_keys() -> Result<()> {
        let mut source = morph_table([97, 50], [1, 0]);
        put(&mut source, 12, 0.25f32.to_bits());
        put(&mut source, 75, 0.75f32.to_bits());
        source[79] = 1;
        let reference = reference_morph(&source, 2)?;
        assert_eq!(reference.len(), 2);
        assert_eq!((reference[0].frame, reference[0].value), (0, 0.25));
        assert_eq!((reference[1].frame, reference[1].value), (12, 0.75));

        let mut base = morph_table([2, 3], [0, 1]);
        put(&mut base, 12, reference[0].value.to_bits());
        put(&mut base, 54, reference[1].value.to_bits());
        let mut edit = base.clone();
        put(&mut edit, 63, 18);
        put(&mut edit, 75, 0.5f32.to_bits());
        let out = merge(&source, &base, &edit, 2, 17)?;
        assert_eq!(reference_morph(&out, 2)?, reference);
        assert_eq!(out[58], 1);
        assert_eq!(word(&out, 63)?, 18);
        assert_eq!(word(&out, 75)?, 0.5f32.to_bits());
        Ok(())
    }

    #[test]
    fn sparse_interleaved_ids_keep_links_selection_and_unedited_channels() -> Result<()> {
        let mut source = morph_table([97, 50], [1, 0]);
        put(&mut source, 4, u32::MAX);
        source[58] = 9;
        source[79] = 1;
        source[75] = 0x31; // A byte that is zero in both normalized versions.
        let base = morph_table([2, 3], [0, 1]);
        assert_eq!(merge(&source, &base, &base, 2, 17)?, source);
        let mut edit = base.clone();
        put(&mut edit, 54, 0.5f32.to_bits());
        let mut expected = source.clone();
        put(&mut expected, 75, 0.5f32.to_bits());
        assert_eq!(merge(&source, &base, &edit, 2, 17)?, expected);
        put(&mut edit, 42, 13);
        let mut moved = edit.clone();
        moved[79] = 9; // Channel 1 retains its original selection.
        assert_eq!(merge(&source, &base, &edit, 2, 17)?, moved);
        Ok(())
    }

    #[test]
    fn edits_preserve_selection_and_normalized_fields_across_row_types() -> Result<()> {
        for (width, selected, edited) in [
            (58, 56, 57), (17, 16, 12), (78, 77, 72), (37, 36, 32),
            (51, 50, 49), (34, 33, 12), (18, 17, 12),
        ] {
            let base = vec![0; width + 4];
            let mut edit = base.clone();
            edit[edited] = 1;
            let mut source = base.clone();
            source[selected] = 7;
            let mut expected = source.clone();
            expected[edited] = 1;
            assert_eq!(merge(&source, &base, &edit, 1, width)?, expected);
        }
        // Five IK flags and four parent slots give the same width as an
        // accessory. Only the switch layout is valid here.
        let base = vec![0; 51 + 4];
        let mut source = base.clone();
        source[13] = 3;
        source[22] = 27; // unused original bone word in a parent pair
        source[50] = 5;
        let mut edit = base.clone();
        edit[18] = 7;
        let mut expected = source.clone();
        expected[18] = 7;
        expected[22] = 0;
        assert_eq!(merge_switches(&source, &base, &edit, 1, 51, 5)?, expected);
        Ok(())
    }

    #[test]
    fn invalid_chain_or_incompatible_source_does_not_fall_back_to_new_rows() {
        let base = morph_table([2, 3], [0, 1]);
        let mut edit = base.clone();
        edit[12] = 1;
        for (at, value) in [(34, u32::MAX), (59, 2), (50, 2), (46, 1), (8, 0), (42, 30)] {
            let mut source = base.clone();
            put(&mut source, at, value);
            assert!(merge(&source, &base, &edit, 2, 17).is_err());
        }
        assert!(merge(&base, &base, &edit[..79], 2, 17).is_err());
        assert!(merge_switches(&base, &base, &edit, 1, usize::MAX, usize::MAX).is_err());
    }
}
