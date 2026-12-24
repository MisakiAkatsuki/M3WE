//! A PMM copy starts from the user-selected original. Compare two encodings
//! made by the same writer, never the raw source against a normalized export.
use super::{Document, LIMIT, encode_with_layout, origin, rows, spans};
use crate::{motion, project, relink};
use anyhow::{Context, Result, ensure};
use std::{fs::File, io::Read, path::Path};

pub(crate) fn structure_changed(d: &Document) -> bool {
    let Some(reference) = d.pmm_view.origin.as_ref() else { return false };
    d.scene.actors.len() != reference.actors.len()
        || d.scene.actors.iter().zip(&reference.actors).any(|(actor, expected)| {
            !actor.model.actor_guid.as_deref().is_some_and(|id| id.eq_ignore_ascii_case(expected))
        })
}

pub(crate) fn check_copy(d: &Document) -> Result<()> {
    ensure!(d.scene.rig.standard(), "カメラやライトの追加設定、視線の追従を残すには .m3we で保存してください");
    ensure!(d.draft_count() == 0, "未登録の変更を登録または破棄してから複製してください");
    let reference = d.pmm_view.origin.as_ref()
        .context("元のPMM 0002形式の照合情報がありません。「プロジェクト PMM…」から新規に書き出してください")?;
    reference.validate()?;
    ensure!(
        !structure_changed(d),
        "モデルやアクセサリの構成が変わりました。「プロジェクト PMM…」から新規に書き出してください"
    );
    Ok(())
}

fn verified_bytes(path: &Path, expected: &str, limit: usize) -> Result<Vec<u8>> {
    let file = File::open(path).with_context(|| path.display().to_string())?;
    ensure!(file.metadata()?.len() <= limit as u64, "ファイルサイズが上限を超えています");
    let mut data = Vec::new();
    file.take(limit as u64 + 1).read_to_end(&mut data)?;
    ensure!(data.len() <= limit && origin::digest(&data)? == expected,
        "読み込み時と内容が異なります。元のファイルを選択してください　{}", path.display());
    Ok(data)
}

// Fresh export is allowed to synthesize a first key. A copy must not
// silently put back a deleted key or hold a moved key back to frame 0.
fn require_head(frame: Option<u32>, label: &str) -> Result<()> {
    ensure!(frame == Some(0),
        "「{label}」の 0 F キーがありません。0 F にキーを登録するか、「新規 PMM に書き出す」を使用してください");
    Ok(())
}

fn require_model_heads(source: &motion::Actor, edited: &motion::Actor) -> Result<()> {
    let model = &edited.model.name;
    if !source.accessory.is_empty() {
        return require_head(edited.accessory.first().map(|key| key.frame), model);
    }
    require_head(edited.motion.switches.first().map(|k| k.frame), &format!("{model} / 表示・IK"))?;
    for name in source.motion.bones.keys() {
        if edited.motion.bones.get(name).and_then(|keys| keys.first()).map(|k| k.frame) != Some(0) {
            return require_head(None, &format!("{model} / {name}"));
        }
    }
    for name in source.motion.faces.keys() {
        if edited.motion.faces.get(name).and_then(|keys| keys.first()).map(|k| k.frame) != Some(0) {
            return require_head(None, &format!("{model} / {name}"));
        }
    }
    Ok(())
}

// The preview can omit a broken external-parent relation. It must not be
// mistaken for an intentional release when reconstructing a switch track.
struct ParentMap([usize; 256]);

impl ParentMap {
    fn from_layout(layout: &spans::Layout) -> Self {
        let mut sizes = [0; 256];
        for m in &layout.models {
            sizes[usize::from(m.slot)] = m.bone_count;
        }
        Self(sizes)
    }

    fn validate(&self, owner: u8, pair: &[u8], label: &str) -> Result<()> {
        let id = i32::from_le_bytes(pair[..4].try_into()?);
        let bone = u32::from_le_bytes(pair[4..8].try_into()?);
        ensure!(matches!(id, -1 | -2)
            || (id != i32::from(owner) && self.0.get(id as usize).is_some_and(|&n| (bone as usize) < n)),
            "元の PMM の{label}を解決できません（モデル ID {id}、ボーン {bone}）。親を設定し直して新規 PMM に書き出してください");
        Ok(())
    }

