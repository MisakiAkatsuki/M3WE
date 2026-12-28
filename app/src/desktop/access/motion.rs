//! Explicit, inclusive ranges. Resolve and validate every destination before
//! exchanging buffers so a collision on the last row leaves all rows intact.
use super::*;
use crate::{
    clips::{Placement, StudioClip},
    desktop::keyframes::{self, Control},
    edit::Selection,
    sheet::{Group, opposite},
    track::{Keys, RetimeError},
};
use std::collections::BTreeSet;

const LAST: u32 = 1_000_000;
const TRACKS: usize = 1024;
const KEY_LIMIT: usize = 250_000;
const LANE_PAGE: usize = 128;

pub(super) fn register(add: &mut mcp::Register<'_>) {
    let ids = array(string(80), TRACKS);
    let frame = int(0, LAST.into());
    let mut curve = array(num(0., 1.), 4);
    curve["minItems"] = json!(4);
    add(
        "select_bones",
        "同じモデルのボーンをまとめて選択します。list_tracks の trackId を指定し、先頭を操作対象にします。キーは変更しません。",
        false,
        json!({"trackIds":ids}),
        &["trackIds"],
    );
    add(
        "edit_keys",
        "各トラックの from～to F のキーを一括編集します。move は移動、copy は複製、mirror は左右反転して複製。いずれも at が移動先の先頭です。stretch は at～end F に伸縮。reverse は時間反転、delete は削除。重複は上書きしません。",
        false,
        json!({"trackIds":ids,"from":frame,"to":frame,
            "operation":choices(&["move","copy","mirror","stretch","reverse","delete"]),
            "at":frame,"end":frame}),
        &["trackIds", "from", "to", "operation"],
    );
    add(
        "set_key_curves",
        "ボーン、カメラ、アクセサリの from～to F のキーに補間を一括設定します。axes は list_tracks の軸番号、curve は各値が 0～1 の [x1,y1,x2,y2]。回転の3軸は共通です。",
        false,
        json!({"trackIds":ids,"from":frame,"to":frame,"axes":array(int(0,7),8),"curve":curve}),
        &["trackIds", "from", "to", "axes", "curve"],
    );
    add(
        "list_motion_clips",
        "モーションクリップの配置、元の動きとのブレンド、対象トラックを確認します。actorId で絞り込み、続きは nextOffset、各クリップの残りの行は clipId と nextLaneOffset で取得します。",
        true,
        json!({"actorId":string(32),"clipId":string(545),"offset":int(0,1_000_000),
            "limit":int(1,32),"laneOffset":int(0,1_000_000)}),
        &[],
    );
    add(
        "create_motion_clip",
        "同じモデルのボーンと表情から、指定範囲の最初のキーと最後のキーの間にモーションクリップを作ります。元の動きは保持します。",
        false,
        json!({"trackIds":ids,"from":frame,"to":frame}),
        &["trackIds", "from", "to"],
    );
    add(
        "edit_motion_clip",
        "clipId を指定します。position は start～end F に再配置、duplicate は start F に複製、blend は head・tail のフレーム数と smooth、mute は muted を指定。remove はクリップを削除して元の動きに戻します。",
        false,
        json!({"clipId":string(545),"operation":choices(&["position","duplicate","blend","mute","remove"]),
            "start":frame,"end":frame,"head":frame,"tail":frame,
            "smooth":{"type":"boolean"},"muted":{"type":"boolean"}}),
        &["operation", "clipId"],
    );
}

fn targets(d: &Document, args: &Value) -> Result<Vec<Target>> {
    let ids = args["trackIds"].as_array().context("trackIds を指定してください")?;
    ensure!((1..=TRACKS).contains(&ids.len()), "トラックは 1～{TRACKS} 件で指定してください");
    let mut seen = BTreeSet::new();
    ids.iter()
        .map(|id| {
            let target = mcp::resolve(d, &json!({"trackId":id}))?;
            ensure!(
                mcp::track_id(d, &target).as_deref() == id.as_str() || id=="camera" || id=="light",
                "list_tracks から対象を選び直してください"
            );
            ensure!(seen.insert(target.clone()), "同じトラックが複数回指定されています");
            Ok(target)
        })
        .collect()
}

