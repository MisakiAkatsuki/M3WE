use super::*;
use crate::compositing::{Align, Blend, Channel, Effect, Kind, Layer, MISSING, SCENE, STAGE, Stack, Title};
use crate::desktop::sequence::Command;
use std::collections::BTreeMap;

pub(super) fn register(add: &mut mcp::Register<'_>) {
    let id = int(1, u32::MAX as i64);
    let frame = int(0, 1_000_000);
    let flag = json!({"type":"boolean"});
    let rgb = json!({"type":"array","minItems":3,"maxItems":3,"items":int(0,255)});
    let target = string(32);
    add(
        "get_composite",
        "調整レイヤーとテキスト、エフェクト、指定フレームでの値を取得します。cutId 指定時は元シーンの時刻です。",
        true,
        json!({"cutId":id,"frame":frame,"layerId":id,"offset":int(0,128),"limit":int(1,32)}),
        &[],
    );
    let title = object(
        json!({"body":string(4096),"font":string(31),"size":int(4,1024),"bold":flag,"align":choices(&["left","center","right"]),
        "fill":rgb,"outline":rgb,"stroke":int(0,64),"shadow":int(0,100),"x":num(-100000.,100000.),"y":num(-100000.,100000.),
        "rotation":num(-36000.,36000.),"scale":num(0.,2000.)}),
        &[],
    );
    add(
        "edit_layer",
        "add で調整レイヤー、title でテキストを作成。update と remove、before 指定の move には layerId が必要。target は scene、stage または actorId。",
        false,
        json!({"op":choices(&["add","title","update","move","remove"]),"cutId":id,"layerId":id,"before":id,
        "start":frame,"end":frame,"fadeIn":frame,"fadeOut":frame,"enabled":flag,"name":string(96),"target":target,
        "opacity":num(0.,100.),"frame":frame,"text":title,
        "mode":choices(&["normal","screen","add","multiply","overlay","soft","hard","light","dark","diff"])}),
        &["op"],
    );
    let param = object(json!({"name":string(24),"value":num(-100.,9999.),"frame":frame}), &["name", "value"]);
    add(
        "edit_effect",
        "レイヤーに色調補正・被写界深度などを追加、調整、削除します。params の各値に frame を付けるとキーになります。",
        false,
        json!({"op":choices(&["add","update","remove"]),"cutId":id,"layerId":id,"effectId":id,"enabled":flag,
        "kind":choices(&["color","curve","grade","lut","glow","blur","focus","vignette","grain","noise"]),
        "params":array(param,256),"focus":target,"backgroundOnly":flag,"depthMap":flag,
        "lut":choices(&["film","sky","dusk","faded","clean","clear","softPortrait","anime","cel","memory","teal","bleach","blueHour","goldenHour","highKey","concert","duotone","cel90","film8","instant"]),
        "dark":rgb,"light":rgb}),
        &["op", "layerId"],
    );
}

// A cut's stack is evaluated in source time, before the sequence-wide stack.
struct Scope<'a> {
    stack: &'a Stack,
    first: u32,
    last: u32,
    now: u32,
    cut: Option<u32>,
}
fn scope<'a>(d: &'a Document, a: &Value) -> Result<Scope<'a>> {
    if a.get("cutId").is_none() {
        return Ok(Scope { stack: &d.output.compositing, first: 0, last: d.scene.end, now: d.frame, cut: None });
    }
    ensure!(d.is_sequence(), "カットの編集にはシーケンスを開いてください");
    let id = number(a, "cutId", 0);
    let cuts = &d.book.as_ref().context("シーケンスがありません")?.meta.edit.cuts;
    let i = cuts.iter().position(|c| c.id == id).context("カットがありません")?;
    let spans = d.spans(cuts)?;
    let s = spans.get(i).context("カットがありません")?;
    Ok(Scope {
        stack: &cuts[i].effects,
        first: s.offset,
        last: s.offset + s.source_len - 1,
        now: s.source_time(d.frame as f32) as u32,
        cut: Some(id),
    })
}
fn target(d: &Document, v: &str) -> Result<i32> {
    Ok(match v {
        "scene" => SCENE,
        "stage" => STAGE,
        _ => {
            ensure!(!d.is_sequence(), "モデルの指定には元シーンを開いてください");
            mcp::resolve_actor(d, v)? as i32
        }
    })
}
fn label(d: &Document, id: i32) -> String {
    match id {
        SCENE => "scene".into(),
        STAGE => "stage".into(),
        MISSING => "missing".into(),
        i if i >= 0 && (i as usize) < d.scene.actors.len() => mcp::actor_id(d, i as usize),
        _ => "missing".into(),
    }
}

