//! Dialogue uses the editor's phrase layers. A preset can only refer to
//! the in-memory catalog already loaded by the user, never to a file name.
use super::*;
use crate::{
    clips::{Action as ClipAction, Placement},
    focus::Focus,
    lip::studio::{self, Control},
    presets::Compatibility,
};
use mcp::{number, text_field};

pub(super) fn register(add: &mut mcp::Register<'_>) {
    let frame = int(0, 1_000_000);
    let flag = json!({"type":"boolean"});
    let unit = num(0., 1.);
    let actor = string(32);
    let percent = int(0, 100);
    add(
        "select_actor",
        "表情や視線を編集するモデルを選択します。actorId は get_scene で確認します。",
        false,
        json!({"actorId":actor}),
        &["actorId"],
    );
    add(
        "get_dialogue",
        "選択中のモデルのセリフ、母音、開き、視線、まばたきと読み込み済みの譜面を取得します。slot を指定すると音ごとに取得します。",
        true,
        json!({"actorId":actor,"slot":frame,"offset":frame,"limit":int(1,100)}),
        &["actorId"],
    );
    add(
        "edit_dialogue",
        "セリフを編集します。reading はかなの text と [start,end) で追加。既存の変更には slot、音の変更には note も指定。どちらも0始まり。score は読込済みの part を使います。",
        false,
        json!({"actorId":actor,"slot":frame,"op":choices(&["reading","score","range","enable","remove","even","space","gain","duration","level","vowel","lock","ease","release","join","insert","removePause"]),
            "text":string(1024),"start":frame,"end":frame,"part":frame,"song":flag,"active":flag,"gain":unit,"note":frame,
            "frames":int(1,1_000_000),"ripple":flag,"level":unit,"vowel":choices(&["あ","い","う","え","お","closed"]),
            "point":percent,"side":int(0,1),"curve":int(0,3),"all":flag,"pause":flag}),
        &["actorId", "op"],
    );
    add(
        "set_blink",
        "まばたきの中心 frame、長さ duration、強さ gain を指定。既存キーを置換するには replace が必要です。",
        false,
        json!({"actorId":actor,"trackId":string(100),"frame":frame,"duration":int(2,300),"gain":unit,"replace":flag}),
        &["actorId", "frame", "duration"],
    );
    add(
        "set_gaze",
        "視線をカメラ、ボーン、アクセサリ、座標に向けます。eyes・head・neck は0～100。clear は追従を解除します。",
        false,
        json!({"actorId":actor,"target":choices(&["camera","track","point","clear"]),"trackId":string(100),
             "point":{"type":"array","minItems":3,"maxItems":3,"items":num(-1_000_000.,1_000_000.)},
             "eyes":percent,"head":percent,"neck":percent}),
        &["actorId", "target"],
    );
    add(
        "list_presets",
        "M3WE のプリセット一覧で読み込んだ項目と、選択中のモデルでの使用可否を取得します。",
        true,
        json!({"actorId":actor,"offset":frame,"limit":int(1,100)}),
        &["actorId"],
    );
    add(
        "place_preset",
        "一覧の presetId と開始 frame を指定して独立したクリップを配置します。元のキーとプリセットは維持します。",
        false,
        json!({"actorId":actor,"presetId":string(64),"frame":frame,"gain":num(0.,10.),"duration":int(1,1_000_000)}),
        &["actorId", "presetId", "frame"],
    );
}

fn active(d: &Document, args: &Value) -> Result<usize> {
    ensure!(!d.is_sequence(), "元のシーンを開いてください");
    let actor = mcp::resolve_actor(d, text_field(args, "actorId")?)?;
    ensure!(
        actor == d.actor && d.scene.actors[actor].accessory.is_empty(),
        "select_actor で対象のモデルを選んでください"
    );
    Ok(actor)
}

