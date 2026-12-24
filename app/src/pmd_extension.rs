//! PMD-only editable sections. Everything before the English labels and
//! after legacy physics stays byte-identical to the selected source.
use crate::model::{Body, JointLimit, Model, PmdLayout, pmd_digest};
use anyhow::{Context, Result, ensure};
use encoding_rs::SHIFT_JIS;
use glam::Vec3;
use std::{
    fs::{File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
};

const LIMIT: usize = 512 << 20;
#[derive(Clone)]
pub(crate) struct Label {
    pub caption: String,
    pub width: usize,
    pub text: String,
    source: String,
}
#[cfg_attr(test, derive(Default))]
#[derive(Clone)]
pub(crate) struct Draft {
    pub path: PathBuf,
    pub bodies: Vec<Body>,
    pub joints: Vec<JointLimit>,
    pub english: Vec<Label>,
    pub toons: [String; 10],
    pub uses: [usize; 10],
    original: [String; 10],
    body_ids: Vec<Option<usize>>,
    joint_ids: Vec<Option<usize>>,
    digest: [u8; 32],
}

// Only PMD extension data crosses the worker boundary. The original mesh,
// textures, animation and selection remain with the editor.
pub(crate) struct CopyRequest {
    draft: Draft,
    layout: PmdLayout,
    center: Vec3,
    bone_positions: Vec<Vec3>,
    bodies: Vec<Body>,
    joints: Vec<JointLimit>,
}
fn read_verified(path: &Path, digest: [u8; 32]) -> Result<Vec<u8>> {
    let path = crate::project::local(path, false)?;
    let mut file = File::open(path)?;
    let length = file.metadata()?.len();
    ensure!(length <= LIMIT as u64, "PMD は 512 MB までです");
    let mut data = Vec::with_capacity(length as usize);
    (&mut file).take(LIMIT as u64 + 1).read_to_end(&mut data)?;
    ensure!(
        data.len() <= LIMIT && pmd_digest(&data) == Some(digest),
        "読み込み後に元の PMD が変更されました。モデルを開き直してください"
    );
    Ok(data)
}
fn decode(bytes: &[u8]) -> String {
    let n = bytes.iter().position(|&v| v == 0).unwrap_or(bytes.len());
    SHIFT_JIS
        .decode_without_bom_handling(&bytes[..n])
        .0
        .into_owned()
}
pub(super) fn encode(text: &str, width: usize, multiline: bool) -> Result<Vec<u8>> {
    let (bytes, _, error) = SHIFT_JIS.encode(text);
    ensure!(
        !error
            && !text
                .chars()
                .any(|c| c.is_control() && !(multiline && matches!(c, '\n' | '\r' | '\t')))
            && SHIFT_JIS.decode_without_bom_handling(&bytes).0 == text,
        "Shift-JIS で保存できない文字があります"
    );
    ensure!(
        bytes.len() <= width,
        "Shift-JIS   {} / {width} bytes（{} 超過）",
        bytes.len(),
        bytes.len() - width
    );
    Ok(bytes.into_owned())
}
fn name(text: &str) -> Result<()> {
    ensure!(!text.trim().is_empty(), "名前を入力してください");
    encode(text, 20, false)?;
    Ok(())
}
pub(crate) fn shared(i: usize) -> String {
    format!("toon{:02}.bmp", i + 1)
}
pub(super) fn toon_valid(source: &Path, value: &str) -> Result<()> {
    encode(value, 100, false)?;
    if value.is_empty() || crate::model::shared_toon_index(value).is_some() {
        return Ok(());
    }
    let root = source.parent().context("モデルフォルダーがありません")?;
    let p = Path::new(value);
    ensure!(
        !value.contains([':', '\0'])
            && !p.has_root()
            && p.components()
                .all(|c| matches!(c, std::path::Component::Normal(_)))
            && !p.parent().unwrap_or(Path::new("")).components().any(|c| c
                .as_os_str()
                .to_string_lossy()
                .to_ascii_lowercase()
                .contains("old")),
        "同じフォルダーかその下の画像を指定してください"
    );
    let local =
        crate::project::local(&root.join(p), false).context("トゥーンの画像を確認してください")?;
    ensure!(
        local.starts_with(root),
        "トゥーンの画像はモデルフォルダー内に置いてください"
    );
    Ok(())
}
impl Draft {
    pub fn available(m: &Model) -> bool {
        m.pmd_layout.is_some()
            && m.path
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("pmd"))
    }
    pub fn new(m: &Model) -> Result<Self> {
        ensure!(Self::available(m), "PMD モデルを選択してください");
        let layout = m.pmd_layout.as_ref().unwrap();
        let digest = layout
            .digest
            .context("元の PMD を照合できません。モデルを開き直してください")?;
        let path = crate::project::local(&m.path, false)?;
        let data = read_verified(&path, digest)?;
        ensure!(
            layout.english <= layout.toons
                && layout.toons <= layout.bodies
                && layout.bodies <= layout.end
                && layout.end <= data.len(),
            "PMD の拡張領域が不正です"
        );
        let mut english = Vec::new();
        let flag = layout.english < layout.toons && data[layout.english] != 0;
        let mut at = layout.english + 1;
        let mut row = |caption: String, width: usize| -> Result<()> {
            let value = if flag {
                decode(data.get(at..at + width).context("英語欄が不正です")?)
            } else {
                String::new()
            };
            english.push(Label {
                caption,
                width,
                source: value.clone(),
                text: value,
            });
            at += width;
            Ok(())
        };
        row(format!("モデル  {}", m.name), 20)?;
        row("コメント".into(), 256)?;
        for b in &m.bones {
            row(format!("ボーン  {}", b.name), 20)?
        }
        for f in &m.morphs {
            row(format!("表情  {}", f.name), 20)?
        }
        for g in m.groups.iter().take(layout.groups) {
            row(format!("表示枠  {}", g.name), 50)?
        }
        ensure!(!flag || at == layout.toons, "PMD の英語欄数が一致しません");
        let mut uses = [0usize; 10];
        for &slot in &layout.slots {
            if let Some(total) = uses.get_mut(slot as usize) {
                *total += 1
            }
        }
        let mut toons = std::array::from_fn(shared);
        if layout.toons != layout.bodies {
            ensure!(
                layout.bodies - layout.toons == 1000,
                "PMD のトゥーン欄が不正です"
            );
            for (i, file) in toons.iter_mut().enumerate() {
                let offset = layout.toons + 100 * i;
                *file = decode(&data[offset..offset + 100]);
            }
        }
        ensure!(
            layout.bodies == layout.end && (m.bodies.is_empty() && m.joints.is_empty())
                || layout.end - layout.bodies == 8 + m.bodies.len() * 83 + m.joints.len() * 124,
            "PMD の物理領域と読み込み済みモデルが一致しません"
        );
        Ok(Self {
            path,
            digest,
            bodies: m.bodies.clone(),
            joints: m.joints.clone(),
            english,
            original: toons.clone(),
            toons,
            uses,
            body_ids: (0..m.bodies.len()).map(Some).collect(),
            joint_ids: (0..m.joints.len()).map(Some).collect(),
        })
    }
    pub fn matches(&self, m: &Model) -> bool {
        m.pmd_layout.as_ref().and_then(|l| l.digest) == Some(self.digest)
            && std::path::absolute(&m.path).is_ok_and(|p| p == self.path)
    }
    pub fn changed(&self, m: &Model) -> bool {
        self.bodies != m.bodies
            || self.joints != m.joints
            || self.english.iter().any(|l| l.text != l.source)
            || self.toons != self.original
    }
    pub fn set_english(&mut self, i: usize, value: String) -> Result<()> {
        let label = self
            .english
            .get_mut(i)
            .context("英語欄を選択してください")?;
        if label.source != value {
            encode(&value, label.width, i == 1)?;
        }
        label.text = value;
        Ok(())
    }
    pub fn set_toon(&mut self, i: usize, value: String) -> Result<()> {
        ensure!(i < 10, "トゥーンを選択してください");
        if self.original[i] != value {
            toon_valid(&self.path, &value)?
        }
        self.toons[i] = value;
        Ok(())
    }
    pub fn set_body(&mut self, m: &Model, i: usize, b: Body) -> Result<()> {
        ensure!(i <= self.bodies.len() && i < 65536, "剛体数の上限です");
        if !self.bodies.get(i).is_some_and(|old| old.name == b.name) {
            name(&b.name)?
        }
        ensure!(
            b.bone.is_none_or(|n| n < m.bones.len()) && b.mode <= 2 && b.group < 16 && b.shape <= 2,
            "関連ボーン・動作・グループ・形状のいずれかが不正です"
        );
        ensure!(
            b.position.is_finite()
                && b.rotation.is_finite()
                && b.size.is_finite()
                && b.size.x > 0.
                && (b.shape == 0 || b.size.y > 0.)
                && (b.shape != 1 || b.size.z > 0.),
            "サイズに使う軸には正の数を指定してください"
        );
        ensure!(
            [b.mass, b.friction, b.restitution]
                .iter()
                .all(|v| v.is_finite() && *v >= 0.)
                && (0.0..=1.0).contains(&b.linear_drag)
                && (0.0..=1.0).contains(&b.angular_drag),
            "減衰は 0～1、質量・反発・摩擦は 0 以上です"
        );
        if i == self.bodies.len() {
            self.bodies.push(b);
            self.body_ids.push(None)
        } else {
            self.bodies[i] = b
        }
        Ok(())
    }
    pub fn set_joint(&mut self, i: usize, j: JointLimit) -> Result<()> {
        ensure!(
            i <= self.joints.len() && i < 65536,
            "ジョイント数の上限です"
        );
        if !self.joints.get(i).is_some_and(|old| old.name == j.name) {
            name(&j.name)?
        }
        ensure!(
            j.kind == 0 && j.a < self.bodies.len() && j.b < self.bodies.len() && j.a != j.b,
            "異なる剛体を 2 つ指定してください"
        );
        ensure!(
            vectors(&j).iter().all(|v| v.is_finite()),
            "ジョイントの設定値を確認してください"
        );
        if i == self.joints.len() {
            self.joints.push(j);
            self.joint_ids.push(None)
        } else {
            self.joints[i] = j
        }
        Ok(())
    }
    pub fn remove(&mut self, joint: bool, i: usize) -> Result<()> {
        if joint {
            ensure!(i < self.joints.len(), "ジョイントを選択してください");
            self.joints.remove(i);
            self.joint_ids.remove(i);
        } else {
            ensure!(i < self.bodies.len(), "剛体を選択してください");
            ensure!(
                !self.joints.iter().any(|j| j.a == i || j.b == i),
                "先にこの剛体を参照するジョイントを変更または削除してください"
            );
            self.bodies.remove(i);
            self.body_ids.remove(i);
            for j in &mut self.joints {
                for id in [&mut j.a, &mut j.b] {
                    if *id > i && *id != usize::MAX {
                        *id -= 1
                    }
                }
            }
        }
        Ok(())
    }
    pub(crate) fn snapshot(&self, model: &Model) -> Result<CopyRequest> {
        ensure!(
            self.matches(model),
            "モデルが変更されたため保存を中止しました"
        );
        ensure!(self.changed(model), "まだ変更がありません");
        Ok(CopyRequest {
            draft: self.clone(),
            layout: model
                .pmd_layout
                .clone()
                .context("PMD モデルを選択してください")?,
            center: model
                .bones
                .iter()
                .find(|b| b.name == "センター")
                .map_or(Vec3::ZERO, |b| b.pos),
            bone_positions: model.bones.iter().map(|b| b.pos).collect(),
            bodies: model.bodies.clone(),
            joints: model.joints.clone(),
        })
    }
    fn emit(&self, m: &CopyRequest, src: &[u8]) -> Result<Vec<u8>> {
        let l = &m.layout;
        let mut out = Vec::new();
        if !l.has_display {
            out.extend([0u8; 6])
        }
        let flag = if l.english == l.toons {
            0
        } else {
            src[l.english]
        };
        let create = flag == 0 && self.english.iter().any(|entry| entry.source != entry.text);
        out.push(if create { 1 } else { flag });
        if flag != 0 || create {
            let mut start = l.english + 1;
            for (i, label) in self.english.iter().enumerate() {
                if label.source == label.text && flag != 0 {
                    out.extend_from_slice(&src[start..start + label.width])
                } else {
                    fixed(&mut out, &label.text, label.width, i == 1)?
                }
                start += label.width;
            }
        }
        for (i, value) in self.toons.iter().enumerate() {
            if l.toons != l.bodies && self.original[i] == *value {
                let start = l.toons + 100 * i;
                out.extend_from_slice(&src[start..start + 100]);
            } else {
                toon_valid(&self.path, value)?;
                fixed(&mut out, value, 100, false)?;
            }
        }
        out.extend((self.bodies.len() as u32).to_le_bytes());
        for (b, &row) in self.bodies.iter().zip(&self.body_ids) {
            let original = row.map(|r| &m.bodies[r]);
            let offset = l.bodies + 4 + 83 * row.unwrap_or(0);
            if original == Some(b) {
                out.extend_from_slice(&src[offset..offset + 83]);
                continue;
            }
            if original.is_some_and(|v| v.name == b.name) {
                out.extend_from_slice(&src[offset..offset + 20])
            } else {
                fixed(&mut out, &b.name, 20, false)?
            }
            out.extend(b.bone.map_or(u16::MAX, |x| x as u16).to_le_bytes());
            out.push(b.group);
            out.extend(b.mask.to_le_bytes());
            out.push(b.shape);
            if original.is_some_and(|v| v.size == b.size) {
                out.extend_from_slice(&src[offset + 26..offset + 38])
            } else {
                vec3(&mut out, b.size)?
            }
            if original.is_some_and(|v| v.position == b.position && v.bone == b.bone) {
                out.extend_from_slice(&src[offset + 38..offset + 50])
            } else {
                vec3(
                    &mut out,
                    b.position - b.bone.map_or(m.center, |i| m.bone_positions[i]),
                )?
            }
            vec3(&mut out, b.rotation)?;
            for v in [
                b.mass,
                b.linear_drag,
                b.angular_drag,
                b.restitution,
                b.friction,
            ] {
                out.extend(v.to_le_bytes())
            }
            out.push(b.mode);
        }
        out.extend((self.joints.len() as u32).to_le_bytes());
        for (j, &row) in self.joints.iter().zip(&self.joint_ids) {
            let original = row.map(|r| &m.joints[r]);
            let start = l.bodies + 8 + 83 * m.bodies.len() + 124 * row.unwrap_or(0);
            if original == Some(j) {
                out.extend_from_slice(&src[start..start + 124]);
                continue;
            }
            if original.is_some_and(|v| v.name == j.name) {
                out.extend_from_slice(&src[start..start + 20])
            } else {
                fixed(&mut out, &j.name, 20, false)?
            }
            out.extend((j.a as u32).to_le_bytes());
            out.extend((j.b as u32).to_le_bytes());
            for v in vectors(j) {
                vec3(&mut out, v)?
            }
        }
        ensure!(
            l.english + out.len() + (src.len() - l.end) <= LIMIT,
            "書き出すモデルが 512 MB を超えます"
        );
        Ok(out)
    }
}
impl CopyRequest {
    pub(crate) fn save(&self, destination: &Path) -> Result<PathBuf> {
        let dst = crate::project::local(destination, true)?;
        ensure!(
            dst.extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("pmd"))
                && dst.parent().context("保存先がありません")?.canonicalize()?
                    == self
                        .draft
                        .path
                        .parent()
                        .context("モデルフォルダーがありません")?
                        .canonicalize()?,
            "テクスチャの参照を保つため、元のモデルと同じフォルダーへ別名の PMD として保存してください"
        );
        ensure!(
            !dst.try_exists()?,
            "既存ファイルに上書きできません。別名を指定してください"
        );
        let src = read_verified(&self.draft.path, self.draft.digest)?;
        let section = self.draft.emit(self, &src)?;
        let l = &self.layout;
        let mut options = OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.share_mode(0);
        }
        // Keep an incomplete copy out of the model directory. Publish only a
        // fully flushed PMD and never remove a file at the requested name.
        let folder = std::env::temp_dir().join("M3WE").join("pmd");
        std::fs::create_dir_all(&folder)?;
        let pending = folder.join(format!(
            "copy-{}-{}.tmp",
            std::process::id(),
            crate::mcp::new_id()
        ));
        let mut output = options
            .open(&pending)
            .context("PMD 複製用の一時ファイルを作成できません")?;
        let result = (|| -> std::io::Result<()> {
            output.write_all(&src[..l.english])?;
            output.write_all(&section)?;
            output.write_all(&src[l.end..])?;
            output.sync_all()
        })();
        drop(output);
        if let Err(e) = result.and_then(|_| crate::project::publish_new(&pending, &dst)) {
            let _ = std::fs::remove_file(&pending);
            return Err(e)
                .context("PMD を複製保存できません。保存先と同名ファイルの有無を確認してください");
        }
        Ok(dst)
    }
}
fn vectors(j: &JointLimit) -> [Vec3; 8] {
    [
        j.position,
        j.rotation,
        j.lower,
        j.upper,
        j.angle_min,
        j.angle_max,
        j.linear_spring,
        j.angular_spring,
    ]
}
fn vec3(out: &mut Vec<u8>, v: Vec3) -> Result<()> {
    ensure!(v.is_finite(), "PMD の座標範囲を超えています");
    for n in v.to_array() {
        out.extend(n.to_le_bytes())
    }
    Ok(())
}
fn fixed(out: &mut Vec<u8>, text: &str, width: usize, multiline: bool) -> Result<()> {
    let bytes = encode(text, width, multiline)?;
    out.extend_from_slice(&bytes);
    out.resize(out.len() + width - bytes.len(), 0);
    Ok(())
}
#[cfg(all(test, windows))]
mod tests {
    use super::*;
    #[test]
    #[ignore = "requires a local PMD with display groups and expressions"]
    fn pmd_display_groups_survive_real_copy_and_reload() -> Result<()> {
        let input = PathBuf::from(std::env::var_os("M3WE_TEST_MODEL").context("M3WE_TEST_MODEL")?);
        let folder = std::env::temp_dir().join("M3WE").join("pmd").join(format!(
            "groups-{}-{}",
            std::process::id(),
            crate::mcp::new_id()
        ));
        std::fs::create_dir_all(folder.parent().unwrap())?;
        std::fs::create_dir(&folder)?;
        let source = folder.join("model.pmd");
        let dest = folder.join("model_edit.pmd");
        let bytes = std::fs::read(input)?;
        File::create_new(&source)?.write_all(&bytes)?;
        let m = crate::model::load(&source)?;
        let count = m.display_group_count();
        assert!(count > 1 && !m.display_group(0).unwrap().faces.is_empty());
        let mut draft = Draft::new(&m)?;
        draft.set_english(0, "Example Model-Check".into())?;
        let request = draft.snapshot(&m)?;
        let output = dest.clone();
        let job = std::thread::spawn(move || request.save(&output));
        draft.set_english(0, "Next edit".into())?;
        assert_eq!(job.join().unwrap()?, dest);
        let mut scene = crate::scene::blank();
        scene.actors.push(crate::motion::Actor {
            model: m,
            motion: Default::default(),
            accessory: vec![],
        });
        let mut doc = crate::edit::Document::new(scene, None);
        let review = crate::relink::Request::capture(&doc, &dest)?;
        let reader = review.clone();
        let reopened = std::thread::spawn(move || reader.read()).join().unwrap()?;
        let m = &doc.scene.actors[0].model;
        assert_eq!(reopened.english_name, "Example Model-Check");
        assert_eq!(draft.english[0].text, "Next edit");
        assert_eq!(std::fs::read(&source)?, bytes);
        let saved = std::fs::read(&dest)?;
        assert!(draft.snapshot(m)?.save(&dest).is_err());
        assert_eq!(std::fs::read(&dest)?, saved);
        assert_eq!(reopened.bodies, m.bodies);
        assert_eq!(reopened.joints, m.joints);
        assert_eq!(reopened.display_group_count(), count);
        for i in 0..count {
            let before = m.display_group(i).unwrap();
            let after = reopened.display_group(i).unwrap();
            assert_eq!(before.name, after.name);
            assert_eq!(before.english_name, after.english_name);
            assert_eq!(before.bones, after.bones);
            assert_eq!(before.faces, after.faces);
        }
        println!(
            "{} bones, {} faces, {count} groups, {} bodies, {} joints",
            reopened.bones.len(),
            reopened.morphs.len(),
            reopened.bodies.len(),
            reopened.joints.len()
        );
        let pending = review.prepare(&doc, reopened)?;
        assert!(pending.impact.after.ends_with("model_edit.pmd"));
        assert_eq!(doc.scene.actors[0].model.path, source);
        assert!(!doc.dirty());
        pending.apply(&mut doc)?;
        assert_eq!(doc.scene.actors[0].model.path, dest);
        assert_eq!(
            doc.scene.actors[0].model.english_name,
            "Example Model-Check"
        );
        assert!(doc.dirty());
        assert_eq!(std::fs::read(&source)?, bytes);
        std::fs::remove_file(&dest)?;
        std::fs::remove_file(&source)?;
        std::fs::remove_dir(folder)?;
        Ok(())
    }
    #[test]
    fn pmd_copy_preserves_source_references_and_unknown_data() -> Result<()> {
        let folder = std::env::temp_dir().join("M3WE").join("pmd").join(format!(
            "{}-{}",
            std::process::id(),
            crate::mcp::new_id()
        ));
        std::fs::create_dir_all(folder.parent().unwrap())?;
        std::fs::create_dir(&folder)?;
        let source = folder.join("test.pmd");
        let dest = folder.join("test_edit.pmd");
        let stale = folder.join("stale.pmd");
        let mut input = b"Pmd".to_vec();
        input.extend(1f32.to_le_bytes());
        fixed(&mut input, "model", 20, false)?;
        fixed(&mut input, "credit", 256, false)?;
        input.extend([0; 12]);
        input.extend(1u16.to_le_bytes());
        fixed(&mut input, "センター", 20, false)?;
        input.extend(u16::MAX.to_le_bytes());
        input.extend([0; 5]);
        vec3(&mut input, Vec3::Y * 6.)?;
        input.extend([0; 4]); // No IK or morphs
        input.extend([0; 6]); // No display entries
        let prefix = input.len();
        input.push(0); // No English block
        input.extend([0; 1000]);
        input.extend([0; 8]);
        input.extend(b"private");
        File::create_new(&source)?.write_all(&input)?;
        let m = crate::model::load(&source)?;
        let mut d = Draft::new(&m)?;
        assert!(!d.changed(&m));
        assert!(d.set_english(0, "あ".repeat(11)).is_err());
        d.set_english(0, "English".into())?;
        d.set_english(2, "Center".into())?;
        assert!(d.set_toon(1, r"..\other.bmp".into()).is_err());
        assert_eq!(crate::model::shared_toon_index(r".\TOON10.BMP"), Some(9));
        assert_eq!(crate::model::shared_toon_index(r"sub\toon10.bmp"), None);
        d.set_toon(1, "toon02.bmp".into())?;
        for i in 0..3 {
            d.set_body(
                &m,
                i,
                Body {
                    name: format!("Body{i}"),
                    mass: 1.,
                    mask: 0x8041,
                    mode: 1,
                    shape: 2,
                    size: Vec3::new(0.4, 2., 0.),
                    position: Vec3::Y * 9.25,
                    bone: (i != 2).then_some(0),
                    ..Default::default()
                },
            )?;
        }
        d.set_joint(
            0,
            JointLimit {
                name: "Joint".into(),
                a: 1,
                b: 2,
                angular_spring: Vec3::ONE,
                ..Default::default()
            },
        )?;
        assert!(d.remove(false, 1).is_err());
        d.remove(false, 0)?;
        assert_eq!((d.joints[0].a, d.joints[0].b), (0, 1));
        assert!(d.snapshot(&m)?.save(&source).is_err());
        let copy_at_request = d.snapshot(&m)?;
        let target = dest.clone();
        d.set_english(0, "Later edit".into())?;
        let saved = std::thread::spawn(move || copy_at_request.save(&target))
            .join()
            .unwrap()?;
        assert_eq!(saved, dest);
        assert_eq!(d.english[0].text, "Later edit");
        assert!(d.snapshot(&m)?.save(&dest).is_err());
        let copy = crate::model::load(&dest)?;
        assert_eq!(d.bodies, copy.bodies);
        assert_eq!(d.joints, copy.joints);
        assert_eq!(copy.english_name, "English");
        assert_eq!(copy.bones[0].english_name, "Center");
        assert_eq!(Draft::new(&copy)?.toons, d.toons);
        let encoded = std::fs::read(&dest)?;
        assert_eq!(encoded[..prefix], input[..prefix]);
        assert!(encoded.ends_with(b"private"));
        let offset = copy.pmd_layout.as_ref().unwrap().bodies + 4 + 83 + 42;
        assert_eq!(
            f32::from_le_bytes(encoded[offset..offset + 4].try_into().unwrap()),
            3.25
        );
        assert!(m.bodies.is_empty() && m.joints.is_empty());
        assert_eq!(std::fs::read(&source)?, input);
        OpenOptions::new()
            .append(true)
            .open(&source)?
            .write_all(b"external change")?;
        assert!(d.snapshot(&m)?.save(&stale).is_err() && !stale.exists());
        std::fs::remove_file(&dest)?;
        std::fs::remove_file(&source)?;
        std::fs::remove_dir(&folder)?;
        Ok(())
    }
}
