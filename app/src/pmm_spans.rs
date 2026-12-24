//! Physical PMM 0002 sections for lossless copying. All ranges are absolute,
//! half-open byte offsets in the supplied buffer. No paths are dereferenced.
//! Key tables are indivisible: extra rows can be in a different physical
//! order than their links. The motion reader checks the links and values.
use anyhow::{Context, Result, ensure};
use std::ops::Range;

type Span = Range<usize>;

#[derive(Debug)]
pub(super) struct Model {
    pub slot: u8,
    pub all: Span,
    /// Includes the slot, names, path, channel layout and UI state.
    pub header: Span,
    pub path: Span,
    pub channels: Span,
    pub bone_count: usize,
    pub face_count: usize,
    pub ik_count: usize,
    pub parent_count: usize,
    /// Four-byte channel IDs only, excluding each list's count.
    pub ik_ids: Span,
    pub parent_ids: Span,
    pub ui: Span,
    pub bones: Span,
    pub faces: Span,
    pub switches: Span,
    pub live: Span,
    pub bone_live: Span,
    pub face_live: Span,
    pub switch_live: Span,
    pub surface: Span,
}

#[derive(Debug)]
pub(super) struct Accessory {
    pub slot: u8,
    pub all: Span,
    /// Includes the slot, name, path and drawing rank.
    pub header: Span,
    pub path: Span,
    pub keys: Span,
    /// The last byte is the additive blending flag.
    pub live: Span,
}

#[derive(Debug)]
pub(super) struct Layout {
    pub header: Span,
    pub models: Vec<Model>,
    pub camera: Span,
    pub camera_keys: Span,
    pub camera_live: Span,
    pub light: Span,
    pub light_keys: Span,
    pub light_live: Span,
    pub accessory_header: Span,
    pub accessories: Vec<Accessory>,
    pub playback: Span,
    // Older files may end at playback. Absent ranges are empty at EOF.
    pub media: Span,
    pub audio: Span,
    pub video: Span,
    pub image: Span,
    /// Display flags, frame rate, screen mode, accessory split, ground
    /// brightness and opacity, and the physics mode.
    pub settings: Span,
    pub gravity: Span,
    pub gravity_live: Span,
    pub gravity_keys: Span,
    pub shadow: Span,
    pub shadow_live: Span,
    pub shadow_keys: Span,
    pub view: Span,
    pub pmd_color: Span,
    pub editor: Span,
    pub extension: Span,
    pub unknown: Span,
}

struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
    remaining_keys: usize,
}

