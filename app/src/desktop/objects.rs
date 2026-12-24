//! Scene visibility keys and work-view filters are deliberately independent.
use super::*;
use crate::{render::SurfaceOptions,ui::actor_tools::Action as ActorAction};

#[derive(Deserialize)]
#[serde(tag="cmd",rename_all="camelCase")]
pub(super) enum Control {
    Hide{index:Option<usize>,solo:bool}, SoloSelection, Fade{full:bool}, HiddenAll, Visible, Cast,
    Record, Remove, Jump{direction:i32}, Ik{index:Option<usize>,on:bool}, Controller{index:usize},
    Surface{data:Option<SurfaceOptions>}, PmdColor,
    Sort{compute:bool,index:Option<usize>,step:i32},
    Detach{version:String},
}

pub(super) fn snapshot(d:&Document)->Value{
    let i=d.actor;
    let Some(a)=d.scene.actors.get(i) else{return Value::Null};
    let mut info=json!({"actor":i,"version":d.version.to_string(),"all":!a.motion.hidden_all,
        "soloSelection":d.isolate_selected,"opacity":d.preview_opacity,"linkColor":d.pmd_group_color().is_some(), "surface":d.model_surface(i), "line":d.outline_color(i,d.model_surface(i)),
        "drawing":d.actor_order(false),"computing":d.actor_order(true)});
    let frames:Vec<u32>;
    if a.accessory.is_empty(){
        let key=d.switches_at();
        let ik=a.model.bones.iter().enumerate().filter(|(_,b)|b.ik.is_some())
            .map(|(id,b)|(id,a.model.bone_label(&b.name,d.english_names),key.ik.get(&b.name).copied().unwrap_or(true)))
            .collect::<Vec<_>>();
        info["ik"]=json!(ik);
        info["visible"]=json!(key.visible);
        frames=a.motion.switches.iter().filter(|k|!k.parent_only).map(|k|k.frame).collect();
    }else{
        let sample=d.accessory_sample(i);
        info["ik"]=json!([]);
        info["visible"]=json!(!sample.hidden);
        info["cast"]=json!(sample.shadow);
        frames=a.accessory.iter().map(|k|k.frame).collect();
    }
    info["frames"]=json!(frames);
    info
}

impl Editor {
    pub(super) fn object_command(&mut self,actor:usize,command:Control)->Result<()>{
        use Control::*;
        let d=&mut self.tabs[self.index];
        ensure!(d.actor==actor,"操作先のモデルが変わりました");
        if let Hide{index,solo}=command{
            ensure!(index.is_none_or(|i|i<d.scene.actors.len()),"このモデルは作品にありません");
            // If an eye is closed only by isolation, revealing that item must
            // not add it to the user's list of manually hidden models.
            let isolated_only=!solo && index.is_some_and(|i|d.isolate_selected && i!=d.actor && !d.hidden.contains(&i));
            d.follow.edit=false;
            if isolated_only {
                d.isolate_selected=false;
                d.restore_work_camera(None);
                return Ok(())
            }
            d.set_work_visibility(None,index,solo);
            if index.is_none(){d.preview_opacity=1.;}
            return Ok(())
        }
        let a=d.scene.actors.get(actor).context("モデルを選択してください")?;
        match command{
            Hide{..}=>unreachable!(),
            SoloSelection=>{
                if d.leave_model_preview(){return Ok(())}
                d.toggle_selected_only()?;
                d.follow.edit=false;
                d.restore_work_camera(None);
            }
            Fade{full}=>{
                d.follow.edit=false;
                d.restore_work_camera(None);
                if matches!(d.target,Target::Camera|Target::Light|Target::Wind){d.restore_work_selection();}
                d.toggle_preview_transparency(full);
            }
            HiddenAll=>d.toggle_visibility()?,
            Visible|Cast|Record|Remove if !a.accessory.is_empty()=>{
                ensure!(d.target==Target::Accessory(actor),"アクセサリを選択してください");
                d.accessory_command(match command {
                    Visible=>ActorAction::Visible,Cast=>ActorAction::Shadow,
                    Record=>ActorAction::Register,_=>ActorAction::Remove
                })?;
            }
            Visible=>{let visible=!d.switches_at().visible;d.register_switch(Some(visible),None)?;}
            Cast=>anyhow::bail!("影を切り替えるアクセサリを選択してください"),
            Record=>d.register_switch(None,None)?,
            Remove=>d.remove_switch()?,
            Jump{direction}=>{
                ensure!(!d.has_drafts(),"未登録の変更を登録するか元に戻してください");
                let frames:Vec<_>=if a.accessory.is_empty(){a.motion.switches.iter().filter(|k|!k.parent_only).map(|k|k.frame).collect()}
                    else{a.accessory.iter().map(|k|k.frame).collect()};
                let i=frames.partition_point(|f|*f<d.frame);
                let f=if direction<0{i.checked_sub(1).and_then(|n|frames.get(n))}
                    else{frames.get(i+usize::from(frames.get(i)==Some(&d.frame)))};
                d.ruler_seek(*f.context("この方向にキーがありません")?);
            }
            Ik{index,on}=>d.register_switch(None,Some((index.unwrap_or(usize::MAX),on)))?,
            Controller{index}=>{
                let bone=a.model.bones.get(index).filter(|b|b.ik.is_some()).context("IKボーンが見つかりません")?;
                let target=Target::Bone(actor,bone.name.clone());
                d.follow.edit=false;
                d.choose_work_actor(actor,None)?;
                d.choose_scene_row(target);
                self.handles.bones=true;
            }
            Surface{data}=>{
                let original=d.model_surface(actor);
                let mut value=data.unwrap_or_else(||d.surface_defaults(actor));
                value.line_color=value.line_color.map(|n|n&0xffffff);
                ensure!(value.is_valid(),"輪郭の太さは0〜100倍、固定幅は0〜32 pxで指定してください");
                if value!=original{d.commit_surface(actor,original,value)}
            }
            PmdColor=>d.apply_pmd_color(),
            Sort{compute,index,step}=>d.change_order(compute,index.map(|i|(i,step))),
            Detach{version}=>{
                ensure!(d.version.to_string()==version,"作品が更新されました。対象を確認してください");
                ensure!(d.draft_count()==0 && !d.has_drafts() && !d.has_clip_draft(),"未登録の編集を先に登録するか取り消してください");
                ensure!(d.transfer.queue.is_empty()&&d.clip_state.conflict.is_none(),"モーションの読み込みや配置の確認を完了してください");
                ensure!(self.loading.is_empty(),"読み込みの完了をお待ちください");
                d.detach_current()?;
                self.invalidate_preview(self.d().mcp_id,false);
            }
        }
        Ok(())
    }
}
