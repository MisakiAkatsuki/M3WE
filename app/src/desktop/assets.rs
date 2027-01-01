//! A batch has its own destination. Later files inherit the result of earlier
//! files in this batch, never a tab selected while the decoder was busy.
use super::*;
use crate::{project,transfer::{self,Plan,ReviewTicket},motion::Actor};
use crate::ui::output_tools::{BackdropRequest,ReadyBackdrop};
use std::collections::VecDeque;

// Only a project at the head of the batch is independent of the selected
// actor and frame. All subsequent assets still follow normal batch ordering.
pub(super) type ProjectLoad=std::thread::JoinHandle<Result<Box<Document>>>;

pub(super) fn preload(paths:&[PathBuf])->Option<ProjectLoad>{
    if !(1..=64).contains(&paths.len()) || !matches!(project::extension(&paths[0]).as_str(),"m3we"|"pmm"){
        return None
    }
    let path=paths[0].clone();
    std::thread::Builder::new().name("M3WE initial project".into()).spawn(move||{
        let path=project::local(&path,false)?;
        let doc=Document::open(&path);
        startup::mark("project");
        doc.map(Box::new)
    }).ok()
}

pub(super) struct Batch {
    import_scene:bool,
    voice_revision:Option<u64>,
    recovery:Option<(String,String)>,
    pub(super) ticket:u64, pub(super) tab:u64, actor:usize, frame:u32,
    paths:VecDeque<PathBuf>,
}
impl Batch {
    pub(super) fn take_candidates(&mut self)->Vec<PathBuf>{
        self.paths.drain(..).collect()
    }
}
pub(super) enum Item {
    Project(Box<Document>),
    Existing(u64),
    Model(Box<Actor>,bool,Option<Arc<crate::render::ModelImages>>),
    Motion(transfer::Source),
    Audio(PathBuf),
    Voicevox(Box<crate::lip::voicevox::Take>),
    Plate(Box<ReadyBackdrop>),
    Score(PathBuf,Vec<crate::vsq::Part>),
}

fn read_item(path:PathBuf,en:bool,window:&WebviewWindow,open:Vec<(PathBuf,u64)>,plate:Option<BackdropRequest>)->Result<Item>{
    let path=project::local(&path,false)?;
    let ext=project::extension(&path);
    Ok(match ext.as_str(){
        "m3we"|"pmm"=>{
            if let Some((_,id))=open.into_iter().find(|(p,_)|p.as_os_str().eq_ignore_ascii_case(path.as_os_str())){
                Item::Existing(id)
            }else{
                Item::Project(Box::new(super::relocation::open_project(&path,en,window)?))
            }
        }
        "x"|"vac"=>{
            let mut actor=if ext=="vac"{super::relocation::open_vac(&path,en,window)?}else{project::open_model(&path)?};
            actor.model.actor_guid=Some(project::guid()?);
            Item::Model(Box::new(actor),false,None)
        }
        "vmd"|"vpd"=>Item::Motion(transfer::read_source(&path)?),
        x if crate::vsq::EXTENSIONS.contains(&x)=>Item::Score(path.clone(),crate::vsq::read(&path)?),
        _ if plate.is_some()=>Item::Plate(Box::new(plate.unwrap().read()?)),
        x if crate::export::audio_extension(x)=>Item::Audio(path),
        _=>anyhow::bail!("対応していないファイルです　{}",path.display())
    })
}