    fn validate_switches(&self, m: &spans::Model, raw: &[u8]) -> Result<()> {
        if m.parent_count == 0 { return Ok(()); }
        // spans::parse validated the mandatory record, count and row widths.
        let width = 14 + m.ik_count + 8 * m.parent_count;
        let table = &raw[m.switches.clone()];
        let extras = table[width + 4..].chunks_exact(width + 4).map(|row| &row[4..]);
        for row in std::iter::once(&table[..width]).chain(extras) {
            for pair in row[13 + m.ik_count..width - 1].chunks_exact(8) {
                self.validate(m.slot, pair, "外部親キー")?;
            }
        }
        Ok(())
    }
}

pub(crate) fn write_copy(d: &Document, source: &Path, target: &Path) -> Result<()> {
    check_copy(d)?;
    let reference = d.pmm_view.origin.as_ref().unwrap();
    ensure!([source, target].iter().all(|p| p.extension().is_some_and(|s| s.eq_ignore_ascii_case("pmm"))),
        "元ファイルと複製先には .pmm を指定してください");
    let source = project::local(source, false)?.canonicalize()?;
    let dest = project::local(target, true)?;
    ensure!(!dest.try_exists()?, "元の PMM や既存ファイルには上書きできません。別の名前を指定してください");
    let root = source.parent().context("元の PMM の保存場所を確認してください")?;
    ensure!(dest.parent().context("複製先を確認してください")?.canonicalize()? == root,
        "素材の参照を保つため、元の PMM と同じフォルダーに保存してください");
    let raw = verified_bytes(&source, &reference.digest, LIMIT)?;
    let layout = spans::parse(&raw)?;
    let parents = ParentMap::from_layout(&layout);
    for m in &layout.models {
        for entry in raw[m.switch_live.start + m.ik_count..m.switch_live.end].chunks_exact(16) {
            parents.validate(m.slot, &entry[8..], "現在の外部親")?;
        }
    }
    let mut choices = relink::Choices::default();
    let mut selected = vec![false; d.scene.actors.len()];
    if let Some(assets) = &reference.selected {
        for (id, hash) in assets {
            let slot = reference.actors.iter().position(|v| v.eq_ignore_ascii_case(id))
                .context("再指定したモデルが見つかりません")?;
            let file = project::local(&d.scene.actors[slot].model.path, false)?;
            verified_bytes(&file, hash, 256 * 1024 * 1024)
                .context("再指定した素材を照合できません")?;
            choices.reconnect(slot, file);
            selected[slot] = true;
        }
    }
    let (original, settings) = motion::decode_pmm(&source, &raw, &choices, Some(reference.media_slots()))
        .context("元の PMM の内容を確認できません")?;
    ensure!(original.actors.len() == d.scene.actors.len(), "元の PMM とモデル数が異なります");
    require_head(d.scene.camera.first().map(|k| k.frame), "カメラ")?;
    require_head(d.scene.lights.first().map(|k| k.frame), "ライト")?;
    if !original.shadows.is_empty() {
        require_head(d.scene.shadows.first().map(|k| k.frame), "セルフ影")?;
    }
    for (actor, edited) in original.actors.iter().zip(&d.scene.actors) {
        ensure!(actor.accessory.is_empty() == edited.accessory.is_empty()
            && actor.model.path.canonicalize()? == edited.model.path.canonicalize()?,
            "モデルまたはアクセサリが差し替えられています。「新規 PMM に書き出す」を使用してください");
        if actor.accessory.is_empty() {
            super::validate_model(edited, &actor.model)?;
        }
        require_model_heads(actor, edited)?;
    }
    let before = Document::from_open(&source, original, settings)?;
    // Keep the original playback stop in the comparison image. Otherwise
    // normalization would conceal the change when only the stop is shorter.
    let baseline = encode_with_layout(&before, None, Some((&raw, &layout)), before.last)?;
    let new_duration = (before.scene.end != d.scene.end).then_some(d.scene.end);
    drop(before);
    let changed = encode_with_layout(d, Some(root), Some((&raw, &layout)), d.scene.end)?;
    let bytes = if baseline == changed && new_duration.is_none() && !selected.contains(&true) {
        raw
    } else {
        let result = combine(&raw, &layout, &baseline, &changed, &selected, &parents, new_duration)?;
        ensure!(result.len() <= LIMIT, "複製する PMM の容量が上限を超えています");
        spans::parse(&result).context("複製する PMM の構造を確認できません")?;
        result
    };
    project::write_new_bytes(&dest, &bytes)
        .with_context(|| format!("PMM を複製できません　{}", dest.display()))
}

