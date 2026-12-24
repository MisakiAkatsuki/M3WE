//! Read only the selected FrameWeave presets.json library.
use crate::{
    clips::{Lane, StudioClip},
    motion::{BoneKey, FaceKey},
    scene,
};
use anyhow::{Context, Result, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use glam::{Quat, Vec3};
use serde::Deserialize;

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Q {
    x: f32,
    y: f32,
    z: f32,
    w: f32,
}
impl Q {
    fn checked(self) -> Result<Quat> {
        let q = Quat::from_xyzw(self.x, self.y, self.z, self.w);
        ensure!(
            (0.001..=4.).contains(&q.length_squared()),
            "回転クォータニオンが不正です"
        );
        Ok(q.normalize())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Ease {
    x1: f32,
    y1: f32,
    x2: f32,
    y2: f32,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Key {
    frame: u32,
    values: Vec<f32>,
    #[serde(default)]
    curves: Vec<Ease>,
    #[serde(default)]
    original: Option<Q>,
    #[serde(default)]
    data: Option<String>,
}
impl Key {
    fn triple(&self, i: usize) -> Vec3 {
        Vec3::new(self.values[i], self.values[i + 1], self.values[i + 2])
    }
    fn angles(&self) -> Vec3 {
        self.triple(3) * (std::f32::consts::PI / 180.)
    }
    fn curves<const N: usize>(&self) -> Result<[[u8; 4]; N]> {
        ensure!(
            self.curves.len() == N,
            "{} F の補間の数が不正です",
            self.frame
        );
        let mut curves = [[0; 4]; N];
        for (result, src) in curves.iter_mut().zip(&self.curves) {
            let values = [src.x1, src.y1, src.x2, src.y2];
            ensure!(
                values.iter().all(|n| (0.0..=1.).contains(n)),
                "{} F の補間が範囲外です",
                self.frame
            );
            *result = values.map(|n| (n * 127.).round() as u8);
        }
        Ok(curves)
    }
    fn disabled(&self) -> Result<bool> {
        let Some(data) = &self.data else {
            return Ok(false);
        };
        if data.len() != 88 {
            return Ok(false);
        }
        let bytes = STANDARD
            .decode(data)
            .context("ボーンの付加情報を読み取れません")?;
        Ok(bytes.len() == 64 && bytes[2..4] == [99, 15])
    }
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "PascalCase")]
struct Track {
    kind: u8,
    name: String,
    keys: Vec<Key>,
}
impl Track {
    fn check(&self, end: u32, axes: usize) -> Result<()> {
        ensure!(
            ordered(&self.keys, end, |k| k.frame),
            "{} のキー順が不正です",
            self.name
        );
        ensure!(
            self.keys.iter().all(|k| k.values.len() == axes
                && k.values.iter().all(|v| v.is_finite() && v.abs() <= 1.0e7)),
            "{} のキー値が不正です",
            self.name
        );
        Ok(())
    }
}

fn ordered<T>(keys: &[T], end: u32, at: impl Fn(&T) -> u32) -> bool {
    keys.last().is_none_or(|k| at(k) <= end) && keys.windows(2).all(|w| at(&w[0]) < at(&w[1]))
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "PascalCase")]
struct Clip {
    name: String,
    id: String,
    link: Option<String>,
    lanes: Vec<Track>,
    anchor: u32,
    envelope: bool,
    text: String,
    start: u32,
    duration: u32,
    gain: Option<f32>,
    sounds: Vec<Sound>,
    vowel_morphs: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Sound {
    text: String,
    vowel: String,
    start: u32,
    end: u32,
    amount: f32,
    #[serde(default)]
    locked: bool,
}

impl Clip {
    fn source(&self, lyrics: Option<crate::lip::Region>) -> Result<StudioClip> {
        let mut lanes = Vec::with_capacity(self.lanes.len());
        for row in &self.lanes {
            row.check(self.duration, if row.kind == 1 { 1 } else { 6 })?;
            let name = row.name.clone();
            lanes.push(match row.kind {
                0 => {
                    let mut keys = Vec::with_capacity(row.keys.len());
                    let mut off = Vec::new();
                    for k in &row.keys {
                        let rot = match k.original {
                            Some(q) => q.checked()?,
                            None => scene::rotate(k.angles()),
                        };
                        keys.push(BoneKey {
                            frame: k.frame,
                            pos: k.triple(0),
                            rot,
                            curves: k.curves()?,
                            ..Default::default()
                        });
                        if k.disabled()? {
                            off.push(k.frame)
                        }
                    }
                    Lane::Bone { name, keys, off }
                }
                1 => Lane::Face {
                    name,
                    keys: row
                        .keys
                        .iter()
                        .map(|k| FaceKey {
                            frame: k.frame,
                            value: k.values[0],
                        })
                        .collect(),
                },
                _ => anyhow::bail!("クリップの対象はボーンか表情です"),
            });
        }
        let clip = StudioClip {
            layer: None,
            actor: 0,
            name: self.name.clone(),
            id: self.id.clone(),
            link: None,
            start: self.start,
            duration: self.duration,
            anchor: self.anchor,
            gain: self.gain.unwrap_or(1.),
            envelope: self.envelope,
            text: self.text.clone(),
            lanes,
            lyrics,
        };
        clip.validate()?;
        Ok(clip)
    }

    fn region(&self) -> Option<crate::lip::Region> {
        if self.sounds.is_empty() || self.duration == 0 {
            return None;
        }
        let vowels = ["あ", "い", "う", "え", "お"];
        let mapping = std::array::from_fn(|i| {
            self.vowel_morphs
                .get(i)
                .cloned()
                .unwrap_or_else(|| vowels[i].into())
        });
        let mut notes = Vec::new();
        let mut last = 0;
        for s in &self.sounds {
            if s.start < last || s.end <= s.start || s.end > self.duration || !s.amount.is_finite()
            {
                return None;
            }
            let vowel = vowels.iter().position(|v| *v == s.vowel).or_else(|| {
                mapping
                    .iter()
                    .position(|v| !s.vowel.is_empty() && v == &s.vowel)
            });
            notes.push(crate::lip::Note {
                shape: None, parts: Vec::new(), close: None, join: Default::default(), overlap: Default::default(), ease: [0; 2],
                text: s.text.clone(),
                lo: s.start,
                hi: s.end,
                vowel,
                level: s.amount,
                lock: s.locked,
            });
            last = s.end;
        }
        Some(crate::lip::Region {
            layer: None, score_timing: false, blends: Default::default(),
            actor: 0,
            start: 0,
            end: self.duration,
            text: self.text.clone(),
            gain: self.gain.unwrap_or(1.),
            mapping,
            notes,
        })
    }
}

pub(crate) fn read_catalog(bytes: &[u8]) -> Result<Vec<(StudioClip, String, bool)>> {
    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct Catalog {
        version: u32,
        items: Vec<Entry>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct Entry {
        clip: Clip,
        #[serde(default)]
        tags: String,
        #[serde(default)]
        favorite: bool,
    }
    let catalog: Catalog =
        serde_json::from_slice(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes))
            .context("FrameWeave の presets.json を指定してください")?;
    ensure!(
        catalog.version == 1 && !catalog.items.is_empty() && catalog.items.len() <= 4096,
        "ライブラリが空か未対応の形式です"
    );
    let mut ids = std::collections::BTreeSet::new();
    let mut result = Vec::with_capacity(catalog.items.len());
    for (n, entry) in catalog.items.into_iter().enumerate() {
        let c = entry.clip;
        ensure!(
            c.start == 0
                && c.link.is_none()
                && !c.name.trim().is_empty()
                && !c.id.is_empty()
                && ids.insert(c.id.to_ascii_lowercase()),
            "プリセット {} 件目の識別子、開始位置、名前を確認してください",
            n + 1
        );
        let region = c.region();
        ensure!(
            c.sounds.is_empty() || region.is_some(),
            "「{}」の発音時刻を確認してください",
            c.name
        );
        let src = c
            .source(region)
            .with_context(|| format!("プリセット「{}」", c.name))?;
        result.push((src, entry.tags, entry.favorite));
    }
    Ok(result)
}