fn select(d: &mut Document, args: &Value) -> Result<Value> {
    let tracks = targets(d, args)?;
    let Target::Bone(i, _) = &tracks[0] else { bail!("ボーンを指定してください") };
    let mut names = BTreeSet::new();
    for target in &tracks {
        let Target::Bone(actor, name) = target else { bail!("ボーンを指定してください") };
        ensure!(actor == i, "同じモデルのボーンを指定してください");
        names.insert(name.clone());
    }
    d.timeline.clear_key_pick();
    d.choose_scene_row(tracks[0].clone());
    d.apply_rows(names);
    d.timeline.cache = None;
    Ok(json!({"selected":tracks.len(),"activeTrackId":args["trackIds"][0]}))
}

fn frame(args: &Value, field: &str) -> Result<u32> {
    args[field]
        .as_u64()
        .filter(|&f| f <= LAST as u64)
        .map(|f| f as u32)
        .with_context(|| format!("{field} は 0～{LAST} の整数で指定してください"))
}

fn arguments(args: &Value, all: &[&str], required: &[&str]) -> Result<()> {
    for &name in all {
        ensure!(
            required.contains(&name) == args.get(name).is_some(),
            "操作に必要な引数を確認してください（{name}）"
        );
    }
    Ok(())
}

fn key_group(d: &Document, args: &Value, from: u32, to: u32) -> Result<Group> {
    ensure!(from <= to, "開始フレームが終了より後です");
    let mut group = Group::new();
    let mut left = KEY_LIMIT;
    for t in targets(d, args)? {
        let (_, frames) = t.frame_page(&d.scene, from, to, left + 1);
        ensure!(!frames.is_empty(), "「{}」の指定範囲にキーがありません", t.caption(&d.scene));
        ensure!(frames.len() <= left, "キー数が多いため、範囲を分けてください");
        left -= frames.len();
        group.insert(t, frames.into_iter().collect());
    }
    Ok(group)
}

fn check_span(d: &Document, t: &Target, from: u32, to: u32) -> Result<()> {
    if let Target::Bone(i, _) | Target::Face(i, _) = t {
        ensure!(
            !d.clips.iter().any(|c| c.actor == *i
                && c.start <= to
                && from <= c.end()
                && c.lanes.iter().any(|lane| lane.target(*i) == *t)),
            "「{}」の指定範囲がクリップと重なります。範囲を分けてください",
            t.caption(&d.scene)
        );
    }
    Ok(())
}

fn mirrored(d: &Document, t: &Target) -> Result<Target> {
    let dst = match t {
        Target::Bone(i, n) => Target::Bone(*i, opposite(n)),
        Target::Face(i, n) => Target::Face(*i, opposite(n)),
        _ => t.clone(),
    };
    ensure!(mcp::track_id(d, &dst).is_some(), "「{}」の反転先がありません", t.caption(&d.scene));
    Ok(dst)
}