// Preserve original bits for unchanged fields, including noncanonical true
// values, zero padding, raw Shift-JIS paths and unregistered transforms.
#[derive(Clone, Copy)]
struct Part<'a> {
    raw: &'a [u8],
    before: &'a [u8],
    after: &'a [u8],
}

fn combine(
    raw: &[u8], orig: &spans::Layout, base: &[u8], edit: &[u8], selected: &[bool],
    parents: &ParentMap,
    new_duration: Option<u32>,
) -> Result<Vec<u8>> {
    let prev = spans::parse(base)?;
    let next = spans::parse(edit)?;
    for l in [&prev, &next] {
        ensure!(orig.models.len() == l.models.len() && orig.accessories.len() == l.accessories.len(),
            "元の PMM のモデル構成と一致しません");
    }
    ensure!(selected.len() == orig.models.len() + orig.accessories.len(), "再指定情報が不正です");
    let mut out = Vec::with_capacity(raw.len());
    macro_rules! part {
        ($f:ident) => { part!(orig, prev, next, $f) };
        ($o:ident, $p:ident, $n:ident, $f:ident) => {
            Part {
                raw: &raw[$o.$f.clone()], before: &base[$p.$f.clone()], after: &edit[$n.$f.clone()],
            }
        };
    }
    part!(header).fields(&mut out, &[30, 4, 4, 4, 4, 1, 1, 1, 1, 1, 1, 1, 1, 1])?;
    for (i, o) in orig.models.iter().enumerate() {
        let (p, n) = (&prev.models[i], &next.models[i]);
        ensure!(o.slot == p.slot && p.slot == n.slot
            && o.bone_count == n.bone_count && o.face_count == n.face_count
            && o.ik_count == n.ik_count && o.parent_count == n.parent_count,
            "モデル {} のボーン・表情・IK・外部親の構成が変わりました", i + 1);
        ensure!(raw[o.channels.clone()] == base[p.channels.clone()]
            && base[p.channels.clone()] == edit[n.channels.clone()],
            "モデル {} のボーン・表情の名前または順番が元の PMM と一致しません。新規 PMM に書き出してください", i + 1);
        out.extend_from_slice(&raw[o.header.start..o.path.start]);
        out.extend_from_slice(if selected[i] { &edit[n.path.clone()] } else { &raw[o.path.clone()] });
        out.extend_from_slice(&raw[o.path.end..o.ui.start]);
        // Display group lists can have a different size after importing
        // into a different editor. Never replace their layout or selection.
        let ui = part!(o, p, n, ui);
        ui.section(0, 2)?.fields(&mut out, &[1, 1])?;
        out.extend_from_slice(&ui.raw[2..ui.raw.len() - 4]);
        if let Some(end) = new_duration {
            out.extend_from_slice(&end.to_le_bytes());
        } else if ui.before.last_chunk::<4>() != ui.after.last_chunk::<4>() {
            out.extend_from_slice(&ui.after[ui.after.len() - 4..]);
        } else {
            out.extend_from_slice(&ui.raw[ui.raw.len() - 4..]);
        }
        part!(o, p, n, bones).keys(&mut out, o.bone_count, 58, None)?;
        part!(o, p, n, faces).keys(&mut out, o.face_count, 17, None)?;
        let switches = part!(o, p, n, switches);
        if switches.before != switches.after {
            parents.validate_switches(o, raw)?;
        }
        switches.keys(&mut out, 1, 14 + o.ik_count + 8 * o.parent_count, Some(o.ik_count))?;
        part!(o, p, n, bone_live).fields(&mut out, &[4, 4, 4, 16, 1, 1, 1])?;
        part!(o, p, n, face_live).fields(&mut out, &[4])?;
        let links = part!(o, p, n, switch_live);
        links.section(0, o.ik_count)?.fields(&mut out, &[1])?;
        links.section(o.ik_count, o.switch_live.len())?.fields(&mut out, &[4, 4, 8])?;
        part!(o, p, n, surface).fields(&mut out, &[1, 4, 1, 1])?;
    }
    part!(camera_keys).keys(&mut out, 1, 78, None)?;
    part!(camera_live).fields(&mut out, &[4, 4, 4, 8, 4, 4, 4, 4, 1])?;
    part!(light_keys).keys(&mut out, 1, 37, None)?;
    part!(light_live).fields(&mut out, &[4])?;
    let header = part!(accessory_header);
    header.section(0, 5)?.fields(&mut out, &[1, 4])?;
    out.extend_from_slice(&header.raw[5..]);
    for (i, o) in orig.accessories.iter().enumerate() {
        let (p, n) = (&prev.accessories[i], &next.accessories[i]);
        ensure!(o.slot == p.slot && p.slot == n.slot, "アクセサリの番号が一致しません");
        out.extend_from_slice(&raw[o.header.start..o.path.start]);
        let changed = selected[orig.models.len() + i];
        out.extend_from_slice(if changed { &edit[n.path.clone()] } else { &raw[o.path.clone()] });
        let rank = o.header.len() - 1;
        part!(o, p, n, header).section(rank, rank + 1)?.fields(&mut out, &[1])?;
        part!(o, p, n, keys).keys(&mut out, 1, 51, None)?;
        part!(o, p, n, live).fields(&mut out, &[1, 8, 4, 4, 4, 4, 4, 4, 4, 1, 1])?;
    }
    let playback = part!(playback);
    let focus_changed = playback.before[16] != playback.after[16];
    playback.fields(&mut out, &[4, 4, 4, 4, 1, 1, 1, 1, 4, 4])?;
    part!(audio).fields(&mut out, &[257])?;
    part!(video).plate(&mut out, 4)?;
    part!(image).plate(&mut out, 1)?;
    part!(settings).fields(&mut out, &[1, 1, 1, 4, 4, 4, 4, 1, 1])?;
    part!(gravity_live).fields(&mut out, &[4, 4, 4, 4, 4, 1])?;
    part!(gravity_keys).keys(&mut out, 1, 34, None)?;
    part!(shadow_live).fields(&mut out, &[1, 4])?;
    part!(shadow_keys).keys(&mut out, 1, 18, None)?;
    part!(pmd_color).fields(&mut out, &[4])?;
    if !orig.editor.is_empty() {
        let editor = part!(editor);
        editor.section(0, 1)?.fields(&mut out, &[1])?;
        // The 4x4 work-view transform belongs to the old model/bone. Both
        // canonical images use identity, so a field-wise diff alone would
        // retain the stale transform. Model and bone 0 share the same IDs.
        let target = editor.section(1, 73)?;
        if focus_changed || target.before[..8] != target.after[..8] {
            out.extend_from_slice(target.after);
        } else {
            out.extend_from_slice(target.raw);
        }
        editor.section(73, 80)?.fields(&mut out, &[1, 1, 1, 4])?;
    } else {
        ensure!(!focus_changed && base[prev.editor.start..prev.editor.end - 4] == edit[next.editor.start..next.editor.end - 4],
            "元の PMM には編集視点の保存欄がありません。新規 PMM に書き出してください");
    }
    // A legacy extension may have a different order, a zero presence byte or
    // application-specific records. M3WE does not edit these.
    out.extend_from_slice(&raw[orig.extension.start..]);
    Ok(out)
}

