//! Expression-studio command check. Operate on the caller's isolated
//! document with the same clip and lip-edit commands used by the editor.
use crate::{
    clips::{self, Action, Lane, StudioClip, composer::Command},
    edit::Document,
    lip::{self, Region},
    motion::FaceKey,
    presets,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::path::Path;

fn spoken_clip(d: &Document, mouth: &str, round: &str) -> Result<StudioClip> {
    let text = "きみが、すきだよー";
    let mut mapping = lip::mapping(d)?;
    mapping[0] = mouth.to_owned();
    mapping[4] = round.to_owned();
    let mut notes = lip::revision(text, 120, 180, None)?;
    ensure!(
        notes.len() == 8 && notes[2].vowel == Some(0) && notes[3].vowel.is_none(),
        "が・読点・長音の分割が不正です"
    );
    notes[2].level = 0.9;
    let mut region = Region {
        layer: None, score_timing: false, blends: Default::default(),
        actor: d.actor,
        start: 120,
        end: 180,
        text: text.to_owned(),
        gain: 1.,
        mapping,
        notes,
    };
    region.shift_boundary(3, 140)?;
    region.notes[2].lock = true;
    for note in &region.notes {
        if let Some(i) = note.vowel {
            ensure!(
                !region.mapping[i].is_empty(),
                "「{}」に必要な口形がありません",
                note.text
            );
        }
    }
    let lanes = region
        .curves()
        .into_iter()
        .map(|(name, values)| Lane::Face {
            name,
            keys: values
                .into_iter()
                .map(|(frame, value)| FaceKey {
                    frame: frame - region.start,
                    value,
                })
                .collect(),
        })
        .collect();
    Ok(StudioClip {
        layer: None,
        actor: d.actor,
        name: text.to_owned(),
        id: clips::id(),
        link: None,
        start: 120,
        duration: 60,
        anchor: 0,
        gain: 1.,
        envelope: false,
        text: text.to_owned(),
        lanes,
        lyrics: Some(region),
    })
}
fn exact(d: &Document, name: &str, frame: u32) -> Option<f32> {
    let keys = d.scene.actors.get(d.actor)?.motion.faces.get(name)?;
    let i = keys.binary_search_by_key(&frame, |k| k.frame).ok()?;
    Some(keys[i].value)
}
fn check_value(actual: f32, expected: f32, name: &str, frame: u32) -> Result<()> {
    ensure!(
        (actual - expected).abs() < 0.001,
        "{frame} F の {name} が {actual} です（期待値 {expected}）"
    );
    Ok(())
}
fn rendered(d: &Document, name: &str, frame: u32) -> Result<f32> {
    let actor = &d.scene.actors[d.actor];
    let i = actor
        .model
        .morphs
        .iter()
        .position(|m| m.name == name)
        .with_context(|| format!("モデルに表情 {name} がありません"))?;
    crate::scene::morph_weights(actor, frame as f32)
        .get(i)
        .copied()
        .context("表情の評価に失敗しました")
}

fn voice_and_blink(d: &mut Document, names: &[String; 5]) -> Result<(u32, bool)> {
    let [mouth, round, blink, ..] = names;
    let source = spoken_clip(d, mouth, round)?;
    let peak = source.lyrics.as_ref().context("歌詞がありません")?.notes[2].lo + 2;
    d.seek(120);
    d.apply_preset_clip(source)?;
    let original = d.clips.clone();
    ensure!(
        original.len() == 1 && d.lyrics.regions.len() == 1,
        "歌詞クリップが未登録です"
    );
    check_value(
        exact(d, mouth, peak).context("「が」のキーがありません")?,
        0.9,
        mouth,
        peak,
    )?;
    d.history(false);
    ensure!(
        d.clips.is_empty() && d.lyrics.regions.is_empty() && exact(d, mouth, peak).is_none(),
        "歌詞配置を取り消せません"
    );
    d.history(true);
    ensure!(
        d.clips == original && d.lyrics.regions.len() == 1,
        "歌詞配置のやり直しで内容が変わりました"
    );
    d.seek(peak);
    let preset = presets::blink()?;
    ensure!(preset.matches("目ぱち"), "目ぱちプリセットを検索できません");
    let automatic = presets::Compatibility::new(d).blink_target() == Some(blink.as_str());
    if !automatic {
        d.assign_blink_target(blink)?;
    }
    let eye = preset.clip_for(d, 1., 1., true)?;
    d.apply_preset_clip(eye)?;
    ensure!(
        d.clips.len() == 2 && d.clips[1].start + 2 == peak && d.clips[1].end() == peak + 6,
        "閉眼位置が揃いません"
    );
    check_value(rendered(d, blink, peak)?, 1., blink, peak)?;
    check_value(rendered(d, mouth, peak)?, 0.9, mouth, peak)?;
    Ok((peak, automatic))
}
fn compose_smile(d: &mut Document, smile: &str, brow: &str) -> Result<()> {
    (d.start, d.last) = (149, 180);
    d.clip_action_inner(Action::Compose(Command::New))?;
    for (name, delta) in [(brow, -18), (smile, 2)] {
        d.clip_state.composer.search = name.to_owned();
        d.clip_state.composer.index = 0;
        for _ in 0..d.scene.actors[d.actor].model.morphs.len() {
            let found = d
                .expression_choice()
                .with_context(|| format!("候補に {name} がありません"))?;
            if found.name == name {
                break;
            }
            d.clip_action_inner(Action::Compose(Command::Step(1)))?;
            ensure!(
                d.clip_state.composer.index != 0,
                "候補に {name} がありません"
            );
        }
        d.clip_action_inner(Action::Compose(Command::Add))?;
        d.clip_action_inner(Action::Compose(Command::Amount(delta)))?;
    }
    d.clip_action_inner(Action::Compose(Command::Delay(4)))?;
    d.clip_state.name = "はにかむ".into();
    d.clip_action_inner(Action::Place)?;
    let c = d.clips.get(2).context("複合表情を配置できません")?;
    ensure!(
        c.lanes.len() == 2 && c.lanes[1].frame(0) == Some(4) && c.start == 149,
        "笑いの開始位置が不正です"
    );
    Ok(())
}

fn revise(d: &mut Document, names: &[String; 5]) -> Result<()> {
    let before = d.lyrics.regions[0].clone();
    let mut trial = before.clone();
    trial.text = "きみが、すてだよー".into();
    trial.notes = lip::revision(&trial.text, before.start, before.end, Some(&before))?;
    ensure!(
        trial.notes.len() == 8
            && trial.notes[5].vowel == Some(3)
            && trial.notes[2] == before.notes[2]
            && trial
                .notes
                .iter()
                .zip(&before.notes)
                .all(|(a, b)| (a.lo, a.hi) == (b.lo, b.hi)),
        "読みの訂正で固定音が変化しました"
    );
    ensure!(
        lip::revision(&before.text, before.start, before.end, Some(&trial))? == before.notes,
        "読みを戻したときに配分が変わりました"
    );
    let onset = before.notes[5].lo;
    d.lyrics.active = Some(0);
    d.lyrics.selected = before.notes.partition_point(|n| n.hi <= onset);
    ensure!(
        d.lyrics.selected == 5,
        "開始位置から編集する音を特定できません"
    );
    let unaffected = d.clips[1..].to_vec();
    d.set_lyric_number(lip::Field::Percent, 32.)?;
    let mut expected = before;
    expected.notes[5].level = 0.32;
    ensure!(
        d.lyrics.regions.first() == Some(&expected)
            && d.clips[0].lyrics.as_ref() == Some(&expected)
            && d.clips[1..] == unaffected,
        "一音の調整でほかの音や表情が変わりました"
    );
    let selected = clips::timeline::Item { index: 2, lane: 1 };
    d.pick_clip_track(selected, None)?;
    d.retime_clip_track(selected, 150, 182)?;
    ensure!(
        d.clips[2].start == 150 && d.clips[2].duration == 32,
        "複合表情の移動・伸縮が未反映です"
    );
    for (name, value) in [(&names[3], 0.82), (&names[4], 0.62)] {
        check_value(rendered(d, name, 167)?, value, name, 167)?;
    }
    Ok(())
}
// A mixed 0-duration preset records the current pose and its facial expression.
fn snapshot(d: &Document, frame: u32) -> Result<StudioClip> {
    let a = &d.scene.actors[d.actor];
    let mut lanes = Vec::new();
    for b in &a.model.bones {
        if b.name.is_empty() {
            continue;
        }
        let keys = a.motion.bones.get(&b.name).map_or(&[][..], Vec::as_slice);
        let (pos, rot) = crate::scene::bone(keys, frame as f32);
        let k = crate::motion::BoneKey {
            frame: 0,
            pos,
            rot,
            curves: [crate::scene::LINE; 4],
            ..Default::default()
        };
        lanes.push(Lane::Bone {
            name: b.name.clone(),
            keys: vec![k],
            off: vec![],
        });
    }
    let bones = lanes.len();
    for (name, keys) in &a.motion.faces {
        let value = crate::scene::face(keys, frame as f32);
        if value > 0. {
            lanes.push(Lane::Face {
                name: name.clone(),
                keys: vec![FaceKey { frame: 0, value }],
            });
        }
    }
    ensure!(
        bones > 0 && lanes.len() >= bones + 2,
        "ボーンと表情をまとめたポーズを取得できません"
    );
    Ok(StudioClip {
        layer: None,
        actor: d.actor,
        name: format!("{}　{frame} F", a.model.name),
        id: clips::id(),
        link: None,
        start: frame,
        duration: 0,
        anchor: 0,
        gain: 1.,
        envelope: false,
        text: String::new(),
        lanes,
        lyrics: None,
    })
}

fn save_presets(d: &Document, root: &Path) -> Result<Vec<presets::Item>> {
    let model = &d.scene.actors[d.actor].model.name;
    let items = [
        (d.clips[0].clone(), "口パク セリフ", false),
        (d.clips[2].clone(), "笑顔 眉 目", true),
        (snapshot(d, 167)?, "ポーズ", false),
    ];
    for (i, (mut source, tags, favorite)) in items.into_iter().enumerate() {
        source.id = clips::id();
        let item = presets::from_clip(source, model.clone(), tags.to_owned(), favorite)?;
        let saved = presets::write_item(root, &item, i)?;
        ensure!(
            saved.can_update(),
            "保存したプリセットをそのまま更新できません"
        );
    }
    let catalog = presets::list_in(root)?;
    ensure!(
        catalog.len() == 4
            && catalog[0].favorite()
            && catalog[0].name == "はにかむ"
            && catalog[0].matches("笑顔 眉")
            && catalog.iter().filter(|i| i.matches("笑顔 眉")).count() == 1,
        "お気に入り・複数タグ検索を復元できません"
    );
    let lyric = catalog
        .iter()
        .find(|p| p.matches("口パク セリフ"))
        .context("歌詞の保存に失敗しました")?;
    let voice = lyric.clip_for(d, 1., 1., true)?;
    ensure!(
        voice
            .lyrics
            .as_ref()
            .is_some_and(|r| r.notes.len() == 8 && r.notes[2].lock && r.notes[5].level == 0.32),
        "プリセットの歌詞編集情報が不足しています"
    );
    Ok(catalog)
}
fn recall(d: &mut Document, item: &presets::Item, names: &[String; 5]) -> Result<()> {
    d.seek(142);
    for name in [&names[0], &names[2]] {
        check_value(rendered(d, name, 142)?, 0., name, 142)?;
    }
    d.seek(210);
    let saved = d.scene.actors[d.actor].motion.faces.clone();
    let repeated = item.clip_for(d, 0.75, 1., true)?;
    let link = repeated.id.clone();
    d.stage_preset_clip(repeated, true)?;
    let sample = d
        .clip_preview(210.)
        .context("ライブラリのプレビューに失敗しました")?;
    ensure!(
        sample.get(d.actor).is_some(),
        "モデルのプレビュー結果がありません"
    );
    d.clip_action_inner(Action::Preview)?;
    ensure!(
        d.frame == 210
            && d.clips.len() == 3
            && d.scene.actors[d.actor].motion.faces == saved
            && d.clip_state.preview.is_none(),
        "プレビュー後にシーンが変わりました"
    );
    check_value(rendered(d, &names[3], 210)?, 0., &names[3], 210)?;
    d.clip_action_inner(Action::Placement(clips::Placement::Linked))?;
    d.clip_action_inner(Action::CopyHere)?;
    let c = d.clips.get(3).context("表情の再配置に失敗しました")?;
    ensure!(
        c.link.as_ref() == Some(&link) && c.gain == 0.75 && c.start + c.anchor == 210,
        "リンク・強さ・基準位置が配置に反映されません"
    );
    d.clip_action_inner(Action::Select(3))?;
    d.clip_state.name = "はにかむ・弱".into();
    d.clip_action_inner(Action::Edit)?;
    ensure!(
        d.clips[2].name == "はにかむ"
            && d.clips[3].name == "はにかむ・弱"
            && d.clips[3].link.as_ref() == Some(&link),
        "リンク先の変更が独立配置に影響しました"
    );
    Ok(())
}

fn revise_library(
    d: &mut Document,
    root: &Path,
    old: &presets::Item,
    names: &[String; 5],
) -> Result<()> {
    let prior = d.clips.clone();
    let before = d.scene.actors[0].motion.faces.clone();
    let mut source = prior[2].clone();
    let smile = &names[3];
    let lane = source
        .lanes
        .iter_mut()
        .find(|l| l.name() == smile)
        .context("笑いのトラックがありません")?;
    let Lane::Face { keys, .. } = lane else {
        anyhow::bail!("笑いが表情トラックにありません")
    };
    for key in keys.iter_mut() {
        key.value *= 0.5;
    }
    let copy = prior[3].start + 17;
    let expected = rendered(d, smile, copy)? * 0.5;
    ensure!(expected > 0., "リンク先の笑いのピークがありません");
    let revision = crate::preset_revision::Revision::prepare(d, old.clone(), source.clone())?;
    ensure!(
        revision.apply(d, false)? == Ok(1),
        "プリセットからリンク1件に反映できません"
    );
    ensure!(
        prior[..3] == d.clips[..3]
            && prior[3].start == d.clips[3].start
            && prior[3].duration == d.clips[3].duration
            && prior[3].link == d.clips[3].link
            && d.clips[3].gain == 0.75
            && prior[3].id == d.clips[3].id,
        "配置先の時間・強さ・独立クリップが変わりました"
    );
    check_value(rendered(d, smile, copy)?, expected, smile, copy)?;
    check_value(rendered(d, smile, 167)?, 0.82, smile, 167)?;
    let updated = presets::list_in(root)?
        .into_iter()
        .find(|item| item.link_id() == old.link_id())
        .context("プリセットのIDが変わりました")?;
    ensure!(
        updated.favorite()
            && updated.tags() == old.tags()
            && updated.clip_for(d, 1., 1., true)?.lanes == source.lanes,
        "保存後に表情・タグ・お気に入りが変わりました"
    );
    d.history(false);
    ensure!(
        prior == d.clips && before == d.scene.actors[0].motion.faces,
        "リンク更新を1回で元に戻せません"
    );
    Ok(())
}

// Exercise editing and retiring a copy only inside the CLI's fresh library.
fn library_settings(d: &Document, root: &Path) -> Result<()> {
    let mut copy = d.clips[2].clone();
    copy.id = clips::id();
    let sample = presets::from_clip(
        copy,
        d.scene.actors[d.actor].model.name.clone(),
        "検証".into(),
        false,
    )?;
    let saved = presets::write_item(root, &sample, 8)?;
    let revised = saved.properties("眉のテスト", "プリセット調整", true, 6, 0.85, 36)?;
    saved.write_revision(&revised)?;
    let target = presets::list_in(root)?
        .into_iter()
        .find(|item| item.link_id() == saved.link_id())
        .context("設定を変更した項目が見つかりません")?;
    ensure!(
        target.favorite()
            && target.matches("眉のテスト プリセット調整")
            && target.span() == (0, 36, 6)
            && target.original_gain() == 0.85,
        "更新した名前・タグ・お気に入り・時刻・強さを復元できません"
    );
    ensure!(
        saved.write_revision(&revised).is_err(),
        "古いライブラリの情報で上書きできてしまいました"
    );
    target.remove_from_library()?;
    ensure!(
        presets::list_in(root)?
            .iter()
            .all(|item| item.link_id() != saved.link_id()),
        "ライブラリから外した項目が残っています"
    );
    Ok(())
}

fn interchange(
    d: &Document,
    dir: &Path,
    root: &Path,
    names: &[String; 5],
    peak: u32,
) -> Result<()> {
    let vmd = dir.join("studio-motion.vmd");
    let vpd = dir.join("studio-pose.vpd");
    crate::project::export(&d.scene, Some(d.actor), &vmd)?;
    crate::project::export_pose(&d.scene, d.actor, &vpd, 210)?;
    let motion = crate::motion::load_vmd(&vmd)?;
    for (name, expected) in [(&names[0], 0.9), (&names[2], 1.)] {
        let key = motion
            .faces
            .get(name)
            .and_then(|k| k.iter().find(|v| v.frame == peak))
            .with_context(|| format!("VMD に {peak} F の {name} がありません"))?;
        check_value(key.value, expected, name, peak)?;
    }
    let imported = crate::motion::load_vpd(&vpd)?;
    for name in [&names[3], &names[4]] {
        let key = imported
            .faces
            .get(name)
            .and_then(|k| k.first())
            .with_context(|| format!("VPD に {name} がありません"))?;
        check_value(key.value, rendered(d, name, 210)?, name, 210)?;
    }
    let motion_items = presets::import_into(&vmd, root)?;
    let pose_items = presets::import_into(&vpd, root)?;
    ensure!(
        motion_items.items.len() == 1 && pose_items.items.len() == 1 && presets::list_in(root)?.len() == 6,
        "VMD・VPD をライブラリに取り込めません"
    );
    Ok(())
}
fn recall_pose(
    d: &mut Document,
    item: &presets::Item,
    names: &[String; 5],
    peak: u32,
) -> Result<()> {
    let saved = d.clips.clone();
    let keys = d.scene.actors[d.actor].motion.faces.clone();
    let bones = d.scene.actors[d.actor].motion.bones.clone();
    d.clip_action_inner(Action::Select(3))?;
    d.clip_action_inner(Action::Detach)?;
    ensure!(
        d.clips.len() == 3 && d.scene.actors[d.actor].motion.faces == keys,
        "展開で表情の通常キーが変化しました"
    );
    d.seek(62);
    let pose = item.clip_for(d, 1., 1., false)?;
    d.apply_preset_clip(pose)?;
    let placed = d.clips.get(3).context("ポーズを配置できません")?;
    ensure!(
        placed.duration == 0
            && placed.start == 62
            && placed.lanes.iter().any(|l| matches!(l, Lane::Bone { .. })),
        "ボーンを含むポーズが 62 F にありません"
    );
    for (name, value, f) in [
        (&names[3], 0.82, 62),
        (&names[4], 0.62, 62),
        (&names[2], 1., peak),
        (&names[0], 0.9, peak),
    ] {
        check_value(rendered(d, name, f)?, value, name, f)?;
    }
    // Preserve the linked instance and the same four clips for the scene round trip.
    d.history(false);
    d.history(false);
    // Restoring a previously absent track leaves an empty lane in this
    // editor. Do not serialize those temporary pose tracks into the sample.
    let motion = &mut d.scene.actors[d.actor].motion;
    motion
        .bones
        .retain(|name, keys| !keys.is_empty() || bones.contains_key(name));
    ensure!(
        d.clips == saved && motion.faces == keys && motion.bones == bones,
        "再配置前の4クリップに戻せません"
    );
    d.pick_clip_track(clips::timeline::Item { index: 1, lane: 0 }, None)?;
    d.choose(crate::track::Target::Face(d.actor, names[2].clone()));
    d.seek(peak);
    Ok(())
}

pub(crate) fn compose(d: &mut Document, dir: &Path, names: &[String; 5]) -> Result<Value> {
    ensure!(
        d.scene.actors.len() == 1
            && d.actor == 0
            && d.clips.is_empty()
            && d.lyrics.regions.is_empty(),
        "新規シーンにモデルを1人読み込んでください"
    );
    let range = (d.start, d.last);
    let root = dir.join("studio-presets");
    std::fs::create_dir(&root)?;
    let (peak, automatic) = voice_and_blink(d, names).context("歌詞と目ぱちの配置")?;
    compose_smile(d, &names[3], &names[4]).context("眉と笑いの作成")?;
    revise(d, names).context("発音と表情タイミングの編集")?;
    (d.start, d.last) = range;
    d.seek(167);
    let catalog = save_presets(d, &root).context("プリセットの保存・再読込")?;
    recall(d, &catalog[0], names).context("プレビュー・リンク配置")?;
    revise_library(d, &root, &catalog[0], names).context("ライブラリからの反映と取り消し")?;
    interchange(d, dir, &root, names, peak).context("VMD・VPD の出力と取り込み")?;
    let pose_label = format!("{}　167 F", d.scene.actors[d.actor].model.name);
    let pose = catalog
        .iter()
        .find(|p| p.matches(&pose_label) && p.kind() == presets::Kind::Pose)
        .context("ポーズが見つかりません")?;
    recall_pose(d, pose, names, peak).context("通常キーへの展開とポーズ配置")?;
    library_settings(d, &root).context("プリセット設定の保存と退避")?;
    clips::validate(&d.scene, &d.clips)?;
    let clips = d
        .clips
        .iter()
        .map(|c| {
            json!({
                "name":c.name,"start":c.start,"end":c.end(),"gain":c.gain,"link":c.link,
                "lanes":c.lanes.iter().map(Lane::name).collect::<Vec<_>>()
            })
        })
        .collect::<Vec<_>>();
    Ok(json!({
        "model":d.scene.actors[d.actor].model.name,"peak":peak,"clips":clips,
        "blinkAutoMatched":automatic,
        "steps":[
            "8音の歌詞、境界と固定、配置の取り消し・やり直し",
            "「が」の発音と閉眼、142 F の閉口・開眼",
            "6音目の読みと開き、他7音と別クリップの維持",
            "複合表情の時差、移動・伸縮、167 F の眉と笑い",
            "表情・歌詞・ポーズの保存と再読込、タグ検索",
            "プレビューによる既存キーへの影響、75%リンク配置と独立版の維持",
            "プリセットの笑いを半分に更新しリンク先1件に反映、通常配置と歌詞を維持、シーンを1回で復元",
            "VMD・VPD の読込値とプリセットへの取り込み",
            "通常キーへの展開、167 F のポーズを 62 F に再現",
            "別名・タグ・お気に入り・強さ・長さ・基準位置の保存、古い状態での上書き防止、一覧からの除外"
        ]
    }))
}