fn edit_keys(d: &mut Document, args: &Value, group: Group, from: u32, to: u32) -> Result<Value> {
    let op = mcp::text_field(args, "operation")?;
    let required: &[&str] = match op {
        "move" | "copy" | "mirror" => &["at"],
        "stretch" => &["at", "end"],
        "delete" | "reverse" => &[],
        _ => bail!("キーの編集方法を指定してください"),
    };
    arguments(args, &["at", "end"], required)?;
    let at = if args.get("at").is_some() { frame(args, "at")? } else { from };
    let end = if op == "stretch" {
        let end = frame(args, "end")?;
        ensure!(from < to && at < end, "伸縮前と伸縮後の区間は 2 フレーム以上にしてください");
        end
    } else {
        at + (to - from)
    };
    ensure!(end <= LAST, "配置先がフレームの上限を超えます");
    let copy = matches!(op, "copy" | "mirror");
    let map = |f: u32| match op {
        "delete" => None,
        "reverse" => Some(to - (f - from)),
        "stretch" => {
            let length = (to - from) as u64;
            Some(at + (((f - from) as u64 * (end - at) as u64 + length / 2) / length) as u32)
        }
        _ => Some(at + (f - from)),
    };
    let mut output = Vec::new();
    let mut flags = Vec::new();
    let mut selection = Group::new();
    let mut total = 0;
    for (src, frames) in group {
        let dst = if op == "mirror" { mirrored(d, &src)? } else { src.clone() };
        check_span(d, &src, from, to)?;
        if !copy {
            ensure!(
                !d.mmd_keys || !frames.contains(&0) || map(0) == Some(0),
                "MMD 操作では 0 F のキーを移動、削除できません"
            );
        }
        if op != "delete" {
            check_span(d, &dst, at, end)?;
        }
        let mut keys = dst.read(&d.scene);
        let mut off = d.bone_flags(&dst).to_vec();
        let selected = if copy {
            let mut source = src.read_selected(&d.scene, &frames);
            if op == "mirror" {
                source.mirror();
            }
            let first = frames.first().copied().context("キーがありません")?;
            let placed = keys.paste(&source, &frames, at + (first - from));
            ensure!(placed.len() == frames.len(), "「{}」の複製先にキーがあります", dst.caption(&d.scene));
            off.extend(d.bone_flags(&src).iter().filter(|&&f| frames.contains(&f)).filter_map(|&f| map(f)));
            placed
        } else {
            off = off.into_iter().filter_map(|f| if frames.contains(&f) { map(f) } else { Some(f) }).collect();
            if op == "delete" {
                keys.remove(&frames);
                ensure!(
                    !matches!(&keys, Keys::Accessory(keys) if keys.is_empty()),
                    "アクセサリのキーは 1 件以上残してください"
                );
                Selection::new()
            } else {
                if frames.iter().all(|&f| map(f) == Some(f)) {
                    continue;
                }
                if op == "reverse" {
                    keys.reverse_selected_curves(&frames, from, to);
                }
                keys.retime_checked(&frames, &map).map_err(|err| match err {
                    RetimeError::Overlap(f) => {
                        anyhow::anyhow!("「{}」の {f} F にキーが重なります", src.caption(&d.scene))
                    }
                    RetimeError::MissingKey(f) => {
                        anyhow::anyhow!("「{}」の {f} F にキーがありません", src.caption(&d.scene))
                    }
                    RetimeError::OutOfRange => anyhow::anyhow!("フレームが範囲外です"),
                })?
            }
        };
        total += frames.len();
        ensure!(selection.insert(dst.clone(), selected).is_none(), "配置先のトラックが重複しています");
        flags.push((dst.clone(), off));
        output.push((dst, keys));
    }
    if !output.is_empty() {
        let mut before = d.replace_tracks(output);
        before.view_target = Some(d.target.clone());
        if let Some(&last) = selection.values().filter_map(|v| v.last()).max() {
            d.extend(last)
        }
        d.timeline.clear_key_pick();
        d.set_group(selection);
        before.graph_selection = Some(d.sel.clone());
        d.commit(before);
        for (t, off) in flags {
            d.record_flags(&t, off);
        }
        d.timeline.cache = None;
    }
    Ok(json!({"operation":op,"updated":total,"end":d.scene.end}))
}

fn curves(d: &mut Document, args: &Value, group: Group, from: u32, to: u32) -> Result<Value> {
    let axes = args["axes"].as_array().context("axes を指定してください")?;
    ensure!(!axes.is_empty(), "補間を設定する軸を指定してください");
    let values = args["curve"].as_array().context("curve を指定してください")?;
    ensure!(values.len() == 4, "補間は [x1,y1,x2,y2] を指定してください");
    let mut curve = [0u8; 4];
    for (out, v) in curve.iter_mut().zip(values) {
        let n = v.as_f64().filter(|n| (0.0..=1.0).contains(n)).context("補間は 0～1 で指定してください")?;
        *out = (n * 127.).round() as u8;
    }
    let mut updates = Vec::new();
    let mut changed = 0;
    for (t, frames) in group {
        check_span(d, &t, from, to)?;
        let mut mask = 0u8;
        for axis in axes {
            let i = axis.as_u64().filter(|&i| i < 8).context("軸の番号を確認してください")?;
            let lane = t.curve_lane(i as usize).context("このトラックまたは軸には補間を設定できません")?;
            mask |= 1 << lane;
        }
        let mut keys = t.read(&d.scene);
        if keys.transform_curves(&frames, mask, |_, _| curve) {
            changed += frames
                .iter()
                .filter(|&&f| {
                    t.curves_at(&d.scene, f).is_some_and(|lanes| {
                        lanes.iter().enumerate().any(|(i, v)| mask & (1 << i) != 0 && *v != curve)
                    })
                })
                .count();
            updates.push((t, keys));
        }
    }
    if !updates.is_empty() {
        let mut before = d.replace_tracks(updates);
        before.view_target = Some(d.target.clone());
        d.commit_curve_edit(before);
        d.timeline.cache = None;
    }
    Ok(json!({"updated":changed,"curve":curve.map(|v|v as f64/127.)}))
}

