//! VMD channel names are fixed-width CP932 fields. Do not apply these
//! truncation rules to the variable-width model, VPD or PMM names.
use super::{BTreeMap, HashMap, Model, Motion, Result, SHIFT_JIS, bail, ensure};
use std::collections::HashSet;

/// Large motions repeat the same names for every key. Decode each distinct
/// field only once, while keeping memory bounded for unusual input.
pub(super) struct Reader<const N: usize> {
    cache: HashMap<[u8; N], String>,
}
impl<const N: usize> Reader<N> {
    pub(super) fn new() -> Self {
        Self {
            cache: HashMap::new(),
        }
    }
    pub(super) fn name(&mut self, input: &mut super::Input<'_>) -> Result<String> {
        let raw = input.bytes::<N>()?;
        if let Some(name) = self.cache.get(&raw) {
            return Ok(name.clone());
        }
        let name = read(&raw)?;
        if self.cache.len() < 65_535 {
            self.cache.insert(raw, name.clone());
        }
        Ok(name)
    }
}

fn strict(raw: &[u8]) -> Option<String> {
    let (text, invalid) = SHIFT_JIS.decode_without_bom_handling(raw);
    if invalid || SHIFT_JIS.encode(text.as_ref()).0.as_ref() != raw {
        return None;
    }
    Some(text.into_owned())
}
pub(super) fn read(raw: &[u8]) -> Result<String> {
    let bytes = raw.split(|&x| x == 0).next().unwrap_or_default();
    if let Some(name) = strict(bytes) {
        return Ok(name);
    }
    // The last byte of a full field can be the first half of a double-byte
    // character. Retain it in the lookup key. The prefix alone is ambiguous.
    if matches!(raw.len(), 15 | 20)
        && raw.len() == bytes.len()
        && let Some((&last, prefix)) = bytes.split_last()
        && matches!(last,0x81..=0x9f|0xe0..=0xfc)
        && let Some(prefix) = strict(prefix)
    {
        return Ok(format!("{prefix}〔末尾 {last:02X}〕"));
    }
    bail!("VMD のボーン・表情・IK 名が不正な CP932、または同じ文字を表す別のバイト列です")
}
fn field(name: &str, width: usize) -> Option<String> {
    if name.trim().is_empty() || name.contains('\0') {
        return None;
    }
    let (bytes, _, bad) = SHIFT_JIS.encode(name);
    if bad || SHIFT_JIS.decode_without_bom_handling(&bytes).0 != name {
        return None;
    }
    if bytes.len() <= width {
        return Some(name.to_owned());
    }
    read(&bytes[..width]).ok()
}