pub(super) fn view(d: &Document, a: &Value) -> Result<Value> {
    let s = scope(d, a)?;
    let f = number(a, "frame", s.now);
    ensure!((s.first..=s.last).contains(&f), "フレームは対象区間内で指定してください");
    let offset = number(a, "offset", 0) as usize;
    let limit = number(a, "limit", 16) as usize;
    let id = number(a, "layerId", 0);
    let items: Vec<_> = s.stack.layers.iter().filter(|l| id == 0 || l.id == id).collect();
    let total = items.len();
    ensure!(id == 0 || total > 0, "レイヤーがありません");
    let value = |ch: &Channel| json!({"value":ch.at(f as f32),"keyCount":ch.keys.len()});
    let layers:Vec<_>=items.into_iter().skip(offset).take(limit).map(|l|{
        let effects:Vec<_>=l.effects.iter().map(|e|{
            let params=e.params.iter().map(|(k,ch)|(k,value(ch))).collect::<BTreeMap<_,_>>();
            json!({"effectId":e.id,"kind":e.kind,"enabled":e.enabled,"params":params,"focus":label(d,e.focus),"depthMap":e.depth_map,
                "backgroundOnly":e.background_only,"lut":e.lut,"dark":e.dark,"light":e.light})
        }).collect();
        let text=l.text.as_ref().map(|t|json!({"body":t.body,"font":t.font,"size":t.size,"bold":t.bold,"align":t.align,
            "fill":t.fill,"outline":t.outline,"stroke":t.stroke,"shadow":t.shadow,"x":value(&t.x),"y":value(&t.y),
            "rotation":value(&t.rotation),"scale":value(&t.scale)}));
        json!({"layerId":l.id,"name":l.name,"enabled":l.enabled,"start":l.start,"end":l.end,"target":label(d,l.target),
            "opacity":value(&l.opacity),"mode":l.mode,"fadeIn":l.fade_in,"fadeOut":l.fade_out,"text":text,"effects":effects})
    }).collect();
    let next = offset + layers.len();
    Ok(
        json!({"cutId":s.cut,"frame":f,"start":s.first,"end":s.last,"layers":layers,"total":total,"nextOffset":(next<total).then_some(next)}),
    )
}

fn channel(value: f32) -> Channel {
    Channel { value, keys: Vec::new() }
}
fn set(ch: &mut Channel, v: f32, frame: Option<u32>, s: &Scope<'_>) -> Result<()> {
    if let Some(f) = frame {
        ensure!((s.first..=s.last).contains(&f), "キーの位置が区間外です");
        match ch.keys.binary_search_by_key(&f, |&(t, _)| t) {
            Ok(i) => ch.keys[i].1 = v,
            Err(i) => ch.keys.insert(i, (f, v)),
        }
    } else {
        ensure!(ch.keys.is_empty(), "既存のキーには frame を指定してください");
        ch.value = v;
    }
    Ok(())
}
fn frame(a: &Value) -> Option<u32> {
    a.get("frame").map(|_| number(a, "frame", 0))
}
fn assign<T: serde::de::DeserializeOwned>(a: &Value, k: &str, out: &mut T) -> Result<()> {
    if let Some(v) = a.get(k) {
        *out = serde_json::from_value(v.clone())?;
    }
    Ok(())
}
fn new_title(d: &Document, body: &str) -> Title {
    let (w, h) = d.output.size(&d.scene);
    let size = ((h + 7) / 14).clamp(14, 320);
    Title {
        body: body.to_string(),
        font: "Yu Gothic UI".into(),
        bold: true,
        size,
        spacing: 0,
        leading: 0,
        align: Align::Center,
        fill: [255; 3],
        outline: [24, 28, 38],
        stroke: (size + 14) / 28,
        shadow: 60,
        x: channel(w as f32 / 2.),
        y: channel((h as f32 * 0.8).round()),
        rotation: channel(0.),
        scale: channel(100.),
    }
}
fn next_id(stack: &Stack) -> Result<u32> {
    stack
        .layers
        .iter()
        .flat_map(|l| std::iter::once(l.id).chain(l.effects.iter().map(|e| e.id)))
        .max()
        .unwrap_or(0)
        .checked_add(1)
        .context("レイヤーIDが上限です")
}