// Native clip IDs are unique only within an actor.
pub(super) fn clip_id(d: &Document, c: &StudioClip) -> String {
    format!("{}/{}", mcp::actor_id(d, c.actor), c.id)
}

fn clip_info(d: &Document, clip: &StudioClip, offset: usize) -> Value {
    let lanes = clip
        .lanes
        .iter()
        .skip(offset)
        .take(LANE_PAGE)
        .map(|lane| {
            let track = lane.target(clip.actor);
            json!({"trackId":mcp::track_id(d,&track),"keys":lane.len()})
        })
        .collect::<Vec<_>>();
    let next = offset + lanes.len();
    json!({"clipId":clip_id(d,clip),"name":clip.name,"actorId":mcp::actor_id(d,clip.actor),
        "start":clip.start,"end":clip.end(),"muted":clip.muted(),
        "blend":clip.layer.as_ref().map(|l|l.blend),"lanes":lanes,
        "laneCount":clip.lanes.len(),"nextLaneOffset":(next<clip.lanes.len()).then_some(next)})
}

fn list(d: &Document, args: &Value) -> Result<Value> {
    let actor =
        args.get("actorId").map(|_| mcp::resolve_actor(d, mcp::text_field(args, "actorId")?)).transpose()?;
    let id = args.get("clipId").map(|_| mcp::text_field(args, "clipId")).transpose()?;
    let start = mcp::number(args, "offset", 0) as usize;
    let limit = mcp::number(args, "limit", 12).clamp(1, 32) as usize;
    let lane = mcp::number(args, "laneOffset", 0) as usize;
    ensure!(lane == 0 || id.is_some(), "行の続きは clipId も指定してください");
    let mut total = 0usize;
    let mut clips = Vec::new();
    for c in &d.clips {
        if c.layer.is_none() || actor.is_some_and(|a| a != c.actor) {
            continue;
        }
        ensure!(c.actor < d.scene.actors.len(), "対象モデルを確認してください");
        if id.is_some_and(|s| s != clip_id(d, c)) {
            continue;
        }
        if total >= start && clips.len() < limit {
            clips.push(clip_info(d, c, lane));
        }
        total += 1;
    }
    let next = start + clips.len();
    Ok(json!({"clips":clips,"total":total,"nextOffset":(next<total).then_some(next)}))
}

pub(super) fn read(e: &Editor, name: &str, args: &Value) -> Result<Value> {
    ensure!(name == "list_motion_clips", "対象の操作を確認してください");
    list(e.d(), args)
}

fn create(d: &mut Document, group: Group) -> Result<Value> {
    let first = group.keys().next().context("キーを指定してください")?.clone();
    let actor = match &first {
        Target::Bone(i, _) | Target::Face(i, _) => *i,
        _ => bail!("ボーンか表情を指定してください"),
    };
    let lo = group.values().filter_map(|v| v.first()).min().copied().context("キーがありません")?;
    let hi = group.values().filter_map(|v| v.last()).max().copied().context("キーがありません")?;
    for t in group.keys() {
        ensure!(
            matches!(t,Target::Bone(i,_)|Target::Face(i,_) if *i==actor),
            "同じモデルのボーンか表情を指定してください"
        );
        check_span(d, t, lo, hi)?;
    }
    d.choose_scene_row(first);
    d.timeline.clear_key_pick();
    d.set_group(group);
    keyframes::clip(d, None, None, Control::Create)?;
    let clip = d.clips.last().context("クリップが見つかりません")?;
    Ok(clip_info(d, clip, 0))
}