fn dialogue(d: &Document, args: &Value) -> Result<Value> {
    let actor = active(d, args)?;
    let offset = number(args, "offset", 0) as usize;
    let limit = number(args, "limit", 50) as usize;
    let regions = &d.lyrics.regions;
    let mut data = json!({"actorId":args["actorId"],"gaze":crate::gaze::state(&d.scene,actor),
        "blink":Compatibility::new(d).blink_target()});
    let total;
    if let Some(slot) = args["slot"].as_u64() {
        let r = regions.get(slot as usize).filter(|r| r.actor == actor).context("対象のセリフがありません")?;
        data["slot"] = json!(slot);
        data["mapping"] = json!(r.mapping);
        data["start"] = json!(r.start);
        data["end"] = json!(r.end);
        data["gain"] = json!(r.gain);
        data["active"] = json!(r.layer != Some(false));
        data["notes"]=json!(r.notes.iter().enumerate().skip(offset).take(limit).map(|(i,n)|
            json!({"note":i,"text":n.text,"start":n.lo,"end":n.hi,"vowel":n.vowel.and_then(|v|["あ","い","う","え","お"].get(v).copied()),
                   "shape":n.shape,"level":n.level,"locked":n.lock,"ease":n.ease,"release":n.close,"join":n.join})).collect::<Vec<_>>());
        total = r.notes.len();
    } else {
        let rows = regions.iter().enumerate().filter(|(_, r)| r.actor == actor);
        total = rows.clone().count();
        data["phrases"] = json!(rows.skip(offset).take(limit).map(|(i,r)|
            json!({"slot":i,"text":r.text.chars().take(1024).collect::<String>(),"start":r.start,"end":r.end,
                "noteCount":r.notes.len(),"gain":r.gain,"active":r.layer!=Some(false)})).collect::<Vec<_>>());
        data["scores"] = json!(
            d.lyrics
                .score
                .iter()
                .enumerate()
                .take(100)
                .map(|(i, p)| json!({"part":i,"name":p.name,"noteCount":p.notes.len()}))
                .collect::<Vec<_>>()
        );
    }
    data["total"] = json!(total);
    data["nextOffset"] = json!((offset + limit < total).then_some(offset + limit));
    Ok(data)
}

fn list(e: &Editor, args: &Value) -> Result<Value> {
    let d = e.d();
    active(d, args)?;
    let (generation, items) = e.library.loaded_presets()?;
    let compatibility = Compatibility::new(d);
    let offset = number(args, "offset", 0) as usize;
    let limit = number(args, "limit", 50) as usize;
    let presets=items.iter().enumerate().skip(offset).take(limit).map(|(i,item)|{
        let fit=compatibility.fit(item);
        json!({"presetId":format!("{generation}-{i}"),"name":item.name,"duration":item.duration(),
            "kind":item.kind(),"gain":item.original_gain(),"matched":fit.matched(),"missing":fit.unmatched.len()})
    }).collect::<Vec<_>>();
    let next = offset + presets.len();
    Ok(json!({"items":presets,"total":items.len(),"nextOffset":(next<items.len()).then_some(next),
        "loaded":generation!=0}))
}

pub(super) fn read(e: &Editor, name: &str, args: &Value) -> Result<Value> {
    match name {
        "get_dialogue" => dialogue(e.d(), args),
        "list_presets" => list(e, args),
        _ => bail!("表情の操作を確認してください"),
    }
}

fn edit_dialogue(d: &mut Document, args: &Value, defaults: [u8; 2]) -> Result<Value> {
    active(d, args)?;
    let slot = args["slot"].as_u64().map(|n| n as usize);
    let op = text_field(args, "op")?;
    let index = slot.unwrap_or(d.lyrics.regions.len());
    ensure!(slot.is_some() || matches!(op, "reading" | "score"), "slot でセリフを指定してください");
    let integer = |k: &str| -> Result<u32> {
        Ok(u32::try_from(args[k].as_u64().with_context(|| format!("{k} を指定してください"))?)?)
    };
    let flag = |k: &str| args[k].as_bool().with_context(|| format!("{k} を指定してください"));
    let value = |k: &str| args[k].as_f64().map(|v| v as f32).with_context(|| format!("{k} を指定してください"));
    let note = || integer("note").map(|i| i as usize);
    let point = args["point"].as_u64().map(|v| v as u8);
    let ripple = args["ripple"].as_bool().unwrap_or(false);
    let (cmd, fields): (_, &[&str]) = match op {
        "reading" => (
            Control::Reading {
                text: text_field(args, "text")?.into(),
                start: integer("start")?,
                end: integer("end")?,
            },
            &["text", "start", "end"],
        ),
        "score" => (
            Control::Score {
                part: integer("part")? as usize,
                start: integer("start")? as i64,
                song: flag("song")?,
            },
            &["part", "start", "song"],
        ),
        "range" => (Control::Range { start: integer("start")?, end: integer("end")? }, &["start", "end"]),
        "enable" => (Control::Enable { active: flag("active")? }, &["active"]),
        "remove" => (Control::Remove, &[]),
        "even" => (Control::Even, &[]),
        "space" => (Control::Space { frames: integer("frames")? }, &["frames"]),
        "gain" => (Control::Gain { gain: value("gain")? }, &["gain"]),
        "duration" => (
            Control::Duration { note: note()?, frames: integer("frames")?, ripple },
            &["note", "frames", "ripple"],
        ),
        "level" => (Control::Level { note: note()?, level: value("level")? }, &["note", "level"]),
        "lock" => (Control::Lock { note: note()? }, &["note"]),
        "vowel" => {
            let v = text_field(args, "vowel")?;
            let vowel = ["あ", "い", "う", "え", "お"].iter().position(|value| *value == v);
            ensure!(vowel.is_some() || v == "closed", "母音を選んでください");
            (Control::Vowel { note: note()?, vowel }, &["note", "vowel"])
        }
        "ease" => (
            Control::Ease {
                note: note()?,
                side: integer("side")? as usize,
                curve: integer("curve")? as u8,
                all: args["all"].as_bool().unwrap_or(false),
            },
            &["note", "side", "curve", "all"],
        ),
        "release" => (Control::Release { note: note()?, point }, &["note", "point"]),
        "join" => (Control::Join { note: note()?, value: point }, &["note", "point"]),
        "insert" => {
            (Control::Insert { at: note()?, pause: flag("pause")?, ripple }, &["note", "pause", "ripple"])
        }
        "removePause" => (Control::RemovePause { note: note()?, ripple }, &["note", "ripple"]),
        _ => bail!("セリフの操作を確認してください"),
    };
    ensure!(
        args.as_object()
            .unwrap()
            .keys()
            .all(|k| matches!(k.as_str(), "projectId" | "revision" | "actorId" | "op" | "slot")
                || fields.contains(&k.as_str())),
        "この操作で使わない項目が指定されています"
    );
    studio::edit(d, slot, cmd, defaults)?;
    if op == "remove" {
        return Ok(json!({"removed":index}));
    }
    dialogue(d, &json!({"actorId":args["actorId"],"slot":index}))
}