fn layer(d: &Document, s: &Scope<'_>, stack: &mut Stack, a: &Value) -> Result<Value> {
    let op = text_field(a, "op")?;
    let i = if matches!(op, "add" | "title") {
        ensure!(a.get("layerId").is_none(), "新規レイヤーの ID は自動で決まります");
        let text = if op == "title" {
            ensure!(s.cut.is_none(), "テキストはシーンまたはシーケンス全体に追加してください");
            Some(new_title(d, text_field(&a["text"], "body")?))
        } else {
            None
        };
        let name = match (text.is_some(), d.english_ui) {
            (true, true) => "Text",
            (true, false) => "テキスト",
            (false, true) => "Adjustment",
            (false, false) => "調整レイヤー",
        };
        stack.layers.insert(
            0,
            Layer {
                id: next_id(stack)?,
                name: name.into(),
                enabled: true,
                start: s.first,
                end: s.last,
                target: SCENE,
                mode: Blend::Normal,
                opacity: channel(100.),
                effects: vec![],
                text,
                color: 0,
                fade_in: 0,
                fade_out: 0,
                join: None,
            },
        );
        0
    } else {
        let id = number(a, "layerId", 0);
        stack.layers.iter().position(|l| l.id == id).context("対象の layerId を指定してください")?
    };
    let id = stack.layers[i].id;
    ensure!(op == "move" || a.get("before").is_none(), "before は move で指定します");
    if matches!(op, "remove" | "move") {
        ensure!(
            a.as_object().unwrap().keys().all(|k| matches!(
                k.as_str(),
                "projectId" | "revision" | "op" | "cutId" | "layerId" | "before"
            )),
            "削除・移動と値の変更は別々に指定してください"
        );
        let l = stack.layers.remove(i);
        if op == "move" {
            let dest = if a.get("before").is_some() {
                stack
                    .layers
                    .iter()
                    .position(|l| l.id == number(a, "before", 0))
                    .context("移動先のレイヤーがありません")?
            } else {
                stack.layers.len()
            };
            stack.layers.insert(dest, l);
        } else if i > 0 && stack.layers[i - 1].join.as_ref().is_some_and(|j| j.next == id) {
            stack.layers[i - 1].join = None;
        }
        return Ok(json!({"layerId":id}));
    }
    let l = &mut stack.layers[i];
    assign(a, "name", &mut l.name)?;
    assign(a, "enabled", &mut l.enabled)?;
    assign(a, "mode", &mut l.mode)?;
    for (field, slot) in [("start", &mut l.start), ("end", &mut l.end)] {
        if a.get(field).is_some() {
            let n = number(a, field, 0);
            ensure!((s.first..=s.last).contains(&n), "レイヤーの範囲が区間外です");
            *slot = n;
        }
    }
    assign(a, "fadeIn", &mut l.fade_in)?;
    assign(a, "fadeOut", &mut l.fade_out)?;
    if let Some(v) = a["target"].as_str() {
        l.target = target(d, v)?;
    }
    let mut keyed = false;
    if let Some(v) = a["opacity"].as_f64() {
        set(&mut l.opacity, v as f32, frame(a), s)?;
        keyed = true;
    }
    if let Some(t) = a.get("text") {
        let title = l.text.as_mut().context("テキストレイヤーを指定してください")?;
        assign(t, "body", &mut title.body)?;
        assign(t, "size", &mut title.size)?;
        assign(t, "font", &mut title.font)?;
        assign(t, "align", &mut title.align)?;
        assign(t, "bold", &mut title.bold)?;
        assign(t, "stroke", &mut title.stroke)?;
        assign(t, "shadow", &mut title.shadow)?;
        assign(t, "fill", &mut title.fill)?;
        assign(t, "outline", &mut title.outline)?;
        for (k, ch) in [
            ("x", &mut title.x),
            ("y", &mut title.y),
            ("rotation", &mut title.rotation),
            ("scale", &mut title.scale),
        ] {
            if let Some(v) = t[k].as_f64() {
                set(ch, v as f32, frame(a), s)?;
                keyed = true;
            }
        }
    }
    ensure!(keyed || a.get("frame").is_none(), "frame には不透明度またはテキストの変形を指定してください");
    Ok(json!({"layerId":l.id}))
}