impl Part<'_> {
    fn plate(self, out: &mut Vec<u8>, state_width: usize) -> Result<()> {
        // A skipped source can still contain arbitrary offsets and a 64/65
        // movie state. Never attach them to newly selected media, even when
        // its values match the normalized defaults for an empty layer.
        let path = 12..268;
        if self.before[path.clone()] != self.after[path] {
            self.fields(out, &[268 + state_width])
        } else {
            self.fields(out, &[4, 4, 4, 256, state_width])
        }
    }

    fn section(&self, start: usize, end: usize) -> Result<Part<'_>> {
        let span = start..end;
        Ok(Part {
            raw: self.raw.get(span.clone()).context("元の PMM の設定範囲が不正です")?,
            before: self.before.get(span.clone()).context("読み込み時の設定範囲が不正です")?,
            after: self.after.get(span).context("編集中の設定範囲が不正です")?,
        })
    }
    fn fields(self, out: &mut Vec<u8>, widths: &[usize]) -> Result<()> {
        if self.before == self.after {
            out.extend_from_slice(self.raw);
            return Ok(());
        }
        let stride: usize = widths.iter().sum();
        ensure!(stride != 0 && self.raw.len() == self.after.len()
            && self.raw.len() == self.before.len() && self.raw.len() % stride == 0,
            "元の PMM に対応する設定欄がありません。新規 PMM に書き出してください");
        let mut offset = 0;
        for _ in 0..self.raw.len() / stride {
            for &width in widths {
                let span = offset..offset + width;
                let source = if self.before[span.clone()] == self.after[span.clone()] {
                    self.raw
                } else {
                    self.after
                };
                out.extend_from_slice(&source[span]);
                offset += width;
            }
        }
        Ok(())
    }

    fn keys(self, out: &mut Vec<u8>, channels: usize, width: usize, ik: Option<usize>) -> Result<()> {
        if self.before == self.after {
            out.extend_from_slice(self.raw);
        } else {
            ensure!(!self.raw.is_empty(), "元の PMM にこのキーフレーム欄がありません");
            let changed = match ik {
                Some(n) => rows::merge_switches(self.raw, self.before, self.after, channels, width, n)?,
                None => rows::merge(self.raw, self.before, self.after, channels, width)?,
            };
            out.extend_from_slice(&changed);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn pmm_changed_media_replaces_stale_offsets_and_disabled_movie_state() -> Result<()> {
        let doc = Document::new(crate::scene::blank(), None);
        let base = super::super::encode_project(&doc)?;
        let layout = spans::parse(&base)?;
        let parents = ParentMap::from_layout(&layout);
        let mut source = base.clone();
        source[layout.video.start..layout.video.start + 4].copy_from_slice(&999i32.to_le_bytes());
        source[layout.video.end - 4..layout.video.end].copy_from_slice(&65u32.to_le_bytes());
        source[layout.image.start + 8..layout.image.start + 12].copy_from_slice(&2.5f32.to_le_bytes());
        source[layout.image.end - 1] = 1;
        let mut edit = base.clone();
        edit[layout.playback.start] = 12;
        let copy = |edit: &[u8]| combine(&source, &layout, &base, edit, &[], &parents, None);
        assert_eq!(copy(&edit)?[layout.media.clone()], source[layout.media.clone()]);
        edit[layout.video.start + 12..layout.video.start + 20].copy_from_slice(b"test.avi");
        let video = copy(&edit)?;
        assert_eq!(video[layout.video.clone()], edit[layout.video.clone()]);
        assert_eq!(video[layout.image.clone()], source[layout.image.clone()]);
        edit[layout.image.start + 12..layout.image.start + 20].copy_from_slice(b"test.png");
        assert_eq!(copy(&edit)?[layout.media.clone()], edit[layout.media.clone()]);
        Ok(())
    }

    #[test]
    fn pmm_work_view_resets_the_matrix_only_when_the_target_changes() -> Result<()> {
        let doc = Document::new(crate::scene::blank(), None);
        let mut base = super::super::encode_project(&doc)?;
        let layout = spans::parse(&base)?;
        let focus = layout.playback.start + 16;
        let target = layout.editor.start + 1;
        let matrix = target + 8..target + 72;
        // Model 0 and its first bone have the same ID pair but distinct focus modes.
        base[focus] = 1;
        base[target..target + 8].fill(0);
        let mut source = base.clone();
        source[matrix.start + 48..matrix.start + 52].copy_from_slice(&7.5f32.to_le_bytes());
        source[layout.editor.start + 74] = 17;
        let parents = ParentMap::from_layout(&layout);
        let copy = |edit: &[u8]| combine(&source, &layout, &base, edit, &[], &parents, None);
        let mut edit = base.clone();
        edit[layout.editor.start + 73] ^= 1;
        let saved = copy(&edit)?;
        assert_eq!(saved[matrix.clone()], source[matrix.clone()]);
        for (mode, owner, bone) in [(2, 0i32, 0i32), (1, 2, 0), (2, 0, 3), (0, -1, 0)] {
            edit[focus] = mode;
            edit[target..target + 4].copy_from_slice(&owner.to_le_bytes());
            edit[target + 4..target + 8].copy_from_slice(&bone.to_le_bytes());
            let saved = copy(&edit)?;
            assert_eq!(saved[focus], mode);
            assert_eq!(saved[target..matrix.end], edit[target..matrix.end]);
            assert_eq!(saved[layout.editor.start + 74], 17);
        }
        Ok(())
    }

    #[test]
    fn pmm_in_point_without_out_point_uses_the_last_authored_frame() -> Result<()> {
        let mut scene = crate::scene::blank();
        scene.camera = vec![motion::CameraKey {
            fov: 30., curves: [crate::scene::LINE; 6], ..Default::default()
        }];
        scene.shadows = vec![motion::ShadowKey { frame: 96, mode: 1, distance: 0.02 }];
        let doc = Document::new(scene, None);
        let mut bytes = super::super::encode_project(&doc)?;
        let end = spans::parse(&bytes)?.playback.end;
        let mut read = |start: i32, stop: i32| {
            bytes[end - 8..end - 4].copy_from_slice(&start.to_le_bytes());
            bytes[end - 4..end].copy_from_slice(&stop.to_le_bytes());
            motion::decode_pmm(Path::new(r"C:\Shots\range.pmm"), &bytes,
                &relink::Choices::default(), Some([false; 3]))
        };
        for stop in [0, -1] {
            let (scene, settings) = read(12, stop)?;
            assert_eq!((scene.end, settings.range), (96, Some((12, 96))));
        }
        let (scene, settings) = read(120, 0)?;
        assert_eq!((scene.end, settings.range), (120, Some((120, 120))));
        let (_, settings) = read(60, 40)?;
        assert_eq!(settings.range, None);
        assert!(settings.warnings.iter().any(|w| w.contains("再生範囲")));
        Ok(())
    }

    #[test]
    fn short_preview_stop_is_local_to_the_editor_for_new_and_copied_pmm() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("M3WE-PmmRange-{}", crate::project::guid()?));
        fs::create_dir(&dir)?;
        let source = dir.join("short.pmm");
        let fresh = dir.join("fresh.pmm");
        let copy = dir.join("copy.pmm");
        let mut d = Document::new(crate::scene::blank(), None);
        d.scene.end = 120;
        d.start = 12;
        d.last = 60;
        d.frame = 24;
        super::super::write(&d, &fresh)?;
        let opened = Document::open(&fresh)?;
        assert_eq!((opened.scene.end, opened.start, opened.last, opened.frame), (120, 12, 120, 24));
        assert_eq!((d.start, d.last, d.frame), (12, 60, 24));
        // A PMM made elsewhere can have an out point shorter than the
        // duration indicated by its last light, shadow or camera key.
        d.scene.camera = vec![motion::CameraKey {
            frame: 120, fov: 30., curves: [crate::scene::LINE; 6], ..Default::default()
        }];
        let raw = encode_with_layout(&d, None, None, d.last)?;
        fs::write(&source, &raw)?;
        let short = Document::open(&source)?;
        assert_eq!((short.scene.end, short.start, short.last), (120, 12, 60));
        write_copy(&short, &source, &copy)?;
        let restored = Document::open(&copy)?;
        assert_eq!((restored.scene.end, restored.start, restored.last), (120, 12, 120));
        assert_eq!((short.start, short.last), (12, 60));
        let mut expected = raw.clone();
        let end = spans::parse(&raw)?.playback.end;
        expected[end - 4..end].copy_from_slice(&120u32.to_le_bytes());
        assert_eq!(fs::read(&copy)?, expected);
        assert_eq!(fs::read(&source)?, raw);
        for file in [fresh, copy, source] { fs::remove_file(file)?; }
        fs::remove_dir(dir)?;
        Ok(())
    }

    #[test]
    fn changed_pmm_actor_identity_rebuilds_without_stale_view_settings() -> Result<()> {
        let mut d = Document::new(crate::scene::blank(), None);
        d.english_ui = false;
        d.scene.actors.push(motion::Actor {
            model: Default::default(),
            motion: Default::default(),
            accessory: Vec::new(),
        });
        d.pmm_view.origin = Some(origin::Reference::capture(
            Path::new(r"C:\Shots\cut.pmm"), b"original", &mut d.scene.actors,
            &d.output, &Default::default(),
        )?);
        assert!(!structure_changed(&d));
        d.scene.actors[0].model.actor_guid = Some(crate::project::guid()?);
        assert!(structure_changed(&d));
        assert_eq!(crate::locations::pmm_name(&d), "cut_構成変更.pmm");
        d.english_ui = true;
        assert_eq!(crate::locations::pmm_name(&d), "cut_rebuilt.pmm");
        d.scene.actors.clear();
        d.pmm_view.panel_width = 444;
        assert!(check_copy(&d).is_err());
        let raw = super::super::encode_project(&d)?;
        assert_eq!(u32::from_le_bytes(raw[38..42].try_into()?), super::super::View::default().panel_width);
        assert_eq!(d.pmm_view.panel_width, 444);
        assert!(d.pmm_view.origin.is_some());
        Ok(())
    }

    #[test]
    fn pmm_copy_keeps_original_flags_and_trailer_when_camera_changes() -> Result<()> {
        let mut scene = crate::scene::blank();
        scene.camera = vec![motion::CameraKey {
            distance: -40.,
            fov: 27.,
            perspective: true,
            curves: [crate::scene::LINE; 6],
            ..Default::default()
        }];
        let mut raw = super::super::encode_project(&Document::new(scene, None))?;
        let layout = spans::parse(&raw)?;
        raw[layout.camera_keys.start + 77] = 1;
        raw.extend_from_slice(b"private-settings");
        let dir = std::env::temp_dir().join(format!("M3WE-PmmCopy-{}-{}",
            std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_nanos()));
        fs::create_dir(&dir)?;
        let source = dir.join("source.pmm");
        let same = dir.join("same.pmm");
        let copy = dir.join("copy.pmm");
        fs::write(&source, &raw)?;
        let mut doc = Document::open(&source)?;
        assert!(write_copy(&doc, &source, &source).is_err());
        write_copy(&doc, &source, &same)?;
        assert_eq!(fs::read(&same)?, raw);
        doc.scene.camera[0].distance = -52.;
        write_copy(&doc, &source, &copy)?;
        let saved = fs::read(&copy)?;
        assert_eq!(saved[layout.camera_keys.start + 77], 1);
        assert!(saved.ends_with(b"private-settings"));
        assert_eq!(Document::open(&copy)?.scene.camera[0].distance, -52.);
        assert!(write_copy(&doc, &copy, &dir.join("mismatch.pmm")).is_err());
        let missing = dir.join("missing.pmm");
        doc.scene.camera[0].frame = 2;
        assert!(write_copy(&doc, &source, &missing).unwrap_err().to_string().contains("0 F"));
        assert!(!missing.exists());
        let broken = dir.join("unknown-parent.pmm");
        let mut unresolved = raw.clone();
        unresolved[layout.camera_keys.start + 40..layout.camera_keys.start + 44]
            .copy_from_slice(&73i32.to_le_bytes());
        fs::write(&broken, unresolved)?;
        let preview = Document::open(&broken)?;
        assert_eq!(preview.scene.camera[0].parent, None);
        let err = write_copy(&preview, &broken, &missing).unwrap_err();
        assert!(format!("{err:#}").contains("モデル ID 73"));
        assert!(!missing.exists());
        assert_eq!(fs::read(&source)?, raw);
        for path in [same, copy, broken, source] {
            fs::remove_file(path)?;
        }
        fs::remove_dir(dir)?;
        Ok(())
    }
}
