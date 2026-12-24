//! Check the expression channels using the editor's project and VMD paths.
use crate::{
    edit::Document,
    motion::{self, Actor, FaceKey},
    project,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::path::Path;

struct Channel<'a> {
    name: &'a str,
    expected: &'a [FaceKey],
}

fn channels<'a>(actor: &'a Actor, names: &'a [String; 5], end: u32) -> Result<Vec<Channel<'a>>> {
    let mut selected = Vec::with_capacity(names.len());
    for (i, name) in names.iter().enumerate() {
        ensure!(
            !name.is_empty() && !names[..i].contains(name),
            "表情の確認対象が空または重複しています「{name}」"
        );
        let keys = actor
            .motion
            .faces
            .get(name)
            .with_context(|| format!("表情「{name}」の登録キーがありません"))?;
        ensure!(
            keys.len() >= 2
                && keys.iter().all(|k| k.frame <= end && k.value.is_finite())
                && keys.windows(2).all(|pair| pair[0].frame < pair[1].frame),
            "表情「{name}」には 0〜{end} F 内の異なる時刻に有効なキーが2つ以上必要です"
        );
        selected.push(Channel {
            name: name.as_str(),
            expected: keys.as_slice(),
        });
    }
    Ok(selected)
}

/// Compare the editable channels, before PMX group and flip morphs modify
/// the final vertex weights. Every interval has its own (possibly half) frame.
fn check_actor(actor: &Actor, channels: &[Channel<'_>], format: &str) -> Result<Value> {
    let (mut keys, mut midpoints) = (0usize, 0usize);
    for &Channel { name, expected } in channels {
        ensure!(
            actor.model.morphs.iter().filter(|m| m.name == name).count() == 1,
            "{format} で表情「{name}」を一意に特定できません"
        );
        let actual = actor
            .motion
            .faces
            .get(name)
            .with_context(|| format!("{format} に表情「{name}」がありません"))?;
        ensure!(
            actual.as_slice() == expected,
            "{format} の表情「{name}」のキー数・時刻・値が登録内容と異なります"
        );
        keys += actual.len();
        for pair in expected.windows(2) {
            let (a, b) = (&pair[0], &pair[1]);
            let time = (a.frame as f32 + b.frame as f32) * 0.5;
            let mean = (a.value + b.value) * 0.5;
            let value = crate::scene::face(actual, time);
            ensure!(
                value.is_finite() && (value - mean).abs() <= 1e-6,
                "{format} の表情「{name}」{time} F でリニア補間が一致しません。期待値 {mean}、実測値 {value}"
            );
            midpoints += 1;
        }
    }
    Ok(json!({ "keys": keys, "midpoints": midpoints }))
}

/// The CLI owns a freshly allocated output directory and checks the model
/// digest around the complete run. Other artifacts may already exist here.
pub(crate) fn verify(d: &Document, dir: &Path, names: &[String; 5]) -> Result<Value> {
    let [source] = d.scene.actors.as_slice() else {
        anyhow::bail!("表情の確認にはモデルを1体だけ読み込んでください")
    };
    ensure!(
        source.accessory.is_empty(),
        "アクセサリは表情の確認対象外です"
    );
    let reference = project::local(&source.model.path, false)?.canonicalize()?;
    let channels = channels(source, names, d.scene.end)?;
    check_actor(source, &channels, "登録後")?;
    motion::validate_vmd_names(source)?;

    // Require new files for both outputs, including at write time.
    let scene_file = project::local(&dir.join("face-keys.m3we"), true)?;
    let vmd_file = project::local(&dir.join("face-keys.vmd"), true)?;
    ensure!(
        !scene_file.try_exists()? && !vmd_file.try_exists()?,
        "表情の確認用ファイルがすでにあります。別の出力先を指定してください"
    );
    d.save_snapshot()?.write(&scene_file, false)?;
    let (mut reopened, _) = project::open(&scene_file)?;
    let [actor] = reopened.actors.as_mut_slice() else {
        anyhow::bail!("再読込した .m3we のモデル数が変わりました")
    };
    ensure!(
        project::local(&actor.model.path, false)?.canonicalize()? == reference,
        "再読込した .m3we の参照モデルが変わりました"
    );
    let m3we = check_actor(actor, &channels, ".m3we")?;

    project::export(&d.scene, Some(0), &vmd_file)?;
    let raw = motion::load_vmd(&vmd_file)?;
    for &Channel { name, expected } in &channels {
        ensure!(
            raw.faces.get(name).map(Vec::as_slice) == Some(expected),
            "VMD の表情「{name}」の名前・時刻・値が登録内容と異なります"
        );
    }
    // Import onto a clean model: merging into the reopened animation could
    // hide a missing VMD key by preserving its value from the scene file.
    actor.motion = Default::default();
    project::import(&mut reopened, 0, &vmd_file)?;
    let vmd = check_actor(&reopened.actors[0], &channels, "VMD 再読込後")?;
    Ok(json!({ "m3we": m3we, "vmd": vmd }))
}
