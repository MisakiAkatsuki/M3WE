//! Numeric commands use the document's own correction logic. Every preview
//! rebuilds a transient form, without modifying the document's timeline.
use super::{Action,CameraScope,Dialog,Form,Choice,Review,Document,limits};
use anyhow::{ensure,bail,Result};
use serde::Deserialize;
use serde_json::{json,Value};

#[derive(Deserialize)]
#[serde(rename_all="camelCase")]
pub(crate) struct Adjust {
    pub kind:String, pub apply:bool, stamp:Option<String>, scope:Option<String>, feet:Option<bool>,
    fields:Option<Vec<f32>>, camera:Option<bool>, rebase:Option<bool>, local:Option<bool>, ik:Option<bool>,
}
impl Adjust {
    pub(crate) fn selection(&self)->bool{self.kind=="selection"}
    pub(crate) fn open(&self,d:&mut Document)->Result<Value>{
        use std::hash::{Hash,Hasher};
        let mut hash=std::collections::hash_map::DefaultHasher::new();
        (&self.kind,d.mcp_id,d.version,d.actor,d.frame,&d.target,d.start,d.last,d.current_keys()).hash(&mut hash);
        if self.selection() {
            (d.selected_transfer_events(false), d.selected_transfer_events(true)).hash(&mut hash);
        }
        let stamp=hash.finish().to_string();
        if self.apply {
            ensure!(self.stamp.as_deref()==Some(stamp.as_str()),"対象が変わりました。範囲と数値を確認してください");
        }
        ensure!(!d.has_drafts(),"未登録の編集を先に登録するか、取り消してください");
        let kind=match self.kind.as_str(){
            "selection"=>Dialog::ExportSelection,"clean"=>Dialog::Clean,"cleanModel"=>Dialog::CleanModel,
            "bones"=>Dialog::Bones,"camera"=>Dialog::Camera,"distance"=>Dialog::CameraDistance,
            "angle"=>Dialog::CameraFov,"face"=>Dialog::Face,"center"=>Dialog::Center,
            _=>bail!("操作を選び直してください")
        };
        let mut form=Form::open(d,kind)?;
        if self.selection(){
            let mut review=Review::open(d)?;
            if let Some(camera)=self.camera{review.choose(Choice::Camera(camera))}
            if let Some(local)=self.local{review.choose(Choice::LocalCamera(local))}
            if let Some(rebase)=self.rebase{review.choose(Choice::Rebase(rebase))}
            if self.ik.is_some_and(|v|v!=review.include_ik){review.choose(Choice::IncludeIk)}
            let span=review.span();
            let info=json!({"stamp":stamp,"range":[span.first,span.last],"count":span.count,
                "model":review.model.count,"scene":review.scene.count,"name":review.name,"camera":review.camera,
                "local":review.camera_choice(),"rebase":review.rebase,"ik":review.include_ik,
                "others":review.extra_ik,"omittedIk":review.omitted_ik,"foreign":review.has_parents,
                "skipped":review.skipped,"missing":review.unavailable});
            if self.apply{
                ensure!(span.count>0,"保存できるキーがありません");
                form.export=Some(review);
                d.timeline.form=Some(form);
            }
            return Ok(info)
        }
        let bias=form.is_camera_bias();
        let has_scope=form.correction.is_some()||bias;
        if has_scope{
            if let Some(scope)=self.scope.as_deref(){
                let v=match scope{"range"=>CameraScope::Playback,"all"=>CameraScope::All,
                    "selected"=>CameraScope::Selected,_=>bail!("範囲を選び直してください")};
                form.perform(d,&Action::CameraScope(v))?;
            }
            if kind==Dialog::Center&&self.feet.is_some_and(|v|form.correction.as_ref().is_some_and(|c|v!=c.feet)){
                form.perform(d,&Action::CenterFeet)?;
            }
        }
        if let Some(values)=&self.fields{
            ensure!(form.fields.len()==values.len()&&values.iter().all(|v|v.is_finite()),"補正値を確認してください");
            for (field,v) in form.fields.iter_mut().zip(values){field.1=v.to_string()}
        }
        let (count,range,example)=if bias {
            let p=form.camera_bias_preview(d)?;
            (p.count,[p.first.0,p.last.0],vec![[p.first.1,p.first.1+p.amount]])
        }else{
            let span=limits(&form.targets).unwrap_or((0,0));
            let values=(0..form.fields.len()/2).map(|i|[form.preview_values[i],form.preview_axis(i).unwrap_or(f32::NAN)]).collect();
            (form.targets.values().map(|v|v.len()).sum(),[span.0,span.1],values)
        };
        let scope=has_scope.then(||match form.camera_scope{CameraScope::All=>"all",CameraScope::Playback=>"range",CameraScope::Selected=>"selected"});
        let feet=form.correction.as_ref().map(|c|c.feet);
        let values=form.fields.iter().map(|f|f.1.parse::<f32>()).collect::<Result<Vec<_>,_>>()?;
        let info=json!({"stamp":stamp,"count":count,"rows":if bias{1}else{form.targets.len()},
            "range":range,"example":example,"scope":scope,"feet":feet,"fields":values});
        if self.apply{
            ensure!(count>0,"この範囲には補正できるキーがありません");
            ensure!(form.perform(d,&Action::ApplyForm)?,"補正範囲を確認してください");
        }
        Ok(info)
    }
}