impl Reader<'_> {
    fn left(&self) -> usize {
        self.bytes.len() - self.pos
    }

    fn take(&mut self, n: usize) -> Result<Span> {
        ensure!(n <= self.left(), "PMM のデータが途中で切れています（位置 {}）", self.pos);
        let start = self.pos;
        self.pos += n;
        Ok(start..self.pos)
    }

    fn byte(&mut self) -> Result<u8> {
        let range = self.take(1)?;
        Ok(self.bytes[range.start])
    }

    fn word(&mut self) -> Result<usize> {
        let range = self.take(4)?;
        Ok(u32::from_le_bytes(self.bytes[range].try_into()?) as usize)
    }

    fn count(&mut self) -> Result<usize> {
        let n = self.word()?;
        ensure!(n <= 65_535, "PMM のモデルの項目数が上限を超えています");
        Ok(n)
    }

    fn label(&mut self) -> Result<()> {
        let len = self.byte()?;
        self.take(len as usize)?;
        Ok(())
    }

    fn names(&mut self) -> Result<usize> {
        let count = self.count()?;
        for _ in 0..count {
            self.label()?;
        }
        Ok(count)
    }

    fn array(&mut self, count: usize, stride: usize) -> Result<Span> {
        self.take(count.checked_mul(stride).context("PMM のデータ長が不正です")?)
    }

    /// A head for each channel, one shared count, then indexed records.
    /// Account for IK switches with the same weight as the PMM encoder.
    fn keys(&mut self, heads: usize, stride: usize, weight: usize) -> Result<Span> {
        let start = self.pos;
        let limit = self.remaining_keys / weight;
        ensure!(heads <= limit, "PMM のキー数が上限を超えています");
        self.array(heads, stride)?;
        let extra = self.word()?;
        ensure!(extra <= limit - heads, "PMM のキー数が上限を超えています");
        self.array(extra, stride + 4)?;
        self.remaining_keys -= (heads + extra) * weight;
        Ok(start..self.pos)
    }

    fn model(&mut self) -> Result<Model> {
        let start = self.pos;
        let slot = self.byte()?;
        self.label()?;
        self.label()?;
        let path = self.take(256)?;
        self.take(1)?; // display frame count
        let channel_start = self.pos;
        let bone_count = self.names()?;
        let face_count = self.names()?;
        let ik = self.count()?;
        let ik_start = self.pos;
        for _ in 0..ik {
            ensure!(self.word()? < bone_count, "PMM の IK の参照先が不正です");
        }
        let ik_ids = ik_start..self.pos;
        let parents = self.count()?;
        let parent_ids = self.array(parents, 4)?;
        let channels = channel_start..self.pos;
        let ui_start = self.pos;
        self.take(2 + 5 * 4)?; // drawing rank, visibility, selected channels
        let rows = self.byte()? as usize;
        self.take(rows + 8)?; // expansion flags, scroll and duration
        let ui = ui_start..self.pos;
        let header = start..self.pos;
        let bones = self.keys(bone_count, 58, 1)?;
        let faces = self.keys(face_count, 17, 1)?;
        let switches = self.keys(1, 14 + ik + 8 * parents, 1 + ik)?;
        let bone_live = self.array(bone_count, 31)?;
        let face_live = self.array(face_count, 4)?;
        let switch_live = self.take(ik + 16 * parents)?;
        let live = bone_live.start..switch_live.end;
        let surface = self.take(7)?;
        Ok(Model {
            slot, all: start..self.pos, header, path, channels, ui, bones, faces, switches,
            bone_count, face_count, ik_count: ik, parent_count: parents, ik_ids, parent_ids,
            live, bone_live, face_live, switch_live, surface,
        })
    }

    fn accessory(&mut self) -> Result<Accessory> {
        let start = self.pos;
        let slot = self.byte()?;
        self.take(100)?;
        let path = self.take(256)?;
        self.take(1)?;
        let header = start..self.pos;
        let keys = self.keys(1, 51, 1)?;
        let live = self.take(38 + 1)?;
        Ok(Accessory { slot, all: start..self.pos, header, path, keys, live })
    }
}

