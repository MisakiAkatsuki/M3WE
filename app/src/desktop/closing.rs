//! One confirmation covers pending keys and unsaved changes. A tab closes
//! only after its own snapshot succeeds, with the same revision still active.
use super::*;
use std::collections::{BTreeMap,BTreeSet};

pub(super) type KeyChoices = BTreeMap<String,Vec<Target>>;

// An omitted tab keeps the ordinary "key all" behaviour. An explicit empty
// list saves only the already keyed edits, leaving the entire pose pending.
fn validate_choices(d:&Document,chosen:&[Target])->Result<bool>{
    let selected:BTreeSet<_>=chosen.iter().cloned().collect();
    ensure!(d.has_drafts() && selected.len()==chosen.len() && selected.is_subset(&d.pending_targets()),
        if d.english_ui{"The edits changed. Review the selection again."}
        else{"未登録の変更を確認し直してください。"});
    Ok(selected.len()<d.draft_count())
}

#[test]
fn pending_save_choices_keep_unselected_keys_open_and_reject_invalid_rows(){
    let mut d=Document::new(crate::test_scene::scene(),None);
    d.draft.manual=true;
    d.seek(15);
    let arm=Target::Bone(0,"右腕".into());
    d.choose(arm.clone());
    d.modify_value(3,20.);
    let mouth=Target::Face(0,"あ".into());
    d.choose(mouth.clone());
    d.stage_face(0.75);
    assert!(validate_choices(&d,&[]).unwrap());
    assert!(validate_choices(&d,std::slice::from_ref(&arm)).unwrap());
    assert!(validate_choices(&d,&[mouth.clone(),mouth.clone()]).is_err());
    assert!(validate_choices(&d,&[Target::Face(1,"あ".into())]).is_err());
    assert!(!validate_choices(&d,&[arm,mouth]).unwrap());
    assert_eq!(d.draft_count(),2);
}