fn change(d: &mut Document, args: &Value) -> Result<Value> {
    let clip_id = mcp::text_field(args, "clipId")?;
    let (key, id) = clip_id.split_once('/').context("list_motion_clips から対象を選び直してください")?;
    let actor = mcp::resolve_actor(d, key)?;
    let find = |c: &&StudioClip| c.actor == actor && c.id == id && c.layer.is_some();
    let c = d.clips.iter().find(find).context("list_motion_clips から対象を選び直してください")?;
    let op = mcp::text_field(args, "operation")?;
    let required: &[&str] = match op {
        "position" => &["start", "end"],
        "duplicate" => &["start"],
        "blend" => &["head", "tail", "smooth"],
        "mute" => &["muted"],
        "remove" => &[],
        _ => bail!("クリップの編集方法を指定してください"),
    };
    arguments(args, &["start", "end", "head", "tail", "smooth", "muted"], required)?;
    let first = c.lanes.first().context("トラックがありません")?.target(c.actor);
    let cmd = match op {
        "position" | "duplicate" => {
            let start = frame(args, "start")?;
            let end = if op == "position" { frame(args, "end")? } else { start + c.duration };
            ensure!(start <= end && end <= LAST, "配置先の範囲を確認してください");
            if op == "duplicate" {
                ensure!(c.duplicate_span(start)?.0 == start, "複製先が元のクリップと重なります");
                for l in &c.lanes {
                    check_span(d, &l.target(actor), start, end)?;
                }
                let source = c.clone();
                if d.actor != actor {
                    d.choose_scene_row(first);
                }
                let conflict = d.place_library_clip_at(source, Placement::Independent, start, false)?;
                ensure!(conflict.is_none(), "配置先のキーを確認してください");
                let placed = d.clips.last().context("複製したクリップがありません")?;
                return Ok(clip_info(d, placed, 0));
            } else {
                Control::Position { start, end }
            }
        }
        "blend" => {
            let (head, tail) = (frame(args, "head")?, frame(args, "tail")?);
            ensure!(head + tail <= c.duration, "ブレンドの合計がクリップの長さを超えます");
            Control::Blend {
                head,
                tail,
                smooth: args["smooth"].as_bool().context("smooth を指定してください")?,
            }
        }
        "mute" => {
            if c.muted() == args["muted"].as_bool().context("muted を指定してください")? {
                return Ok(clip_info(d, c, 0));
            }
            Control::Toggle
        }
        "remove" => Control::Remove,
        _ => bail!("クリップの編集方法を指定してください"),
    };
    if d.actor != actor {
        d.choose_scene_row(first);
    }
    keyframes::clip(d, Some(id.to_owned()), None, cmd)?;
    if op == "remove" {
        return Ok(json!({"removed":clip_id}));
    }
    let clip = d.clips.iter().find(find);
    Ok(clip_info(d, clip.context("対象のクリップがありません")?, 0))
}

fn apply(d: &mut Document, name: &str, args: &Value) -> Result<Value> {
    if let Some(reason) = d.clip_pick_blocker() {
        bail!("{reason}")
    }
    match name {
        "select_bones" => select(d, args),
        "edit_motion_clip" => change(d, args),
        "edit_keys" | "set_key_curves" | "create_motion_clip" => {
            let (from, to) = (frame(args, "from")?, frame(args, "to")?);
            let group = key_group(d, args, from, to)?;
            match name {
                "edit_keys" => edit_keys(d, args, group, from, to),
                "set_key_curves" => curves(d, args, group, from, to),
                _ => create(d, group),
            }
        }
        _ => bail!("対象の操作を確認してください"),
    }
}