pub(super) fn parse(bytes: &[u8]) -> Result<Layout> {
    ensure!(bytes.len() <= super::LIMIT, "PMM の容量が上限を超えています");
    let mut r = Reader { bytes, pos: 0, remaining_keys: super::MAX_KEYS };
    let signature = r.take(30)?;
    ensure!(
        bytes[signature].starts_with(b"Polygon Movie maker 0002\0"),
        "複製保存には PMM 0002 が必要です"
    );
    for _ in 0..2 {
        ensure!((1..=8192).contains(&r.word()?), "PMM の画像サイズが不正です");
    }
    r.take(4 + 4 + 1 + 6 + 1)?; // panel width, FOV, camera, panes, selected model
    let count = r.byte()? as usize;
    let header = 0..r.pos;
    let mut models = Vec::with_capacity(count);
    let mut slots = [false; 256];
    for i in 0..count {
        let model = r.model().with_context(|| format!("PMM モデル {}", i + 1))?;
        let id = model.slot as usize;
        ensure!(!slots[id], "PMM のモデル番号が重複しています");
        slots[id] = true;
        models.push(model);
    }
    let camera_keys = r.keys(1, 78, 1).context("PMM カメラ")?;
    let camera_live = r.take(37)?;
    let camera = camera_keys.start..camera_live.end;
    let light_keys = r.keys(1, 37, 1).context("PMM 照明")?;
    let light_live = r.take(24)?;
    let light = light_keys.start..light_live.end;
    let start = r.pos;
    r.take(1 + 4)?;
    let props = r.byte()? as usize;
    r.array(props, 100)?;
    let accessory_header = start..r.pos;
    let mut accessories = Vec::with_capacity(props);
    for i in 0..props {
        accessories.push(r.accessory().with_context(|| format!("PMM アクセサリ {}", i + 1))?);
    }
    let playback = r.take(28)?;
    // PMM 0002 before the optional media section may end right here.
    // Once the section begins, all fields through the shadow table are required.
    let has_media = r.left() > 0;
    let audio = r.take(if has_media { 1 + 256 } else { 0 })?;
    let video = r.take(if has_media { 12 + 256 + 4 } else { 0 })?;
    let image = r.take(if has_media { 12 + 256 + 1 } else { 0 })?;
    let media = audio.start..image.end;
    let settings = r.take(if has_media { 3 + 4 * 4 + 2 } else { 0 })?;
    let gravity_live = r.take(if has_media { 21 } else { 0 })?;
    let gravity_keys = if has_media {
        r.keys(1, 34, 1).context("PMM 重力")?
    } else {
        r.pos..r.pos
    };
    let gravity = gravity_live.start..gravity_keys.end;
    let shadow_live = r.take(if has_media { 5 } else { 0 })?;
    let shadow_keys = if has_media {
        r.keys(1, 18, 1).context("PMM セルフ影")?
    } else {
        r.pos..r.pos
    };
    let shadow = shadow_live.start..shadow_keys.end;
    // Follow open_pmm_with's exact optional-section boundaries. In particular
    // a short tail following RGB is opaque, not a partial editor matrix.
    let pmd_color = r.take(if r.left() > 0 { 12 } else { 0 })?;
    let editor = r.take(if r.left() >= 80 { 80 } else { 0 })?;
    let extension_start = r.pos;
    if !editor.is_empty() && r.left() > 0 && r.byte()? != 0 {
        r.array(count, 5)?;
    }
    let extension = extension_start..r.pos;
    let view = pmd_color.start..r.pos;
    let unknown = r.pos..bytes.len();
    Ok(Layout {
        header, models, camera, camera_keys, camera_live, light, light_keys, light_live,
        accessory_header, accessories, playback, media, audio, video, image, settings,
        gravity, gravity_live, gravity_keys, shadow, shadow_live, shadow_keys, view,
        pmd_color, editor, extension, unknown,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blank() -> Result<Vec<u8>> {
        let doc = crate::edit::Document::new(crate::scene::blank(), None);
        super::super::encode_project(&doc)
    }

    #[test]
    fn spans_cover_export_and_preserve_opaque_trailer() -> Result<()> {
        let mut bytes = blank()?;
        let end = bytes.len();
        bytes.extend_from_slice(b"future data");
        let l = parse(&bytes)?;
        assert_eq!(l.header, 0..55);
        assert!(l.models.is_empty() && l.accessories.is_empty());
        let mut pos = 0;
        for part in [
            &l.header, &l.camera, &l.light, &l.accessory_header, &l.playback, &l.media,
            &l.settings, &l.gravity, &l.shadow, &l.view, &l.unknown,
        ] {
            assert_eq!(part.start, pos);
            pos = part.end;
        }
        assert_eq!(pos, bytes.len());
        assert_eq!(l.unknown, end..bytes.len());
        assert_eq!(&bytes[l.unknown], b"future data");
        assert_eq!(l.camera_live.len(), 37);
        assert_eq!(l.light_live.len(), 24);
        assert_eq!((l.audio.len(), l.video.len(), l.image.len()), (257, 272, 269));
        assert_eq!((l.settings.len(), l.gravity_live.len(), l.shadow_live.len()), (21, 21, 5));
        assert_eq!((l.pmd_color.len(), l.editor.len(), l.extension.len()), (12, 80, 1));
        let early = parse(&bytes[..l.playback.end])?;
        assert!(early.media.is_empty() && early.view.is_empty() && early.unknown.is_empty());
        let rgb_only = parse(&bytes[..l.pmd_color.end + 3])?;
        assert!(rgb_only.editor.is_empty());
        assert_eq!(rgb_only.unknown.len(), 3);
        Ok(())
    }

    #[test]
    fn spans_track_slots_variable_headers_and_separate_live_values() -> Result<()> {
        let blank = blank()?;
        let base = parse(&blank)?;
        let mut bytes = blank[base.header].to_vec();
        bytes[54] = 1;
        let model_start = bytes.len();
        bytes.extend([7, 1, b'A', 0]); // slot, two labels
        bytes.extend([0; 256]); // path
        bytes.push(2); // display count
        for name in [b'B', b'F'] {
            bytes.extend(1u32.to_le_bytes());
            bytes.extend([1, name]);
        }
        for id in [0u32, u32::MAX] {
            bytes.extend(1u32.to_le_bytes());
            bytes.extend(id.to_le_bytes());
        }
        bytes.extend([0; 22]);
        bytes.extend([2, 1, 0]); // two rows with distinct expansion flags
        bytes.extend([0; 8]);
        let first_bone = bytes.len();
        bytes.extend([0; 58]);
        bytes[first_bone + 8] = 9; // next record has sparse ID 9
        bytes.extend(1u32.to_le_bytes());
        bytes.extend(9u32.to_le_bytes());
        bytes.extend(12u32.to_le_bytes());
        bytes.extend([0; 54]);
        bytes.extend([0; 17 + 4]); // morph table
        bytes.extend([0; 14 + 1 + 8 + 4]); // visibility, IK and external parent table
        bytes.extend([1; 31 + 4 + 1 + 16]); // live pose
        bytes.extend([2; 7]); // surface
        let model_end = bytes.len();
        bytes.extend(&blank[base.camera.start..base.accessory_header.end - 1]);
        bytes.push(1);
        bytes.extend([0; 100]);
        let prop_start = bytes.len();
        bytes.push(4);
        bytes.extend([0; 100 + 256 + 1]);
        bytes.extend([0; 51 + 4]);
        bytes.extend([3; 39]);
        let prop_end = bytes.len();
        bytes.extend(&blank[base.playback.start..base.extension.start]);
        bytes.extend([1, 7, 3, 0, 0, 0]);
        let l = parse(&bytes)?;
        let model = &l.models[0];
        assert_eq!(model.slot, 7);
        assert_eq!(model.all, model_start..model_end);
        assert_eq!(model.bones, first_bone..first_bone + 124);
        assert_eq!((model.faces.len(), model.switches.len()), (21, 27));
        assert_eq!((model.bone_count, model.face_count, model.ik_count, model.parent_count), (1, 1, 1, 1));
        assert_eq!(&bytes[model.ik_ids.clone()], &0u32.to_le_bytes());
        assert_eq!(&bytes[model.parent_ids.clone()], &u32::MAX.to_le_bytes());
        assert_eq!(&bytes[model.live.clone()], &[1; 52]);
        assert_eq!(&bytes[model.surface.clone()], &[2; 7]);
        let prop = &l.accessories[0];
        assert_eq!(prop.slot, 4);
        assert_eq!(prop.all, prop_start..prop_end);
        assert_eq!(&bytes[prop.live.clone()], &[3; 39]);
        assert_eq!(l.extension.len(), 6);
        assert!(parse(&bytes[..bytes.len() - 1]).is_err());
        bytes[model.ik_ids.start] = 1;
        assert!(parse(&bytes).is_err());
        Ok(())
    }

    #[test]
    fn spans_reject_bad_version_truncation_and_oversized_tables() -> Result<()> {
        let mut bytes = blank()?;
        let l = parse(&bytes)?;
        for end in [0, 54, l.camera.end - 1, l.playback.end - 1, l.media.end - 1, l.shadow.end - 1] {
            assert!(parse(&bytes[..end]).is_err(), "unexpected success at {end}");
        }
        bytes[23] = b'1';
        assert!(parse(&bytes).is_err());
        bytes[23] = b'2';
        let count = l.camera_keys.start + 78;
        bytes[count..count + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(parse(&bytes).is_err());
        Ok(())
    }
}
