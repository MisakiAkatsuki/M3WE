use super::*;
use crate::parenting as links;
#[derive(Deserialize)]
#[serde(tag="cmd",rename_all="camelCase")]
pub(super) enum Control{
    Set{parent:Option<(usize,usize)>,keep:bool,orient:bool,ground:bool},
    Root{root:bool}, Export{local:bool}
}

pub(super) fn state(d:&Document)->Value{
    let mut fixed=false;
    let mut ground=false;
    let mut orientation=d.parenting.orient;
    let parent=match d.target{
        Target::Camera=>{
            let key=links::camera_key(&d.scene,d.frame);
            if key.parent.is_some(){orientation=key.mount.orient;}
            fixed=links::hooked(&key);
            key.parent
        }
        Target::Accessory(i)=>d.accessory_sample(i).parent,
        Target::Light|Target::Wind=>return Value::Null,
        _=>{
            let Some((i,k))=links::child(d) else{return Value::Null};
            let link=links::links(&d.scene.actors[i],d.frame as f32).and_then(|l|l.get(&k));
            ground=link.is_some_and(|v|v.ground);
            fixed=link.is_some();
            link.and_then(|v|v.parent)
        }
    };
    let name=parent.and_then(|(i,j)|{
        let model=&d.scene.actors.get(i)?.model;
        let bone=model.bones.get(j)?;
        Some(format!("{} / {}",model.label(d.english_names),model.bone_label(&bone.name,d.english_names)))
    });
    json!({"parent":parent,"label":name,"fixed":fixed,"ground":ground,"root":d.parenting.root,
        "keep":d.parenting.keep,"orient":orientation,"local":d.follow.vmd_local})
}

pub(super) fn choices(d:&Document,index:usize)->Result<Value>{
    let model=&d.scene.actors.get(index).filter(|a|a.accessory.is_empty()).context("親モデルが見つかりません")?.model;
    Ok(json!(model.bones.iter().enumerate().map(|(i,b)|(i,model.bone_label(&b.name,d.english_names))).collect::<Vec<_>>()))
}

pub(super) fn change(d:&mut Document, command:Control, target:Target, frame:u32, version:String)->Result<()>{
    ensure!(target==d.target && frame==d.frame && version==d.changed.to_string(),"対象やフレームが変わりました。追従先を確認してください");
    match command{
        Control::Root{root}=>d.parenting.root=root,
        Control::Export{local}=>d.follow.vmd_local=local,
        Control::Set{parent,keep,orient,ground}=>{
            ensure!(!ground || (parent.is_none() && matches!(target,Target::Bone(..)|Target::Face(..))),"固定するモデルまたはボーンを選択してください");
            let old=(d.parenting.keep,d.parenting.orient);
            d.parenting.keep=keep;d.parenting.orient=orient;
            let result=match target{
                Target::Camera=>links::assign_camera(d,parent),
                Target::Accessory(_)=>links::assign_accessory(d,parent),
                Target::Bone(..)|Target::Face(..) if parent.is_none()&&!ground=>links::detach_external(d,keep),
                Target::Bone(..)|Target::Face(..)=>links::assign_external(d,parent,ground),
                _=>Err(anyhow::anyhow!("外部親を設定できない項目です"))
            };
            if let Err(e)=result{
                (d.parenting.keep,d.parenting.orient)=old;
                return Err(e)
            }
            d.parenting.parent=parent;
        }
    }
    Ok(())
}