#[derive(Default)]
struct Fields<'a> {
    mapped: HashMap<String, Option<&'a str>>,
    exact: HashSet<&'a str>,
}
impl<'a> Fields<'a> {
    fn add(&mut self, original: &str, name: &'a str, width: usize) {
        self.exact.insert(name);
        if let Some(raw) = field(original, width) {
            self.mapped
                .entry(raw)
                .and_modify(|v| *v = None)
                .or_insert(Some(name));
        }
    }
    fn resolve(&self, raw: &str) -> Option<&'a str> {
        self.mapped.get(raw).copied().flatten()
    }
    fn ambiguous(&self, name: &str) -> bool {
        matches!(self.mapped.get(name), Some(None))
    }
    fn rename<V>(&self, src: &mut BTreeMap<String, V>) -> Result<()> {
        let mut mapped = BTreeMap::new();
        for (raw, value) in std::mem::take(src) {
            let target = if let Some(name) = self.resolve(&raw) {
                name.to_owned()
            } else if self.exact.contains(raw.as_str()) {
                // The visible name may fit the field exactly even though it
                // is also the prefix of another channel. Never guess.
                let mut label = format!("{raw}〔VMD 未割当〕");
                while self.exact.contains(label.as_str()) {
                    label.push('′')
                }
                label
            } else {
                raw
            };
            ensure!(
                mapped.insert(target.clone(), value).is_none(),
                "VMD の「{target}」に複数の割り当てがあります"
            );
        }
        *src = mapped;
        Ok(())
    }
}
#[derive(Default)]
pub(crate) struct VmdNames<'a> {
    bones: Fields<'a>,
    faces: Fields<'a>,
    ik: Fields<'a>,
}
impl<'a> VmdNames<'a> {
    pub(crate) fn new(model: &'a Model) -> Self {
        let mut result = Self::default();
        let controllers = model
            .iks
            .iter()
            .filter_map(|ik| {
                model
                    .bones
                    .get(ik.target)
                    .map(|_| model.bone_source(ik.target))
            })
            .collect::<HashSet<_>>();
        for (i, b) in model.bones.iter().enumerate() {
            let raw = model.bone_source(i);
            result.bones.add(raw, &b.name, 15);
            if controllers.contains(raw) {
                result.ik.add(raw, &b.name, 20);
            }
        }
        for (i, m) in model.morphs.iter().enumerate() {
            result.faces.add(model.face_source(i), &m.name, 15);
        }
        result
    }
    pub(crate) fn lookup(&self, face: bool, raw: &str) -> Option<&'a str> {
        if face {
            self.faces.resolve(raw)
        } else {
            self.bones.resolve(raw)
        }
    }
    pub(crate) fn can_export_extra_ik(&self, name: &str) -> bool {
        !name.trim().is_empty()
            && !self.ik.mapped.contains_key(name)
            && super::vmd_name::<20>(name).is_ok()
    }
    pub(crate) fn extra_channel_issue(&self, face: bool, name: &str, english: bool) -> Option<&'static str> {
        let channels = if face { &self.faces } else { &self.bones };
        let tr = |ja, en| if english { en } else { ja };
        if name.trim().is_empty() || name.contains('\0') {
            return Some(tr("名前が空か無効です", "Missing or invalid name"));
        }
        if channels.ambiguous(name) {
            return Some(tr("先頭15バイトがモデル内で重複", "Ambiguous 15-byte name"));
        }
        if channels.resolve(name).is_some() {
            return Some(tr("モデル内のトラックと名前が重複", "Name already in use"));
        }
        let (bytes, _, bad) = SHIFT_JIS.encode(name);
        if bad || SHIFT_JIS.decode_without_bom_handling(&bytes).0 != name {
            return Some(tr("名前を CP932 で表せません", "Not representable in CP932"));
        }
        (bytes.len() > 15).then_some(tr("名前が 15 バイトを超えます", "Name exceeds 15 bytes"))
    }
    pub(crate) fn check(&self, m: &Motion) -> Result<()> {
        for (name, keys) in &m.bones {
            ensure!(
                keys.is_empty() || !self.bones.ambiguous(name),
                "「{name}」は同名または先頭15バイトが一致するボーンが複数あります。プロジェクトで保存してください"
            )
        }
        for (name, keys) in &m.faces {
            ensure!(
                keys.is_empty() || !self.faces.ambiguous(name),
                "「{name}」は同名または先頭15バイトが一致する表情が複数あります。プロジェクトで保存してください"
            )
        }
        for key in &m.switches {
            for name in key.ik.keys() {
                ensure!(
                    !self.ik.ambiguous(name),
                    "「{name}」は同名または先頭20バイトが一致するIKが複数あります。プロジェクトで保存してください"
                )
            }
        }
        Ok(())
    }
}

pub(crate) fn resolve_vmd_names(motion: &mut Motion, model: &Model) -> Result<()> {
    let map = VmdNames::new(model);
    map.bones.rename(&mut motion.bones.0)?;
    map.bones.rename(&mut motion.physics_off)?;
    map.faces.rename(&mut motion.faces.0)?;
    for k in &mut motion.switches {
        map.ik.rename(&mut k.ik)?
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Bone, Morph};
    use crate::motion::{BoneKey, FaceKey};
    #[test]
    fn width_limited_names_do_not_cross_bind() -> Result<()> {
        let split = "あいうえおかきく";
        let ambiguous = "123456789012345";
        let mut model = Model::default();
        for name in [split, ambiguous, "123456789012345678"] {
            model.bones.push(Bone {
                name: name.into(),
                ..Default::default()
            });
        }
        model.morphs.push(Morph {
            name: ambiguous.into(),
            ..Default::default()
        });
        let mut motion = Motion::default();
        let bytes = SHIFT_JIS.encode(split).0;
        let tail = read(&bytes[..15])?;
        assert!(tail.contains("末尾"));
        motion.bones.insert(tail.clone(), vec![BoneKey::default()]);
        motion.physics_off.insert(tail.clone(), vec![0]);
        motion
            .bones
            .insert(ambiguous.into(), vec![BoneKey::default()]);
        motion
            .faces
            .insert(ambiguous.into(), vec![FaceKey::default()]);
        resolve_vmd_names(&mut motion, &model)?;
        assert!(motion.bones.contains_key(split));
        assert_eq!(motion.physics_off[split], [0]);
        assert!(!motion.bones.contains_key(ambiguous));
        assert_eq!(motion.bones.len(), 2);
        assert!(motion.faces.contains_key(ambiguous));
        Ok(())
    }
}