fn new_effect(id: u32, kind: Kind) -> Effect {
    use Kind::*;
    let values: &[(&str, f32)] = match kind {
        Color => &[("ev", 0.), ("con", 0.), ("hi", 0.), ("lo", 0.), ("sat", 0.), ("temp", 0.)],
        Curve => &[("p1", 25.), ("p2", 50.), ("p3", 75.)],
        Grade => &[("mix", 50.), ("middle", 50.)],
        Lut => &[("mix", 75.)],
        Glow => &[("threshold", 70.), ("radius", 28.), ("power", 115.)],
        Blur => &[("radius", 5.), ("mix", 70.)],
        Focus => &[("radius", 6.), ("mix", 100.)],
        Vignette => &[
            ("amount", -35.),
            ("size", 50.),
            ("soft", 75.),
            ("roundness", 0.),
            ("centerX", 50.),
            ("centerY", 50.),
            ("protect", 24.),
        ],
        Grain => &[("power", 22.), ("size", 1.)],
        Noise => &[("power", 10.), ("size", 1.), ("seed", 0.)],
    };
    Effect {
        id,
        kind,
        enabled: true,
        only: false,
        lut: Default::default(),
        dark: [26, 30, 64],
        light: [255, 230, 186],
        focus: STAGE,
        background_only: false,
        depth_map: false,
        colored: false,
        animated: false,
        params: values.iter().map(|&(k, v)| (k.into(), channel(v))).collect(),
    }
}
fn effect(d: &Document, s: &Scope<'_>, stack: &mut Stack, a: &Value) -> Result<Value> {
    let op = text_field(a, "op")?;
    let create = op == "add";
    ensure!(
        create == a.get("kind").is_some() && create != a.get("effectId").is_some(),
        "追加には kind、変更と削除には effectId が必要です"
    );
    let id = if create { next_id(stack)? } else { number(a, "effectId", 0) };
    let l =
        stack.layers.iter_mut().find(|l| l.id == number(a, "layerId", 0)).context("レイヤーがありません")?;
    ensure!(l.text.is_none(), "調整レイヤーを指定してください");
    let result = json!({"layerId":l.id,"effectId":id});
    if create {
        l.effects.push(new_effect(id, serde_json::from_value(a["kind"].clone())?));
    }
    let i = l.effects.iter().position(|e| e.id == id).context("指定したレイヤーにエフェクトがありません")?;
    if op == "remove" {
        ensure!(
            a.as_object().unwrap().keys().all(|k| matches!(
                k.as_str(),
                "projectId" | "revision" | "op" | "cutId" | "layerId" | "effectId"
            )),
            "削除と値の変更は別々に指定してください"
        );
        l.effects.remove(i);
        return Ok(result);
    }
    let e = &mut l.effects[i];
    assign(a, "enabled", &mut e.enabled)?;
    if a.get("lut").is_some() {
        ensure!(e.kind == Kind::Lut, "カラーLUTを指定してください");
        assign(a, "lut", &mut e.lut)?;
    }
    if a.get("dark").is_some() || a.get("light").is_some() {
        ensure!(e.kind == Kind::Grade, "グラデーションマップを指定してください");
        assign(a, "dark", &mut e.dark)?;
        assign(a, "light", &mut e.light)?;
    }
    if let Some(v) = a["focus"].as_str() {
        ensure!(e.kind == Kind::Focus, "被写界深度を指定してください");
        e.focus = target(d, v)?;
    }
    if a.get("depthMap").is_some() || a.get("backgroundOnly").is_some() {
        ensure!(matches!(e.kind, Kind::Focus | Kind::Blur), "被写界深度またはぼかしを指定してください");
        assign(a, "depthMap", &mut e.depth_map)?;
        assign(a, "backgroundOnly", &mut e.background_only)?;
        if e.depth_map {
            e.params.entry("offset".into()).or_insert_with(|| channel(0.));
            e.params.entry("falloff".into()).or_insert_with(|| channel(12.));
        }
    }
    let mut seen = BTreeSet::new();
    for v in a["params"].as_array().into_iter().flatten() {
        let k = text_field(v, "name")?;
        let f = frame(v);
        ensure!(seen.insert((k, f)), "同じ値とフレームが重複しています");
        let ch = e.params.get_mut(k).context("このエフェクトに指定の項目がありません")?;
        set(ch, v["value"].as_f64().context("数値が必要です")? as f32, f, s)?;
    }
    Ok(result)
}