fn blink(d: &mut Document, args: &Value) -> Result<Value> {
    let actor = active(d, args)?;
    let name = if args.get("trackId").is_some() {
        let Target::Face(i, n) = mcp::resolve(d, args)? else {
            bail!("目のモーフを指定してください")
        };
        ensure!(
            i == actor && Compatibility::new(d).eyes().any(|(_, eye)| eye == n),
            "同じモデルの目のモーフを指定してください"
        );
        n
    } else {
        Compatibility::new(d).blink_target().context("まばたき用の目のモーフを指定してください")?.to_owned()
    };
    let frame = number(args, "frame", 0);
    let duration = number(args, "duration", 7);
    let gain = args["gain"].as_f64().unwrap_or(1.) as f32;
    let keys = crate::express::blink(frame, duration, gain);
    let from = keys.first().context("まばたきの範囲を確認してください")?.frame;
    let to = keys.last().unwrap().frame;
    let target = Target::Face(actor, name.clone());
    ensure!(
        args["replace"] == true || target.frame_page(&d.scene, from, to, 1).1.is_empty(),
        "この範囲にはキーがあります。置き換える場合は replace を true にしてください"
    );
    let count = keys.len();
    d.expressions(vec![(name, keys)], from, to)?;
    Ok(json!({"trackId":mcp::track_id(d,&target),"from":from,"to":to,"keys":count}))
}

fn gaze(d: &mut Document, args: &Value) -> Result<Value> {
    let actor = active(d, args)?;
    let target = text_field(args, "target")?;
    let revision = d.changed.to_string();
    ensure!(
        (target == "track") == args.get("trackId").is_some()
            && (target == "point") == args.get("point").is_some(),
        "視線の対象と指定する項目を確認してください"
    );
    let setting = if target == "clear" {
        ensure!(["eyes", "head", "neck"].iter().all(|k| args.get(k).is_none()), "解除には強さを指定できません");
        None
    } else {
        let focus = match target {
            "camera" => None,
            "point" => Some(Focus::Point { xyz: serde_json::from_value(args["point"].clone())? }),
            "track" => Some(match mcp::resolve(d, args)? {
                Target::Bone(actor, bone) => Focus::Bone { actor, bone },
                Target::Accessory(actor) => Focus::Accessory { actor },
                _ => bail!("ボーンかアクセサリを指定してください"),
            }),
            _ => bail!("視線の対象を指定してください"),
        };
        let status = crate::gaze::state(&d.scene, actor).context("目・頭・首のボーンがありません")?;
        let channels = &status["channels"];
        let mut value = json!({"enabled":true,"focus":focus});
        let mut any = false;
        for (i, (key, default)) in [("eyes", 100), ("head", 30), ("neck", 10)].into_iter().enumerate() {
            let v = number(args, key, if channels[i] == true { default } else { 0 });
            ensure!(channels[i] == true || v == 0, "視線に使えないボーンの強さは0にしてください");
            any |= v > 0;
            value[key] = json!(v);
        }
        ensure!(any, "目、頭、首のいずれかの強さを指定してください");
        Some(serde_json::from_value(value)?)
    };
    crate::gaze::change(d, actor, revision, setting)?;
    Ok(json!({"gaze":crate::gaze::state(&d.scene,actor)}))
}

