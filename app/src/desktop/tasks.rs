use super::*;
use crate::project;

#[derive(Debug)]
pub(super) struct Cancelled;
impl std::fmt::Display for Cancelled{
    fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result{f.write_str("読み込みを中止しました")}
}
impl std::error::Error for Cancelled {}

pub(super) fn notice(model:&crate::model::Model,en:bool,parent:&WebviewWindow)->Result<()> {
    let title=model.label(en);
    let primary=model.comment.trim();
    let secondary=model.english_comment.trim();
    let comment=if (en||primary.is_empty())&&!secondary.is_empty(){secondary}else{primary};
    let mut notice=comment.lines().take(16).collect::<Vec<_>>().join("\n").chars().take(720).collect::<String>();
    if comment.lines().count()>16 || comment.chars().count()>720{
        notice.push_str(if en{"…\nAfter importing the model, open Asset information to read the full comment."}else{"…\nモデルを読み込むと、「素材情報」でコメントの全文を確認できます。"});
    }
    if let Some(detail)=model.import_notice(en){
        if !notice.is_empty(){notice.push_str("\n\n")}
        notice.extend(detail.chars().take(270));
    }
    let notice=notice.replace('\0',"�");
    if rfd::MessageDialog::new().set_parent(parent).set_title(title)
        .set_description(if notice.trim().is_empty(){title}else{&notice})
        .set_buttons(rfd::MessageButtons::OkCancel).show()!=rfd::MessageDialogResult::Ok{
        return Err(Cancelled.into());
    }
    Ok(())
}
impl Editor{
    pub(super) fn jobs(&self)->Value{
        json!({"opens":self.loading.len()+usize::from(self.change.reading.is_some()),"writes":self.saving.keys().map(ToString::to_string).collect::<Vec<_>>(),"capturing":self.capturing})
    }
    pub(super) fn pending_writes(&self)->bool{self.pmd.writing()||self.library.busy||!self.saving.is_empty()||self.capturing>0||self.exporting.is_some()}
    pub(super) fn queue_save(&mut self,i:usize,copy:bool,chosen:Option<Vec<Target>>)->Result<bool>{
        let d=&self.tabs[i];
        let id=d.mcp_id;
        ensure!(!self.saving.contains_key(&id),"この作品は保存中です");
        let (path,existing)=if !copy && let Some(path)=&d.path {
            (path.clone(),true)
        }else{
            let stem=Path::new(d.ui_title()).file_stem().unwrap_or_default().to_string_lossy();
            let Some(mut path)=self.picker(d,"project").add_filter("M3WE",&["m3we"])
                .set_file_name(format!("{stem}.m3we")).save_file() else{return Ok(false)};
            if path.extension().is_none(){path.set_extension("m3we");}
            (path,false)
        };
        let path=project::local(&path,true)?;
        ensure!(project::extension(&path)=="m3we","保存先の拡張子を .m3we にしてください");
        let same=|x:&Path|x.as_os_str().eq_ignore_ascii_case(path.as_os_str());
        ensure!(!self.tabs.iter().enumerate().any(|(j,d)|j!=i&&d.path.as_deref().is_some_and(same))
            && !self.saving.values().any(|p|same(p)),"別のタブで使用中の作品です");
        let d=&mut self.tabs[i];
        if let Some(targets)=chosen{
            if !targets.is_empty(){
                d.review_pending(d.frame,&d.version.to_string(),targets,true)?;
            }
        }else if d.draft_count()>0{
            d.validate_recording_drafts()?;
            d.record_pose();
            ensure!(d.draft_count()==0,"登録できなかった変更があります。対象を確認してください");
        }
        let d=&self.tabs[i];
        let rev=d.changed;
        let mut data=d.save_snapshot()?;
        #[cfg(all(feature="mme-runtime",any(windows,target_os="macos")))]
        let fx_links=self.scene_effects.save_links(d);
        let options=self.prefs.thumbnail;
        let reel=d.committed_output().reel.clone();
        // A paused shot also records the scene version and edit revision.
        // Drafts and temporary previews must never enter the saved image.
        let current=data.reads_viewport(options) && i==self.index && !d.has_drafts() && self.dialog.is_none()
            && self.shot.as_ref().is_some_and(|s|s.pick_data(d).is_some());
        let thumbnail=if current {self.read_preview(Some(640)).ok()}else{None};
        let tx=self.tx.clone();
        let dest=path.clone();
        let history=self.recovery.manual(&self.tabs[i],&dest);
        std::thread::Builder::new().name("M3WE save".into()).spawn(move||{
            // A handle to the previous file survives an atomic replacement.
            let previous=history.as_ref().filter(|_|existing).and_then(|_|std::fs::File::open(&dest).ok());
            let result=(||{
                let policy=if existing{project::SaveTarget::Current}else{project::save_as_target(dest.clone())?.1};
                data.add_save_preview(thumbnail,reel,options);
                data.write_to(&dest,policy)
            })();
            if result.is_ok() && let Some(history)=history {history.saved(previous);}
            #[cfg(all(feature="mme-runtime",any(windows,target_os="macos")))]
            let link_error=if result.is_ok(){
                crate::mme_portable::output::sync_saved(&dest,fx_links).err().map(|e|format!("{e:#}"))
            }else{None};
            #[cfg(not(all(feature="mme-runtime",any(windows,target_os="macos"))))]
            let link_error=None;
            let _=tx.send(Mail::Saved{id,rev,result,link_error});
        })?;
        self.saving.insert(id,path);
        Ok(true)
    }
}