#[derive(Clone,Copy,PartialEq,Eq)]
pub(super) enum Goal{Save(usize,bool),All,Close(u64),Quit}
impl Goal{
    fn closing(self)->bool{matches!(self,Self::Close(_)|Self::Quit)}
}
#[derive(PartialEq,Eq)]
struct Stamp{
    owner:u64,revision:u64,version:u64,frame:u32,pending:[usize;3],
}
impl Stamp{
    fn read(d:&Document)->Self{
        Self{owner:d.mcp_id,revision:d.changed,version:d.version,frame:d.frame,
             pending:[d.draft.changes.len(),d.draft.faces.len(),d.draft.accessories.len()]}
    }
    fn draft(&self)->bool{self.pending.iter().any(|x|*x!=0)}
}
pub(super) struct Plan{
    serial:String,
    goal:Goal,
    ids:Vec<u64>,
    changes:BTreeMap<u64,Stamp>,
}
impl Plan{
    fn valid(&self,tabs:&[Document])->bool{
        self.ids.iter().copied().eq(tabs.iter().map(|d|d.mcp_id))&&
            tabs.iter().all(|d|match self.changes.get(&d.mcp_id){
                Some(stamp)=>stamp==&Stamp::read(d),
                None=>self.goal!=Goal::Quit||!d.dirty()&&d.draft_count()==0
            })
    }
}
pub(super) struct AfterWrite{
    goal:Goal,
    waiting:BTreeSet<u64>,
    ignored:BTreeMap<u64,Stamp>,
    ids:Vec<u64>,
}
impl Editor{
    pub(super) fn save_review_document(&self,token:&str,id:&str)->Result<&Document>{
        let plan=self.decision.as_ref().context("保存の確認画面は閉じられました")?;
        let key=id.parse::<u64>()?;
        ensure!(plan.serial==token && plan.valid(&self.tabs) && plan.changes.get(&key).is_some_and(Stamp::draft),
            "作品の状態が変わりました。編集内容を確認してください");
        self.tabs.iter().find(|d|d.mcp_id==key).context("対象の作品が変わりました")
    }
    pub(super) fn dialog_state(&self)->Value{
        let Some(plan)=self.decision.as_ref()else{return Value::Null};
        let rows=self.tabs.iter().enumerate().filter_map(|(i,d)|{
            let key=plan.changes.get(&d.mcp_id)?;
            Some(json!({"id":d.mcp_id.to_string(),"name":d.ui_title(),"position":i+1,
                "unsaved":d.has_unsaved_changes(),"pending":key.pending,"frame":d.draft.frame,
                "needsPath":d.path.is_none()||matches!(plan.goal,Goal::Save(_,true))}))
        }).collect::<Vec<_>>();
        json!({"rows":rows,"token":plan.serial,"valid":plan.valid(&self.tabs),
               "quit":plan.goal==Goal::Quit,"closing":plan.goal.closing()})
    }
    pub(super) fn prepare_save(&mut self,goal:Goal)->Result<()>{
        let en=self.prefs.english();
        ensure!(self.decision.is_none()&&self.after_write.is_none(),
            if en{"Finish saving the current project first."}else{"先に作品の保存を完了してください。"});
        if goal==Goal::Quit{
            ensure!(!self.collection.busy(),if en{"Finish or stop copying project files before quitting."}else{"終了するには、素材の複製が終わるまで待つか、複製を中止してください。"});
            if self.bench.is_some(){return self.finish_quit()}
            ensure!(!self.pmd.dirty(),if en{"Save a copy of the PMD file or discard your changes in the PMD editor before quitting."}else{"終了する前に、PMD の複製を保存するか、PMD の編集画面で変更を破棄してください。"});
            ensure!(!self.pending_writes(),if en{"Wait for the save or export to finish before quitting."}else{"保存または書き出しが終わるまで、M3WE を終了できません。"});
        }
        let mut changes=BTreeMap::new();
        for (idx,d) in self.tabs.iter().enumerate(){
            let dirty=d.dirty()||d.draft_count()>0;
            match goal{
                Goal::Save(i,_) if idx!=i=>continue,
                Goal::All|Goal::Quit if !dirty=>continue,
                Goal::Close(owner) if owner!=d.mcp_id=>continue,
                _=>{}
            }
            ensure!(!self.saving.contains_key(&d.mcp_id),
                if en{"Wait for the current save to finish."}else{"この作品の保存が終わるまでお待ちください。"});
            if !matches!(goal,Goal::Close(_))||dirty{changes.insert(d.mcp_id,Stamp::read(d));}
        }
        let ids=self.tabs.iter().map(|d|d.mcp_id).collect();
        let plan=Plan{goal,ids,changes,serial:(self.serial+1).to_string()};
        if plan.changes.values().any(Stamp::draft)||goal.closing()&&!plan.changes.is_empty(){
            self.decision=Some(plan);
            let _=self.window.set_focus();
            return Ok(())
        }
        self.apply_plan(plan,&[],KeyChoices::new())
    }
    pub(super) fn decide(&mut self,token:String,except:Option<Vec<String>>,choices:KeyChoices)->Result<()>{
        let plan=self.decision.as_ref().context("保存の確認画面は閉じられました")?;
        ensure!(token==plan.serial,"保存先の作品を確認してください");
        let plan=self.decision.take().unwrap();
        if let Some(ignored)=except{
            self.apply_plan(plan,&ignored,choices)?;
        }
        Ok(())
    }
    fn apply_plan(&mut self,mut plan:Plan,except:&[String],mut choices:KeyChoices)->Result<()>{
        ensure!(plan.valid(&self.tabs),"作品の状態が変わりました。編集内容を確認してください");
        ensure!(except.is_empty()||plan.goal.closing(),"保存対象が不正です");
        let mut ignored=BTreeMap::new();
        for id in except{
            let id=id.parse::<u64>()?;
            ignored.insert(id,plan.changes.remove(&id).context("対象の作品が変わりました")?);
        }
        // Never close any tabs if the user intends to keep editing a pose.
        let mut keep_open=false;
        for (id,chosen) in &choices{
            let d=self.tabs.iter().find(|d|d.mcp_id.to_string()==*id && plan.changes.contains_key(&d.mcp_id))
                .context("対象の作品が変わりました")?;
            keep_open|=validate_choices(d,chosen)?;
        }
        // Validate all pending poses before starting the first write.
        for d in &self.tabs{
            if let Some(key)=plan.changes.get(&d.mcp_id)&&key.draft(){d.validate_recording_drafts()?;}
        }
        let mut waiting=BTreeSet::new();
        for i in 0..self.tabs.len(){
            let id=self.tabs[i].mcp_id;
            if !plan.changes.contains_key(&id){continue}
            if !self.queue_save(i,matches!(plan.goal,Goal::Save(_,true)),choices.remove(&id.to_string()))?{return Ok(())}
            waiting.insert(id);
        }
        if plan.goal.closing()&&!keep_open{
            self.after_write=Some(AfterWrite{goal:plan.goal,waiting,ignored,ids:plan.ids});
            self.try_close(None)?;
        }
        Ok(())
    }
    pub(super) fn try_close(&mut self,done:Option<(u64,bool)>)->Result<()>{
        let Some(state)=self.after_write.as_mut()else{return Ok(())};
        if let Some((id,ok))=done&&state.waiting.remove(&id)&&!ok{
            self.after_write=None;
            return Ok(())
        }
        if !state.waiting.is_empty(){return Ok(())}
        let state=self.after_write.take().unwrap();
        // No change made during a write is dismissed implicitly.
        let clean=|d:&Document|state.ignored.get(&d.mcp_id).map_or_else(
            ||!d.dirty()&&d.draft_count()==0,|stamp|stamp==&Stamp::read(d));
        let changed=if self.prefs.english(){"The project changed while it was being saved. It is still open so you can save the latest changes."}
            else{"保存中に新しい変更があったため、作品を開いたままにしています。変更を残すには、もう一度保存してください。"};
        match state.goal{
            Goal::Quit=>{
                ensure!(state.ids.iter().copied().eq(self.tabs.iter().map(|d|d.mcp_id))&&self.tabs.iter().all(clean)
                   &&!self.pending_writes(),changed);
                self.finish_quit()?;
            }
            Goal::Close(id)=>{
                let i=self.tabs.iter().position(|d|d.mcp_id==id).context("タブを確認してください")?;
                ensure!(clean(&self.tabs[i]),changed);
                self.calculating.remove(&id);
                self.close_change(id);
                self.invalidate_preview(id,true);
                self.recovery.clear(self.tabs[i].recovery_id);
                self.tabs.remove(i);
                if self.tabs.is_empty(){
                    let mut tab=Document::new_blank();
                    tab.preview_hz=self.prefs.default_preview_hz;
                    tab.mmd_keys=self.prefs.mmd_keys;
                    tab.english_names=self.prefs.english_names;
                    tab.english_ui=self.prefs.english();
                    self.starter=true;self.tabs.push(tab)
                }
                self.index=if self.index>i{self.index-1}else{self.index.min(self.tabs.len()-1)};
                self.refresh_audio();
                if done.is_some(){self.display_current()?;}
            }
            _=>{}
        }
        Ok(())
    }
    fn finish_quit(&mut self)->Result<()>{
        self.prefs.last_project=if self.prefs.reopen_last {
            self.d().path.clone().or_else(||self.tabs.iter().find_map(|d|d.path.clone()))
        }else{None};
        self.prefs.layout.remember(&self.window);
        if self.bench.is_none(){let _=self.prefs.remember(&self.window);}
        self.close_monitor()?;
        self.recovery.finish();
        self.display=None;
        self.gpu=None;
        self.window.destroy()?;
        self.shutdown=true;
        Ok(())
    }
}