fn preset(e: &mut Editor, args: &Value) -> Result<Value> {
    active(e.d(), args)?;
    let (generation, items) = e.library.loaded_presets()?;
    let id = text_field(args, "presetId")?;
    let (index, mut item) = items
        .iter()
        .enumerate()
        .find(|(i, _)| format!("{generation}-{i}") == id)
        .map(|(i, item)| (i, item.clone()))
        .context("list_presets で対象を選び直してください")?;
    let start = number(args, "frame", 0);
    if let Some(frames) = args["duration"].as_u64() {
        ensure!(item.duration() > 0, "静止ポーズの長さは変更できません");
        item.trial_duration = Some(frames as u32);
    }
    let d = e.dm();
    ensure!(
        d.clip_state.conflict.is_none() && !d.has_clip_draft() && !d.shelf_preview_active(),
        "編集中のクリップやポーズを確認してください"
    );
    ensure!(Compatibility::new(d).fit(&item).unmatched.is_empty(), "このモデルにないトラックがあります");
    let mut clip = item.clip_for(d, 1., 1., false)?;
    if let Some(gain) = args["gain"].as_f64() {
        clip.set_gain(gain as f32);
    }
    if !clip.envelope && clip.lyrics.is_none() {
        clip.layer = Some(Default::default());
    }
    clip.validate()?;
    if let Some(count) = d.place_library_clip_at(clip, Placement::Independent, start, false)? {
        d.clip_action_inner(ClipAction::Cancel)?;
        bail!("{count}個の既存キーと重なります。別の位置を指定してください")
    }
    let placed = d.clips.last().context("配置したクリップを確認してください")?;
    Ok(json!({"presetId":format!("{generation}-{index}"),"clipId":super::motion::clip_id(d,placed),
        "start":placed.start,"end":placed.end()}))
}

pub(super) fn edit(e: &mut Editor, name: &str, args: &Value) -> Result<Value> {
    ensure!(!e.library.open && !e.library.busy, "プリセットの編集を完了してください");
    let defaults = e.prefs.mouth_ease;
    match name {
        "select_actor" => {
            let index = mcp::resolve_actor(e.d(), text_field(args, "actorId")?)?;
            ensure!(e.d().scene.actors[index].accessory.is_empty(), "モデルを選んでください");
            e.act(Action::Actor { index })?;
            Ok(json!({"actorId":mcp::actor_id(e.d(),e.d().actor)}))
        }
        "edit_dialogue" => edit_dialogue(e.dm(), args, defaults),
        "set_blink" => blink(e.dm(), args),
        "set_gaze" => gaze(e.dm(), args),
        "place_preset" => preset(e, args),
        _ => bail!("表情の操作を確認してください"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn notes_are_model_scoped_and_cannot_overlap() -> Result<()> {
        let mut d = Document::new(crate::test_scene::scene(), None);
        let id = mcp::actor_id(&d, 0);
        let line = json!({"actorId":id,"op":"reading","start":2,"end":28,"text":"ああ"});
        let r = edit_dialogue(&mut d, &line, [0, 0])?;
        assert_eq!(r["notes"][0]["vowel"], "あ");
        assert!(edit_dialogue(&mut d, &line, [0, 0]).is_err());
        let mut note = json!({"actorId":id,"op":"level","slot":0,"note":0,"level":0.25});
        let result = edit_dialogue(&mut d, &note, [0, 0])?;
        assert_eq!(result["notes"][0]["level"], 0.25);
        note["note"] = json!(1000);
        assert!(edit_dialogue(&mut d, &note, [0, 0]).is_err());
        assert_eq!(d.undo.len(), 2);
        d.history(false);
        d.history(false);
        assert!(d.lyrics.regions.is_empty());
        Ok(())
    }
    #[test]
    fn blink_protects_keys_and_gaze_has_its_own_undo() -> Result<()> {
        let mut d = Document::new(crate::test_scene::scene(), None);
        let id = mcp::actor_id(&d, 0);
        assert!(blink(&mut d, &json!({"actorId":id,"frame":21,"duration":7})).is_err());
        assert_eq!(blink(&mut d, &json!({"actorId":id,"frame":56,"duration":7}))?["keys"], 4);
        gaze(&mut d, &json!({"actorId":id,"target":"point","point":[0,5,-10],"head":60}))?;
        assert_eq!(crate::gaze::state(&d.scene, 0).unwrap()["setting"]["head"], 60);
        d.history(false);
        assert!(d.scene.rig.gaze.is_empty());
        assert_eq!(d.undo.len(), 1);
        Ok(())
    }
}
