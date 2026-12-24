//! Stable, zero-based model indices for the expression CLI. Panel display order,
//! the UI language and internal suffixes for duplicate channels do not affect them.
use crate::model::Model;
use anyhow::{Result, anyhow, ensure};
use serde_json::{Value, json};

const PANELS: [&str; 5] = ["内部", "眉", "目", "口", "その他"];
const KINDS: [&str; 11] = [
    "グループ",
    "頂点",
    "ボーン",
    "UV",
    "追加UV1",
    "追加UV2",
    "追加UV3",
    "追加UV4",
    "材質",
    "フリップ",
    "インパルス",
];

fn label(table: &[&'static str], code: u8) -> &'static str {
    table.get(usize::from(code)).copied().unwrap_or("不明")
}

pub(crate) fn catalog(m: &Model) -> Value {
    let mut output = json!({ "model": m.name });
    output["morphs"] = Value::Array(
        m.morphs
            .iter()
            .enumerate()
            .map(|(index, morph)| {
                json!({
                    "index": index,
                    "name": m.face_source(index),
                    "englishName": morph.english_name,
                    "panel": morph.panel,
                    "panelName": label(&PANELS, morph.panel),
                    "kind": morph.kind,
                    "kindName": label(&KINDS, morph.kind),
                })
            })
            .collect(),
    );
    output
}

// Each group is ordered by preferred spelling, then by index within the model.
const SLOTS: [(u8, &[&str]); 5] = [
    (3, &["あ", "ア", "A", "a"]),
    (3, &["お", "オ", "O", "o"]),
    (2, &["まばたき", "瞬き", "Blink", "blink"]),
    (2, &["笑い", "笑顔", "Smile", "smile"]),
    (1, &["困る", "困り", "下", "Troubled", "troubled"]),
];

pub(crate) fn parse_indices(input: &str) -> Result<[usize; 5]> {
    let mut indices = [0; 5];
    ensure!(
        input.split(',').count() == indices.len(),
        "--morph-indices は「あ、お、まばたき、笑い、眉」の順に5つの番号をカンマで区切って指定してください。"
    );
    for (slot, field) in input.split(',').map(str::trim).enumerate() {
        // Match unsigned decimal syntax and the signed 32-bit range of the CLI.
        let index = field
            .parse::<i32>()
            .ok()
            .filter(|_| field.bytes().all(|c| c.is_ascii_digit()))
            .ok_or_else(|| {
                anyhow!(
                    "--morph-indices の {} 番目には0以上の整数が必要です。",
                    slot + 1
                )
            })? as usize;
        ensure!(
            !indices[..slot].contains(&index),
            "--morph-indices で番号 {index} が重複しています。"
        );
        indices[slot] = index;
    }
    Ok(indices)
}

/// Return the open mouth, rounded mouth, blink, smile and brow morphs, in order.
pub(crate) fn select(m: &Model, explicit: Option<[usize; 5]>) -> Result<[usize; 5]> {
    let mut selected = [0; 5];
    for (slot, (panel, names)) in SLOTS.into_iter().enumerate() {
        selected[slot] = if let Some(given) = explicit {
            let index = given[slot];
            let morph = m.morphs.get(index).ok_or_else(|| {
                anyhow!(
                    "--morph-indices の {} 番目の番号 {index} は範囲外です。--list-expressions で全{}件を確認してください。",
                    slot + 1,
                    m.morphs.len()
                )
            })?;
            ensure!(
                morph.panel == panel,
                "--morph-indices の {} 番目は「{}」を指定してください。番号 {index}「{}」は分類 {} です。",
                slot + 1,
                label(&PANELS, panel),
                m.face_source(index),
                morph.panel
            );
            index
        } else {
            names.iter().find_map(|&name| {
                (0..m.morphs.len()).find(|&index| {
                    m.morphs[index].panel == panel && m.face_source(index).trim() == name
                })
            }).or_else(|| match slot {
                2 => crate::presets::automatic_blink(m),
                _ => None,
            }).ok_or_else(|| anyhow!(
                "「{}」に {} がありません。--list-expressions で番号を確認し、--morph-indices で指定してください。",
                label(&PANELS, panel),
                names.join(" / ")
            ))?
        };
    }
    Ok(selected)
}