fn prepare(d: &Document, name: &str, a: &Value) -> Result<(Arc<Stack>, Value)> {
    let s = scope(d, a)?;
    let mut stack = s.stack.clone();
    let mut result =
        if name == "edit_layer" { layer(d, &s, &mut stack, a)? } else { effect(d, &s, &mut stack, a)? };
    ensure!(stack != *s.stack, "変更がありません");
    stack.preset = None;
    if s.cut.is_some() {
        ensure!(
            stack.layers.iter().all(|l| l.target == SCENE && l.text.is_none() && l.join.is_none()),
            "カットには全体用の調整レイヤーを指定してください"
        );
        stack.validate(0)?;
    } else {
        stack.validate(d.scene.actors.len())?;
    }
    result["cutId"] = json!(s.cut);
    Ok((Arc::new(stack), result))
}

pub(super) fn edit(e: &mut Editor, name: &str, args: &Value) -> Result<Value> {
    let (stack, result) = prepare(e.d(), name, args)?;
    if args.get("cutId").is_some() {
        e.act(Action::Sequence { command: Command::Effects { id: number(args, "cutId", 0), stack } })?;
    } else {
        e.dm().set_compositing(stack);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keyed_effects_and_text_validate_before_updating_the_document() -> Result<()> {
        let mut d = Document::new_blank();
        let mut apply = |name: &str, a: Value| -> Result<Value> {
            let (stack, result) = prepare(&d, name, &a)?;
            d.set_compositing(stack);
            Ok(result)
        };
        let layer = apply("edit_layer", json!({"op":"add","name":"補正"}))?;
        let fx = apply(
            "edit_effect",
            json!({"op":"add","layerId":layer["layerId"],"kind":"color","params":[
            {"name":"ev","value":0.,"frame":0},{"name":"ev","value":1.,"frame":10}]}),
        )?;
        assert!(
            apply(
                "edit_effect",
                json!({"op":"update","layerId":layer["layerId"],"effectId":fx["effectId"],
            "params":[{"name":"ev","value":1.}]})
            )
            .is_err()
        );
        assert!(
            apply(
                "edit_effect",
                json!({"op":"add","layerId":layer["layerId"],"kind":"glow",
            "params":[{"name":"threshold","value":101.}]})
            )
            .is_err()
        );
        apply("edit_layer", json!({"op":"title","text":{"body":"タイトル","x":200,"fill":[11,20,30]}}))?;
        let out = view(&d, &json!({"frame":5}))?;
        assert_eq!(out["layers"][1]["effects"][0]["params"]["ev"]["value"], 0.5);
        assert_eq!(out["layers"][1]["effects"].as_array().unwrap().len(), 1);
        assert_eq!(out["layers"][0]["text"]["body"], "タイトル");
        d.history(false);
        assert_eq!(view(&d, &json!({}))?["total"], 1);
        Ok(())
    }
    #[test]
    fn cut_stack_only_accepts_adjustments_and_uses_source_time() -> Result<()> {
        let mut d = Document::new_blank();
        d.switch_slot(0)?;
        let id = d.book.as_ref().unwrap().meta.edit.cuts[0].id;
        assert!(prepare(&d, "edit_layer", &json!({"op":"title","cutId":id,"text":{"body":"文字"}})).is_err());
        let (stack, _) = prepare(&d, "edit_layer", &json!({"op":"add","cutId":id}))?;
        d.edit_cut(Command::Effects { id, stack })?;
        assert_eq!(view(&d, &json!({"cutId":id}))?["total"], 1);
        assert_eq!(view(&d, &json!({}))?["total"], 0);
        Ok(())
    }
}
