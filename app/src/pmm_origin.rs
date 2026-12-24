//! Identification data for a PMM 0002 round trip. A reference from a scene
//! file never grants access to the PMM. Only explicit PMM imports hash bytes.
use crate::{export::Job, motion::Actor, project};
use anyhow::{Context, Result, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Component, Path, PathBuf},
};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub(crate) struct Reference {
    pub file_name: PathBuf,
    pub(super) digest: String,
    pub(super) actors: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) selected: Option<BTreeMap<String, String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    imported_media: Option<Media>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Media {
    audio: bool,
    video: bool,
    image: bool,
}

pub(crate) fn digest(bytes: &[u8]) -> Result<String> {
    use windows::Win32::Security::Cryptography::{BCryptHash, BCRYPT_SHA256_ALG_HANDLE};
    ensure!(u32::try_from(bytes.len()).is_ok(), "照合するデータが大きすぎます");
    let mut out = [0u8; 32];
    // SAFETY: the built-in SHA-256 provider takes no key. Both buffers live
    // for the entire synchronous call and the output has the digest size.
    unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, bytes, &mut out) }
        .ok().context("PMM の照合値を計算できません")?;
    Ok(STANDARD.encode(out))
}

impl Reference {
    pub(super) fn media_slots(&self) -> [bool; 3] {
        self.imported_media.as_ref().map_or([true; 3], |m| [m.audio, m.video, m.image])
    }
    pub fn capture(
        file: &Path, bytes: &[u8], actors: &mut [Actor], job: &Job,
        selected: &BTreeMap<usize, String>,
    ) -> Result<Self> {
        let mut ids = Vec::with_capacity(actors.len());
        let mut chosen = BTreeMap::new();
        for (index, a) in actors.iter_mut().enumerate() {
            let id = crate::project::guid()?;
            if let Some(hash) = selected.get(&index) {
                chosen.insert(id.clone(), hash.clone());
            }
            a.model.actor_guid = Some(id.clone());
            ids.push(id);
        }
        let video = job.plate.as_deref().and_then(Path::extension).is_some_and(|s| {
            ["avi", "mp4", "m4v", "mov", "wmv", "mkv"].iter().any(|ext| s.eq_ignore_ascii_case(ext))
        });
        let path = file.to_str().context("元の PMM のファイル名を確認してください")?;
        Ok(Self {
            file_name: path.strip_prefix(r"\\?\").unwrap_or(path).into(),
            digest: digest(bytes)?,
            actors: ids,
            selected: (!chosen.is_empty()).then_some(chosen),
            imported_media: Some(Media {
                audio: job.audio.is_some(),
                video,
                image: job.still_plate.is_some() || (!video && job.plate.is_some()),
            }),
        })
    }

    pub fn validate(&self) -> Result<()> {
        use std::path::Prefix;
        let name = &self.file_name;
        ensure!(name.is_absolute() && name.extension().is_some_and(|v| v.eq_ignore_ascii_case("pmm"))
            && name.components().all(|c| match c {
                Component::Prefix(p) => matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)),
                Component::RootDir => true,
                Component::Normal(n) => n.to_str().is_some_and(|s|
                    !s.contains([':', '\0', '*', '?', '"', '<', '>', '|']) && !s.ends_with([' ', '.'])),
                _ => false,
            }), "元の PMM のパスが不正です");
        let valid = |s: &str| s.len() == 44 && STANDARD.decode(s).is_ok_and(|d| d.len() == 32);
        let mut ids = BTreeSet::new();
        ensure!(valid(&self.digest) && self.actors.len() <= 256 && self.actors.iter().all(|s|
            project::actor_guid(s).is_some_and(|id| ids.insert(id))), "元の PMM の照合情報が不正です");
        if let Some(selected) = &self.selected {
            ensure!(selected.iter().all(|(id, hash)|
                ids.remove(&id.to_ascii_lowercase()) && valid(hash)), "再指定した素材の照合情報が不正です");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn pmm_origin_keeps_original_ids_and_rejects_ambiguous_references() -> Result<()> {
        let id = "11111111-1111-1111-1111-111111111111";
        let hash = digest(b"abc")?;
        assert_eq!(hash, "ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0=");
        let read = |value| -> Result<Reference> {
            let origin: Reference = serde_json::from_value(value)?;
            origin.validate()?;
            Ok(origin)
        };
        let mut value = json!({
            "FileName":r"C:\Projects\source.pmm", "Digest":hash, "Actors":[id],
            "Selected":{(id):hash}, "ImportedMedia":{"Audio":true,"Video":false,"Image":true}
        });
        let origin = read(value.clone())?;
        assert_eq!(origin.file_name, Path::new(r"C:\Projects\source.pmm"));
        let out = serde_json::to_value(&origin)?;
        assert_eq!(out["ImportedMedia"], value["ImportedMedia"]);
        assert_eq!(out["Selected"], value["Selected"]);
        for path in [r"\\host\work\scene.pmm", r"\\?\UNC\host\work\a.pmm",
                     r"..\source.pmm", r"C:\Projects\scene.pmx", r"C:\Projects\file:alt.pmm"] {
            let mut bad = value.clone();
            bad["FileName"] = json!(path);
            assert!(read(bad).is_err());
        }
        value["Actors"] = json!([id, id]);
        assert!(read(value.clone()).is_err());
        value["Actors"] = json!([]);
        assert!(read(value.clone()).is_err());
        value["Selected"] = json!(null);
        value["Digest"] = json!("AA==");
        assert!(read(value).is_err());
        Ok(())
    }
}