pub(super) fn edit(e: &mut Editor, name: &str, args: &Value) -> Result<Value> {
    apply(e.dm(), name, args)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multiple_rows_validate_before_writing_and_undo_together() -> Result<()> {
        let mut d = Document::new(crate::test_scene::scene(), None);
        let l = Target::Bone(0, "左腕".into());
        let r = Target::Bone(0, "右腕".into());
        let left = mcp::track_id(&d, &l).unwrap();
        let right = mcp::track_id(&d, &r).unwrap();
        let ids = json!([left, right]);
        select(&mut d, &json!({"trackIds":ids}))?;
        assert_eq!(d.target, l);
        assert_eq!(d.timeline.selected_rows.len(), 2);
        d.scene.actors[0].motion.physics_off.insert("右腕".into(), vec![30]);
        let initial = d.changed;
        let bad = json!({"operation":"stretch","trackIds":ids,"from":30,"to":90,"at":150,"end":151});
        assert!(apply(&mut d, "edit_keys", &bad).is_err());
        assert_eq!(d.changed, initial);
        let copy = json!({"operation":"copy","trackIds":[left],"from":30,"to":60,"at":150});
        apply(&mut d, "edit_keys", &copy)?;
        let move_both = json!({"operation":"move","trackIds":ids,"from":30,"to":60,"at":150});
        let after_copy = d.changed;
        assert!(apply(&mut d, "edit_keys", &move_both).is_err());
        assert_eq!(d.changed, after_copy);
        assert!(!r.has_key(&d.scene, 150));
        d.history(false);
        assert!(!l.has_key(&d.scene, 150));
        apply(&mut d, "edit_keys", &move_both)?;
        assert!(l.has_key(&d.scene, 180) && r.has_key(&d.scene, 150));
        assert_eq!(d.bone_flags(&r), [150]);
        d.history(false);
        assert_eq!(d.bone_flags(&r), [30]);
        assert!(l.has_key(&d.scene, 60) && r.has_key(&d.scene, 30));
        let mirror = json!({"operation":"mirror","trackIds":[right],"from":30,"to":30,"at":160});
        apply(&mut d, "edit_keys", &mirror)?;
        assert!(l.has_key(&d.scene, 160) && !r.has_key(&d.scene, 160));
        assert_eq!(d.bone_flags(&l), [160]);
        let delete = json!({"operation":"delete","trackIds":[left],"from":160,"to":160});
        apply(&mut d, "edit_keys", &delete)?;
        assert!(!l.has_key(&d.scene, 160) && d.bone_flags(&l).is_empty());
        d.mmd_keys = true;
        assert!(
            apply(&mut d, "edit_keys", &json!({"operation":"delete","trackIds":[left],"from":0,"to":60}))
                .is_err()
        );
        assert!(l.has_key(&d.scene, 0) && l.has_key(&d.scene, 60));
        Ok(())
    }

    #[test]
    fn time_reversal_flips_incoming_segments_and_is_reversible() -> Result<()> {
        let mut d = Document::new(crate::test_scene::scene(), None);
        let r = Target::Bone(0, "右腕".into());
        let ids = json!([mcp::track_id(&d, &r)]);
        let setup = json!({"trackIds":ids,"from":60,"to":60,"axes":[3,4,5],"curve":[0,0,0,1]});
        apply(&mut d, "set_key_curves", &setup)?;
        let before = d.scene.actors[0].motion.bones["右腕"].clone();
        let reverse = json!({"operation":"reverse","trackIds":ids,"from":30,"to":90});
        apply(&mut d, "edit_keys", &reverse)?;
        assert_eq!(r.curve_at(&d.scene, 90, 3), Some([127, 0, 127, 127]));
        assert_eq!(r.curve_at(&d.scene, 30, 4), Some(before[1].curves[3]));
        apply(&mut d, "edit_keys", &reverse)?;
        assert_eq!(d.scene.actors[0].motion.bones["右腕"], before);
        Ok(())
    }

    #[test]
    fn motion_clip_lifecycle_keeps_the_original_motion() -> Result<()> {
        let mut d = Document::new(crate::test_scene::scene(), None);
        let r = Target::Bone(0, "右腕".into());
        let ids = json!([mcp::track_id(&d, &r)]);
        let original = d.scene.actors[0].motion.bones["右腕"].clone();
        let clip = apply(&mut d, "create_motion_clip", &json!({"trackIds":ids,"from":30,"to":90}))?;
        let id = &clip["clipId"];
        let run = |d: &mut Document, mut a: Value| {
            a["clipId"] = id.clone();
            apply(d, "edit_motion_clip", &a)
        };
        let position = run(&mut d, json!({"operation":"position","start":60,"end":120}))?;
        assert_eq!(position["start"], 60);
        let blend = run(&mut d, json!({"operation":"blend","head":4,"tail":5,"smooth":true}))?;
        assert_eq!(blend["blend"]["tail"], 5);
        assert!(run(&mut d, json!({"operation":"duplicate","start":80})).is_err());
        let duplicate = run(&mut d, json!({"operation":"duplicate","start":200}))?;
        assert_ne!(duplicate["clipId"], *id);
        assert_eq!(list(&d, &json!({}))?["total"], 2);
        d.history(false);
        assert_eq!(list(&d, &json!({}))?["total"], 1);
        assert!(
            apply(&mut d, "edit_keys", &json!({"operation":"delete","trackIds":ids,"from":60,"to":120}))
                .is_err()
        );
        assert_eq!(run(&mut d, json!({"operation":"mute","muted":true}))?["muted"], true);
        run(&mut d, json!({"operation":"remove"}))?;
        assert_eq!(d.scene.actors[0].motion.bones["右腕"], original);
        assert_eq!(list(&d, &json!({}))?["total"], 0);
        Ok(())
    }
}
