//! MMD 3+ VAC files describe a single X placement. The name and bone fields
//! are comments; opening one never creates a parent link or changes the X file.
use crate::{
    motion::{Actor, Scene},
    project, scene,
};
use anyhow::{Context, Result, ensure};
use encoding_rs::SHIFT_JIS;
use glam::Vec3;
use std::{
    borrow::Cow,
    fs::File,
    io::{Read, Write},
    path::{Component, Path, PathBuf},
};

const LIMIT: usize = 65_536;

fn validate(scale: f32, pos: Vec3, rotation: Vec3) -> Result<()> {
    ensure!((0.0..=10_000.).contains(&scale), "VACの倍率は0〜10000です");
    ensure!(
        pos.is_finite()
            && rotation.is_finite()
            && pos.abs().max_element() <= 1e7
            && rotation.abs().max_element().to_degrees() <= 1e7,
        "VACの位置・角度が範囲外です"
    );
    Ok(())
}
fn number(s: &str, line: u8) -> Result<f32> {
    let value = s
        .trim()
        .parse::<f32>()
        .with_context(|| format!("VAC {line} 行目の数値を確認してください"))?;
    ensure!(value.is_finite(), "VAC {line} 行目の数値が不正です");
    Ok(value)
}
fn vector(s: &str, line: u8) -> Result<Vec3> {
    let values = s
        .split(',')
        .map(|v| number(v, line))
        .collect::<Result<Vec<_>>>()?;
    ensure!(values.len() == 3, "VAC {line} 行目には3個の数値が必要です");
    Ok(Vec3::new(values[0], values[1], values[2]))
}
fn check_vac(path: &Path, new_file: bool) -> Result<PathBuf> {
    ensure!(
        path.extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("vac")),
        "拡張子 .vac を指定してください"
    );
    project::local(path, new_file)
}
fn normal(path: &Path) -> Result<PathBuf> {
    let value = path.to_str().context("VACの参照先の文字を読み取れません")?;
    Ok(PathBuf::from(value.strip_prefix(r"\\?\").unwrap_or(value)))
}
pub(crate) fn relative(from: &Path, to: &Path) -> PathBuf {
    let a: Vec<_> = from.components().collect();
    let b: Vec<_> = to.components().collect();
    let common = a
        .iter()
        .zip(&b)
        .take_while(|(x, y)| x.as_os_str().eq_ignore_ascii_case(y.as_os_str()))
        .count();
    if common < 2 {
        return to.to_owned();
    }
    let mut p = PathBuf::new();
    for _ in &a[common..] {
        p.push("..")
    }
    for entry in &b[common..] {
        p.push(entry.as_os_str())
    }
    p
}
fn resolve(root: &Path, raw: &str) -> Result<(PathBuf, bool)> {
    let raw = raw.trim();
    let raw = raw
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(raw);
    #[cfg(target_os = "macos")]
    let normalized = raw.replace('\\', "/");
    #[cfg(target_os = "macos")]
    let raw = normalized.as_str();
    let path = Path::new(raw);
    ensure!(
        !raw.starts_with(['\\', '/'])
            && path
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("x"))
            && !raw.contains(['\0', '\r', '\n', '<', '>', '"', '|', '?', '*']),
        "VAC 2 行目にローカルの X ファイルを指定してください"
    );
    let mut out = if path.is_absolute() {
        PathBuf::new()
    } else {
        root.to_owned()
    };
    for c in path.components() {
        match c {
            Component::Prefix(_) | Component::RootDir => {
                ensure!(path.is_absolute(), "VACのXファイルのパスが不正です");
                out.push(c.as_os_str());
            }
            Component::Normal(s) => {
                let name = s.to_str().context("VACの参照先が不正です")?;
                ensure!(
                    !name.contains(':') && !name.ends_with(['.', ' ']),
                    "VACの参照先が不正です"
                );
                out.push(s);
            }
            Component::ParentDir => {
                ensure!(out.pop(), "VACの参照先がドライブの外にあります");
            }
            Component::CurDir => {}
        }
    }
    let rel = relative(root, &out);
    let outside = rel.is_absolute() || rel.components().next() == Some(Component::ParentDir);
    Ok((out, outside))
}
pub fn load(path: &Path) -> Result<Actor> {
    load_approved(path, |_| false)
}
struct Placement {
    file: PathBuf,
    outside: bool,
    scale: f32,
    pos: Vec3,
    rotation: Vec3,
}
fn read(path: &Path) -> Result<Placement> {
    let path = check_vac(path, false)?;
    let root = normal(path.parent().context("VACの親フォルダーがありません")?)?;
    let mut bytes = Vec::new();
    File::open(&path)?
        .take((LIMIT + 1) as u64)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= LIMIT, "VAC が 64 KiB を超えています");
    let text = if let Some(data) = bytes.strip_prefix(b"\xef\xbb\xbf") {
        Cow::Borrowed(std::str::from_utf8(data).context("VACのUTF-8が不正です")?)
    } else {
        SHIFT_JIS
            .decode_without_bom_handling_and_without_replacement(&bytes)
            .context("VACは CP932 または BOM 付き UTF-8 を使用してください")?
    };
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut lines = text.lines();
    let _ = lines.next();
    let raw = lines
        .next()
        .context("VAC 2 行目に X ファイルがありません")?;
    let scale = number(lines.next().unwrap_or_default(), 3)?;
    let pos = vector(lines.next().unwrap_or_default(), 4)?;
    let rotation = vector(lines.next().unwrap_or_default(), 5)?;
    validate(scale, pos, rotation)?;
    let (file, outside) = resolve(&root, raw)?;
    Ok(Placement {
        file,
        outside,
        scale,
        pos,
        rotation,
    })
}
/// Inspect only the VAC itself. In particular, do not probe an external X
/// file, its metadata, its parents, or any of its textures before consent.
pub fn external(path: &Path) -> Result<Option<PathBuf>> {
    let placement = read(path)?;
    Ok(placement.outside.then_some(placement.file))
}
pub fn load_approved(path: &Path, approve: impl FnOnce(&Path) -> bool) -> Result<Actor> {
    let Placement {
        file,
        outside,
        scale,
        pos,
        rotation,
    } = read(path)?;
    ensure!(
        !outside || approve(&file),
        "VACの外部参照を読み込みませんでした ({})",
        file.display()
    );
    let mut actor = project::open_model(&file)?;
    let key = actor
        .accessory
        .first_mut()
        .context("X アクセサリを指定してください")?;
    key.scale = scale;
    key.pos = pos;
    key.rotation = rotation;
    // VAC has only a transform. Keep the X defaults for visibility and shadows.
    actor.model.vac_source = path.file_name().map(|name| name.to_string_lossy().into_owned());
    Ok(actor)
}

/// Capture only the evaluated placement and X reference. Path resolution,
/// CP932 conversion and publication belong to the writer.
pub(crate) struct Snapshot {
    source: PathBuf,
    bone: String,
    parented: bool,
    scale: f32,
    pos: Vec3,
    rotation: Vec3,
}

pub(crate) fn initial_actor(scene: &Scene, active: usize) -> Option<usize> {
    if scene.actors.get(active).is_some_and(|a| !a.accessory.is_empty()) {
        Some(active)
    } else {
        scene.actors.iter().position(|a| !a.accessory.is_empty())
    }
}

pub(crate) fn checked_snapshot(
    doc: &crate::edit::Document, actor: usize, frame: u32,
) -> Result<Snapshot> {
    ensure!(doc.draft.frame != frame || !doc.draft.accessories.contains_key(&actor),
        "未登録の配置があります。登録または破棄してから書き出してください。");
    snapshot(&doc.scene, actor, frame)
}

impl Snapshot {
    pub(crate) fn suggested_path(&self) -> PathBuf {
        let stem = self.source.file_stem().unwrap_or_default().to_string_lossy();
        self.source.with_file_name(format!("{stem}_配置.vac"))
    }
    pub(crate) fn outside_reference(&self, path: &Path) -> Result<Option<PathBuf>> {
        let root = normal(path.parent().context("保存先が不正です")?)?;
        let file = normal(&self.source)?;
        Ok((!file.parent().is_some_and(|p| p.as_os_str().eq_ignore_ascii_case(root.as_os_str())))
            .then(|| relative(&root, &file)))
    }
    pub(crate) fn display_values(&self) -> (Vec3, Vec3, f32, Option<&str>) {
        (self.pos, self.rotation * (180. / std::f32::consts::PI), self.scale,
            self.parented.then_some(self.bone.as_str()))
    }
}

pub(crate) fn snapshot(scene: &Scene, index: usize, frame: u32) -> Result<Snapshot> {
    ensure!(frame <= scene.end, "VACのフレームが再生範囲を超えています");
    let actor = scene
        .actors
        .get(index)
        .context("アクセサリを選択してください")?;
    let (a, b, t) = scene::between(&actor.accessory, frame as f32, |k| k.frame)
        .context("X アクセサリを選択してください")?;
    let scale = a.scale + (b.scale - a.scale) * t;
    let (pos, end, r) = scene::accessory_motion(a, b, t);
    let rotation = scene::accessory_angles(a.rotation, end, r);
    validate(scale, pos, rotation)?;
    let bone = if let Some((i, j)) = a.parent {
        scene
            .actors
            .get(i)
            .and_then(|v| v.model.bones.get(j))
            .context("接続先のボーンが見つかりません")?
            .name
            .as_str()
    } else {
        "地面"
    };
    Ok(Snapshot {
        source: actor.model.path.clone(),
        bone: bone.to_owned(),
        parented: a.parent.is_some(),
        scale,
        pos,
        rotation,
    })
}

pub fn save(path: &Path, scene: &Scene, index: usize, frame: u32) -> Result<()> {
    let dest = destination(path)?;
    snapshot(scene, index, frame)?.publish(dest)
}

fn destination(path: &Path) -> Result<PathBuf> {
    let dest = check_vac(path, true)?;
    ensure!(
        !dest.try_exists()?,
        "新しい VAC ファイル名を指定してください"
    );
    Ok(dest)
}

impl Snapshot {
    pub(crate) fn write(self, path: &Path) -> Result<()> {
        self.publish(destination(path)?)
    }

    fn publish(self, dest: PathBuf) -> Result<()> {
        let Self {
            source,
            bone,
            scale,
            pos,
            rotation,
            ..
        } = self;
        let root = normal(dest.parent().context("保存先が不正です")?)?;
        let source = normal(&project::local(&source, false)?)?;
        let rel = relative(&root, &source);
        let raw = rel.to_str().context("X ファイルのパスを読み取れません")?;
        #[cfg(target_os = "macos")]
        let portable = raw.replace('/', "\\");
        #[cfg(target_os = "macos")]
        let raw = portable.as_str();
        let (file, _) = resolve(&root, raw)?;
        ensure!(
            file.as_os_str().eq_ignore_ascii_case(source.as_os_str()),
            "参照先の X ファイルを確認できません"
        );
        let name = source
            .file_stem()
            .and_then(|s| s.to_str())
            .context("X ファイル名が不正です")?;
        ensure!(
            ![name, raw, bone.as_str()]
                .iter()
                .any(|v| v.contains(['\r', '\n', '\0'])),
            "VAC の名前に改行を使用できません"
        );
        let xyz = |p: Vec3| format!("{},{},{}", p.x, p.y, p.z);
        let text = format!(
            "{name}\r\n{raw}\r\n{scale}\r\n{}\r\n{}\r\n{bone}\r\n",
            xyz(pos),
            xyz(rotation)
        );
        let (bytes, _, error) = SHIFT_JIS.encode(&text);
        ensure!(
            !error
                && bytes.len() <= LIMIT
                && SHIFT_JIS
                    .decode_without_bom_handling_and_without_replacement(&bytes)
                    .as_deref()
                    == Some(text.as_str()),
            "VAC は CP932 で置換なしに保存できる 64 KiB 以内の文字を使用してください"
        );
        let pending = crate::export::Pending::new(&dest, "vac")?;
        let mut output = File::create_new(&pending.path)?;
        output.write_all(&bytes)?;
        output.flush()?;
        drop(output);
        pending.publish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        model::{Bone, Model},
        motion::AccessoryKey,
    };

    #[test]
    fn vac_review_writes_the_selected_frame_once_and_preserves_the_x_file() -> Result<()> {
        let directory = std::env::temp_dir().join(format!(
            "M3WE-vac-{}-{}", std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_nanos()
        ));
        std::fs::create_dir(&directory)?;
        let source = directory.join("小物.x");
        let original = b"xof 0303txt 0032\nMesh test { 3; 0;0;0;, 0;1;0;, 1;0;0;; 1; 3;0,1,2;; }\n";
        std::fs::write(&source, original)?;
        let mut s = scene::blank();
        s.end = 30;
        s.actors.push(Actor {
            model: Model { path: source.clone(), ..Default::default() },
            motion: Default::default(),
            accessory: vec![
                AccessoryKey { scale: 1., ..Default::default() },
                AccessoryKey { frame: 20, pos: Vec3::X * 6., scale: 3., ..Default::default() },
            ],
        });
        let doc = crate::edit::Document::new(s, None);
        let request = checked_snapshot(&doc, 0, 10)?;
        let target = request.suggested_path();
        let path = target.clone();
        std::thread::spawn(move || request.write(&path)).join().unwrap()?;
        assert!(checked_snapshot(&doc, 0, 20)?.write(&target).is_err());
        let saved = read(&target)?;
        assert_eq!(saved.scale, 2.);
        assert_eq!(saved.pos, Vec3::X * 3.);
        assert!(!saved.outside);
        assert_eq!(saved.file.file_name(), source.file_name());
        let x = project::open_model(&source)?;
        let placed = load(&target)?;
        assert_eq!(placed.accessory[0].shadow, x.accessory[0].shadow);
        assert_eq!(placed.accessory[0].opacity, x.accessory[0].opacity);
        assert_eq!(placed.accessory[0].scale, saved.scale);
        assert_eq!(std::fs::read(&source)?, original);
        std::fs::remove_file(target)?;
        std::fs::remove_file(source)?;
        std::fs::remove_dir(directory)?;
        Ok(())
    }

    #[test]
    fn snapshot_freezes_interpolated_placement_without_io() -> Result<()> {
        let mut scene = scene::blank();
        scene.end = 20;
        scene.actors.push(Actor {
            model: Model {
                bones: vec![Bone {
                    name: "右手首".into(),
                    ..Default::default()
                }],
                ..Default::default()
            },
            motion: Default::default(),
            accessory: vec![],
        });
        scene.actors.push(Actor {
            model: Model {
                path: "小物.x".into(),
                ..Default::default()
            },
            motion: Default::default(),
            accessory: vec![
                AccessoryKey {
                    scale: 1.,
                    parent: Some((0, 0)),
                    ..Default::default()
                },
                AccessoryKey {
                    frame: 20,
                    scale: 3.,
                    pos: Vec3::X * 4.,
                    rotation: Vec3::Y,
                    ..Default::default()
                },
            ],
        });
        assert!(snapshot(&scene, 1, 21).is_err());
        let pending = snapshot(&scene, 1, 10)?;
        drop(scene);
        assert_eq!(pending.source, Path::new("小物.x"));
        assert_eq!(pending.bone, "右手首");
        assert_eq!(pending.scale, 2.);
        assert_eq!(pending.pos, Vec3::X * 2.);
        assert!((pending.rotation.y - 0.5).abs() < 1e-5);
        Ok(())
    }
}
