//! Scene and cut edits use the same identities and bounds as the timeline.
use super::*;
use crate::desktop::sequence::Command;

pub(super) fn register(add:&mut mcp::Register<'_>){
    let id=int(1, u32::MAX as i64);
    let frame=int(0,1_000_000);
    add("get_sequence","全シーンとカットのID、使用範囲、ディゾルブを取得します。シーケンスは sceneId 0 です。",true,
        json!({"offset":int(0,4096),"limit":int(1,200)}),&[]);
    add("edit_scene","シーンを開く・作成・複製・改名・削除します。open で sceneId 0 を開くとカットを編集できます。切り替え後は返された projectId を使います。",false,
        json!({"op":choices(&["open","add","duplicate","rename","remove"]),
        "sceneId":frame,"cutId":id,"name":string(80)}),&["op"]);
    add("edit_cut","シーケンスのカットを編集します。before は挿入先のカットID（省略で末尾）。split の at はシーケンス上、trim の offset は元シーン内。dissolve は指定したカットへの入りです。",false,
        json!({"op":choices(&["insert","move","select","duplicate","detach","replace","split","trim","dissolve","delete"]),
        "cutId":id,"sceneId":int(1,1_000_000),"before":id,"jump":{"type":"boolean"},
        "at":frame,"offset":frame,"length":int(1,1_000_001),"frames":frame}),&["op"]);
}

pub(super) fn view(d:&Document,args:&Value)->Result<Value>{
    let mut project=d.project_view();
    let rows=project["cuts"].as_array_mut().context("カットを取得できません")?;
    let total=rows.len();
    let offset=mcp::number(args,"offset",0) as usize;
    let limit=mcp::number(args,"limit",100) as usize;
    let mut page=Vec::new();
    for mut row in std::mem::take(rows).into_iter().skip(offset).take(limit){
        // The compositor's private layer data is unnecessary for a cut list.
        let effects=row["effects"]["layers"].as_array().map_or(0, Vec::len);
        row["effects"]=json!(effects);
        page.push(row);
    }
    let next=offset+page.len();
    *rows=page;
    project["total"]=json!(total);
    project["nextOffset"]=json!((next<total).then_some(next));
    Ok(project)
}

fn command(scene:bool,args:&Value)->Result<Command>{
    use Command::*;
    let number=|key:&str|->Result<u32>{
        Ok(u32::try_from(args[key].as_u64().with_context(||format!("{key} を指定してください"))?)?)
    };
    let optional=|key:&str|args.get(key).map(|_|number(key)).transpose();
    let op=mcp::text_field(args,"op")?;
    let scene_id=||number("sceneId");
    let cut=||number("cutId");
    let (cmd,fields):(_, &[&str])=match (scene,op) {
        (true,"open")=>(Open{id:scene_id()?,cut:optional("cutId")?},&["sceneId","cutId"]),
        (true,"add")=>(Add{copy:None},&[]),
        (true,"duplicate")=>(Add{copy:Some(scene_id()?)},&["sceneId"]),
        (true,"rename")=>(Rename{id:scene_id()?,name:mcp::text_field(args,"name")?.into()},&["sceneId","name"]),
        (true,"remove")=>(Remove{id:scene_id()?},&["sceneId"]),
        (false,"insert")=>(Insert{scene:scene_id()?,before:optional("before")?},&["sceneId","before"]),
        (false,"move")=>(Move{id:cut()?,before:optional("before")?},&["cutId","before"]),
        (false,"select")=>(Select{id:cut()?,jump:args["jump"].as_bool()},&["cutId","jump"]),
        (false,"duplicate")=>(Duplicate{id:cut()?},&["cutId"]),
        (false,"detach")=>(Detach{id:cut()?},&["cutId"]),
        (false,"replace")=>(Replace{id:cut()?,scene:scene_id()?},&["cutId","sceneId"]),
        (false,"split")=>(Split{id:cut()?,at:number("at")?},&["cutId","at"]),
        (false,"trim")=>(Trim{id:cut()?,offset:number("offset")?,length:optional("length")?},&["cutId","offset","length"]),
        (false,"dissolve")=>(Dissolve{id:cut()?,frames:number("frames")?},&["cutId","frames"]),
        (false,"delete")=>(Delete{id:cut()?},&["cutId"]),
        _=>bail!("シーンまたはカットの操作を確認してください"),
    };
    ensure!(args.as_object().unwrap().keys().all(|k|matches!(k.as_str(),"op"|"projectId"|"revision")||fields.contains(&k.as_str())),
        "この操作で使わない項目が指定されています");
    Ok(cmd)
}

pub(super) fn edit(e:&mut Editor,name:&str,args:&Value)->Result<Value>{
    let scene=name=="edit_scene";
    ensure!(scene||e.d().is_sequence(),"edit_scene でシーケンス（sceneId 0）を開いてください");
    let command=command(scene,args)?;
    if let Command::Dissolve{id,frames}=command{
        let d=e.d();
        let cuts=&d.book.as_ref().unwrap().meta.edit.cuts;
        let spans=d.spans(cuts)?;
        let i=spans.iter().position(|s|s.cut.id==id).context("カットがありません")?;
        ensure!(i>0 && frames + spans.get(i+1).map_or(0,|s|s.blend) < spans[i].len,
            "前後のディゾルブが重ならない長さを指定してください");
    }
    e.act(Action::Sequence{command})?;
    view(e.d(), &json!({}))
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn scene_ids_and_cut_fields()->Result<()> {
        let mut d=Document::new_blank();
        let initial=revision(&d);
        assert_eq!(view(&d,&json!({}))?["scenes"][0]["cameras"],1);
        assert!(command(false,&json!({"op":"delete","cutId":1,"sceneId":2})).is_err());
        assert!(command(false,&json!({"op":"trim","cutId":1})).is_err());
        assert!(matches!(command(true,&json!({"op":"open","sceneId":0}))?,Command::Open{id:0,..}));
        d.switch_slot(0)?;
        assert_ne!(revision(&d),initial);
        assert_eq!(view(&d,&json!({}))?["active"],0);
        Ok(())
    }
}