impl Editor {
    // The quick PNG folder and the paths for editing a PMD copy are independent.
    pub(super) fn picker(&self,d:&Document,kind:&str)->rfd::FileDialog{
        let dialog=rfd::FileDialog::new().set_parent(&self.window);
        let project=if self.prefs.project_folders{
            d.path.as_deref().or(d.imported_project.as_deref()).and_then(Path::parent)
        }else{None};
        let last=if kind=="export"{self.prefs.export_dir.as_deref()}
            else{self.prefs.browse.get(kind).map(|dir|dir.as_path())};
        if let Some(dir)=project.filter(|p|p.is_dir()).or_else(||last.filter(|p|p.is_dir())){
            dialog.set_directory(dir)
        }else{dialog}
    }
    pub(super) fn picked(&mut self,kind:&str,path:&Path){
        if let Some(dir)=path.parent().filter(|p|p.is_absolute()){
            self.prefs.browse.insert(kind.into(),dir.to_owned());
        }
    }
    pub(super) fn queue_files(&mut self,paths:Vec<PathBuf>)->Result<()>{
        if self.models.open() && paths.iter().all(|p|matches!(project::extension(p).as_str(),"pmx"|"pmd")){
            return self.replace_candidates(paths)
        }
        self.open_batch(paths,None)
    }
    pub(super) fn open_batch(&mut self,paths:Vec<PathBuf>,initial:Option<ProjectLoad>)->Result<()>{
        let batch=self.start_batch(paths)?;
        self.submit_batch(batch,initial)
    }
    pub(super) fn import_scene_file(&mut self,path:PathBuf)->Result<()>{
        let mut batch=self.start_batch(vec![path])?;
        batch.import_scene=true;
        self.submit_batch(batch,None)
    }
    pub(super) fn restore_copy(&mut self,path:PathBuf,id:String,name:String)->Result<()>{
        let mut batch=self.start_batch(vec![path])?;
        batch.recovery=Some((id,name));
        self.submit_batch(batch,None)
    }
    fn submit_batch(&mut self,batch:Batch,initial:Option<ProjectLoad>)->Result<()>{
        let ticket=batch.ticket;
        self.loading.insert(ticket);
        if let Err(e)=self.read_next(batch,initial){self.loading.remove(&ticket);return Err(e)}
        Ok(())
    }
    pub(super) fn start_batch(&mut self,paths:Vec<PathBuf>)->Result<Batch>{
        ensure!((1..=64).contains(&paths.len()),"ファイルを1～64件選んでください");
        self.ticket+=1;
        let ticket=self.ticket;
        let d=self.d();
        Ok(Batch{import_scene:false,voice_revision:None,recovery:None,ticket,tab:d.mcp_id,actor:d.actor,frame:d.frame,paths:paths.into()})
    }
    pub(super) fn pick_voicevox(&mut self)->Result<()> {
        let d=self.d();
        let en=d.english_ui;
        ensure!(d.scene.actors.get(d.actor).is_some_and(|a|!a.model.morphs.is_empty()),
            if en {"Select a model with mouth morphs first."} else {"口のモーフがあるモデルを選んでください。"});
        let revision=d.changed;
        let Some(path)=self.picker(d,"audio")
            .set_title(if en {"Choose a LAB, a WAV with a matching LAB, or a VOICEVOX project"} else {"口パクのみはLAB、音声も読み込む場合はWAV、プロジェクトはVVPROJを選択"})
            .add_filter("VOICEVOX (LAB / WAV / VVPROJ)",&["lab","wav","vvproj"]).pick_file() else{return Ok(())};
        self.picked("audio",&path);
        if project::extension(&path)=="vvproj" { return self.queue_files(vec![path]) }
        let mut batch=self.start_batch(vec![path])?;
        batch.voice_revision=Some(revision);
        self.submit_batch(batch,None)
    }
    fn read_next(&mut self,mut batch:Batch,initial:Option<ProjectLoad>)->Result<()> {
        let path=batch.paths.pop_front().context("ファイルを選択してください")?;
        // Capture the destination's current layers only after the previous item
        // was applied. Keep this batch serialized even for slow video decoders.
        let ext=project::extension(&path);
        if matches!(ext.as_str(),"pmx"|"pmd"){
            return self.review_models(batch,vec![path])
        }
        let video=crate::export::Plate::is_movie(&path);
        let plate=if video||matches!(ext.as_str(),"tga"|"dds"|"png"|"jpg"|"jpeg"|"tif"|"tiff"|"bmp"){
            let doc=self.tabs.iter().find(|d|d.mcp_id==batch.tab).context("背景の読み込み先が閉じられています")?;
            Some(BackdropRequest::new(doc,path.clone(),doc.backdrop_slot(&path,video)?))
        }else{None};
        let open=self.tabs.iter().filter_map(|d|Some((d.path.as_ref().or(d.imported_project.as_ref())?.clone(),d.mcp_id))).collect();
        let tx=self.tx.clone();
        let window=self.window.clone();
        let en=self.prefs.english();
        std::thread::Builder::new().name("M3WE load".into()).spawn(move||{
            // A missing reference may need a dialog. Wait for the window only
            // in that case, and resume with the original diagnostic.
            let result=if let Some(first)=initial{
                let result=first.join().unwrap_or_else(|_|Err(anyhow::anyhow!("作品の読み込みが中断されました")));
                project::local(&path,false).and_then(|path|
                    super::relocation::resolve_project(&path,en,&window,result.map(|d|*d)))
                    .map(|doc|Item::Project(Box::new(doc)))
            }else if batch.voice_revision.is_some(){
                crate::lip::voicevox::Take::read(&path,en).map(|v|Item::Voicevox(Box::new(v)))
            }else{read_item(path,en,&window,open,plate)};
            let _=tx.send(Mail::File{batch,result});
        })?;
        Ok(())
    }
    pub(super) fn loaded(&mut self,mut batch:Batch,result:Result<Item>){
        let ticket=batch.ticket;
        if !self.loading.contains(&ticket){return}
        let r=result.and_then(|item|self.place_file(&mut batch,item)).and_then(|_|{
            if batch.paths.is_empty(){self.loading.remove(&ticket);}
            else{self.read_next(batch,None)?;}
            Ok(())
        });
        if let Err(e)=r{
            self.loading.remove(&ticket);
            if !e.is::<super::tasks::Cancelled>(){self.messages.push(format!("{e:#}"))}
        }
    }
    fn place_file(&mut self,batch:&mut Batch,item:Item)->Result<()>{
        let focus=self.d().mcp_id==batch.tab;
        if batch.import_scene {
            let mut doc=match item{
                Item::Existing(id)=>{
                    let d=self.tabs.iter().find(|d|d.mcp_id==id).context("取り込み元が閉じられました")?;
                    let source=if d.is_sequence(){d.scene_slot(d.book.as_ref().unwrap().meta.last_scene).unwrap()}else{d};
                    let mut copy=Box::new(source.duplicate_scene()?);
                    copy.name=d.name.clone();
                    copy
                }
                Item::Project(d)=>d,
                _=>anyhow::bail!("M3WEまたはPMMを選んでください"),
            };
            if doc.is_sequence(){let id=doc.book.as_ref().unwrap().meta.last_scene;doc.switch_slot(id)?;}
            let label=doc.book.as_ref().and_then(|b|b.meta.names.get(&b.meta.active)).cloned()
                .or_else(||Path::new(&doc.name).file_stem().map(|v|v.to_string_lossy().into_owned()));
            if let Some(path)=self.toon.as_ref(){doc.output.shared_toon=Some(path.clone())}
            self.messages.extend(doc.import_notices());
            let dest=self.tabs.iter_mut().find(|d|d.mcp_id==batch.tab).context("取り込み先が閉じられました")?;
            ensure!(!self.saving.contains_key(&batch.tab),"保存後にもう一度取り込んでください");
            let added=dest.include_scene(doc,label)?;
            if focus{
                self.starter=false;
                // In the sequence, the project panel selects the new source
                // so it can be placed. From a scene, start editing the import.
                if !dest.is_sequence() && !dest.has_drafts() && dest.draft_count()==0{
                    dest.switch_slot(added)?;
                    self.scene_updated(batch.tab);
                }
            }
            return Ok(())
        }
        let destination=match item{
            Item::Voicevox(take)=>{
                let d=self.d();
                ensure!(focus && !d.is_sequence() && d.actor==batch.actor && Some(d.changed)==batch.voice_revision,
                    if d.english_ui {"The target changed. Select the model and try again."}
                    else {"読み込み先が変わりました。モデルを選んでやり直してください。"});
                self.place_voicevox(*take,batch.frame)?;
                return Ok(())
            }
            Item::Project(mut doc)=>{
                if let Some((id,name))=batch.recovery.take(){
                    doc.name=name;
                    doc.path=None;
                    doc.imported_project=None;
                    doc.mark_project_change();
                    self.recovery.restored(id);
                }
                // A second open of the same path might have completed since dispatch.
                let reference=doc.path.as_ref().or(doc.imported_project.as_ref());
                let existing=self.tabs.iter().position(|d|reference.is_some()&&d.path.as_ref().or(d.imported_project.as_ref())==reference);
                if let Some(i)=existing{i}else if focus{
                    self.add(*doc);
                    self.index
                }else{
                    let mut doc=*doc;
                    doc.mmd_keys=self.prefs.mmd_keys;
                    doc.english_ui=self.prefs.english();
                    doc.english_names=self.prefs.english_names;
                    if let Some(path)=self.toon.as_ref(){doc.output.shared_toon=Some(path.clone())}
                    self.tabs.push(doc);self.tabs.len()-1
                }
            }
            Item::Existing(id)=>self.tabs.iter().position(|d|d.mcp_id==id).context("作品は既に閉じられています")?,
            item=>{
                let index=self.tabs.iter().position(|d|d.mcp_id==batch.tab).context("読み込み先の作品は既に閉じられています")?;
                let d=&mut self.tabs[index];
                ensure!(!d.is_sequence()||matches!(item,Item::Audio(_)),"モデルやモーション、背景は「シーン」に切り替えてから追加してください");
                match item{
                    Item::Audio(path)=>{self.prepare_for(batch.tab,path,true)?;return Ok(())}
                    Item::Plate(ready)=>{
                        d.accept_background(*ready,focus.then_some(&mut self.plate))?;
                        if focus{self.starter=false;}
                        self.refresh_media_review(batch.tab);
                    }
                    Item::Motion(source)=>{
                        d.stage_motion(source,batch.actor,batch.frame);
                        if d.transfer.queue.len()==1{self.queue_review(index)?;}
                    }
                    Item::Score(path,parts)=>{
                        d.lyrics.set_score(parts,&path)?;
                        // Loading only stages the tracks. Place notes after the
                        // user has selected the model and alignment in the editor.
                        if focus {self.starter=false;self.show_expression(true);}
                    }
                    Item::Model(actor,solo,images)=>{
                        let n=d.scene.actors.len();
                        ensure!(n<project::MAX_ACTORS,"モデルが多すぎます");
                        ensure!(!d.has_drafts(),"未登録のポーズをキーに登録するか、編集を取り消してください");
                        d.append_actor(*actor,focus,solo);
                        batch.actor=n;
                        if focus{self.starter=false;}
                        self.invalidate_preview(batch.tab,false);
                        if focus { self.residency.stage_images(batch.tab,images); }
                    }
                    _=>unreachable!(),
                }
                if focus{self.play=None;self.residency.play=None;self.display_current()?;}
                return Ok(())
            }
        };
        let d=&self.tabs[destination];
        batch.tab=d.mcp_id;batch.actor=d.actor;batch.frame=d.frame;
        if focus{
            self.index=destination;
            self.play=None;
            self.residency.play=None;
            self.refresh_audio();
            self.display_current()?;
        }
        Ok(())
    }
    // A background media job can complete between staging and confirmation.
    // Refresh the conflict check once on that transition, not on repaint.
    pub(super) fn refresh_media_review(&mut self,tab:u64){
        if let Some(i)=self.tabs.iter().position(|d|d.mcp_id==tab&&
            (d.transfer.reviewing()||d.transfer.plan.is_some()&&!d.transfer.ready(d)))
            &&let Err(e)=self.queue_review(i){self.messages.push(format!("{e:#}"));}
    }
    fn queue_review(&mut self,i:usize)->Result<()> {
        let d=&mut self.tabs[i];
        if d.transfer.queue.front().is_none_or(|s|s.model&&d.transfer.targets.is_empty()){return Ok(())}
        d.transfer.invalidate_review();
        let tab=d.mcp_id;
        let (ticket,input)=ReviewTicket::start(d)?;
        let tx=self.tx.clone();
        std::thread::Builder::new().name("M3WE motion review".into()).spawn(move||{
            let result=Plan::review(&ticket,input);
            let _=tx.send(Mail::Review{tab,ticket,result});
        }).inspect_err(|_|d.transfer.invalidate_review())?;
        Ok(())
    }
    pub(super) fn edit_motion(&mut self,c:Control)->Result<()>{
        use transfer::{Action as A,Strategy};
        let d=self.dm();
        match c{
            Control::Start{at}=>{ensure!(at<=1_000_000,"開始位置を確認してください");d.transfer.offset=at.to_string();}
            Control::Review=>{},
            other=>{
                let op=match other{
                    Control::Mode{mode}=>A::Mode(match mode.as_str(){"keep"=>Strategy::Keep,"replace"=>Strategy::Replace,"merge"=>Strategy::Merge,_=>anyhow::bail!("操作を選び直してください")}),
                    Control::Target{actor}=>A::Toggle(actor),Control::All=>A::All,Control::Current=>A::Current,
                    Control::Selection=>A::Selection,Control::Actor=>A::Actor,Control::Original=>A::OriginalStart,
                    Control::Apply=>A::Apply,Control::Dismiss=>A::Cancel,_=>unreachable!()
                };
                if let Some(msg)=d.configure_motion(op)?&&op==A::Apply{self.messages.push(msg);}
            }
        }
        self.queue_review(self.index)
    }
    pub(super) fn motion_snapshot(&self)->Value{
        let d=self.d();let t=&d.transfer;
        let Some(src)=t.queue.front() else{return Value::Null};
        let possible=d.scene.actors.iter().enumerate().filter_map(|(i,a)|src.accepts(i,a).then_some(i)).collect::<Vec<_>>();
        let ready=t.ready(d);
        json!({"name":src.title,"count":src.count,"total":t.queue.len(),"pose":src.pose,
            "source":src.id.to_string(),"modelEnd":src.model_end,
            "range":src.key_range,"model":src.model,"selection":src.selection_range,"from":src.from,
            "mode":match t.mode{transfer::Strategy::Keep=>"keep",transfer::Strategy::Merge=>"merge",transfer::Strategy::Replace=>"replace"},
            "targets":t.targets,"possible":possible,"frame":t.start_frame(),"busy":t.reviewing(),
            "duplicates":src.duplicates,"extra":src.trailing_bytes,
            "plan":t.plan.as_ref().filter(|_|ready).map(|p|json!({
                "first":p.first,"last":p.last,"count":p.count,"unbound":p.unbound,"conflicts":p.conflicts,"erased":p.erased,
                "hint":p.unbound_hint(d.english_ui),"conflict":p.conflict_summary(t.mode,d.english_ui),"keep":p.auto_keep
            }))})
    }
}
#[derive(Deserialize)]
#[serde(tag="kind",rename_all="camelCase")]
pub(super) enum Control{
    Review,Start{at:u32},Mode{mode:String},Target{actor:usize},All,Current,Original,
    Apply,Dismiss,Selection,Actor
}
