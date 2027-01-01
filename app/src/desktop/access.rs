//! Dispatch only on the editor thread. User grants and the list of busy
//! windows live in memory, independently of files, settings and undo history.
use super::*;
use crate::mcp::{self,Mode};
use crate::export::MatteMode;
use std::collections::BTreeSet;
use anyhow::bail;

mod scenes;
mod motion;
mod expressions;
mod rigging;
mod finishing;
mod inspection;

fn int(min:i64,max:i64)->Value{json!({"type":"integer","minimum":min,"maximum":max})}
fn num(min:f64,max:f64)->Value{json!({"type":"number","minimum":min,"maximum":max})}
fn array(item:Value,max:usize)->Value{json!({"type":"array","items":item,"minItems":1,"maxItems":max})}
fn object(props:Value,required:&[&str])->Value{
    json!({"type":"object","properties":props,"required":required,"additionalProperties":false})
}
fn string(max:usize)->Value{json!({"type":"string","minLength":1,"maxLength":max})}
fn choices(values:&[&str])->Value{json!({"type":"string","enum":values})}

pub(crate) fn register(add:&mut mcp::Register<'_>){
    let add=&mut |name:&str,description:&str,read:bool,mut props:Value,required:&[&str]|{
        let mut keys=required.to_vec();
        if !read{
            props["revision"]=string(32);
            keys.push("revision");
        }
        add(name,description,read,props,&keys)
    };
    scenes::register(add);
    motion::register(add);
    expressions::register(add);
    rigging::register(add);
    finishing::register(add);
    inspection::register(add);
}

// A cut or rig can change without moving the active document's save counter.
// Include navigation and source revisions so a delayed command can't silently
// target another camera, another scene, or a replacement cut.
fn revision(d:&Document)->String{
    use std::hash::{DefaultHasher,Hash,Hasher};
    let mut h=DefaultHasher::new();
    (d.mcp_id,d.version,d.changed,d.frame,d.actor,d.scene.end,d.scene.rig.camera,d.scene.rig.light).hash(&mut h);
    if let Some(book)=&d.book{
        let m=&book.meta;
        (m.active,&m.names,&m.sequence,m.edit.selected).hash(&mut h);
        for c in &m.edit.cuts{(c.id,c.scene,c.offset,c.length,c.hold,c.dissolve).hash(&mut h);}
        for (id,p) in &book.parked{(id,p.mcp_id,p.changed,p.scene.end).hash(&mut h);}
    }
    format!("{:016x}",h.finish())
}

fn with_context(d:&Document,mut result:Value)->Value{
    if !result.is_object(){result=json!({"data":result});}
    result["projectId"]=json!(mcp::project_id(d));
    result["sceneId"]=json!(d.book.as_ref().map_or(1,|b|b.meta.active));
    result["revision"]=json!(revision(d));
    result
}

#[tauri::command]
pub(super) fn mcp_command()->String{
    let path=std::env::current_exe().unwrap_or_else(|_|PathBuf::from(
        if cfg!(windows){"M3WE.exe"}else{"M3WE"}));
    let path=path.to_string_lossy();
    #[cfg(windows)]
    return format!("\"{}\" --mcp",path.strip_prefix(r"\\?\").unwrap_or(&path));
    #[cfg(target_os="macos")]
    return format!("'{}' --mcp",path.replace('\'', "'\\''"));
}

#[derive(Default)]
pub(super) struct Access{
    host:mcp::Host,
    captions:crate::ui::ProjectCaptions,
    busy:BTreeSet<String>,
    grant_id:u64,
    output:finishing::Output,
    picked_directory:Option<PathBuf>,
    inspection:inspection::State,
    rig_bakes:std::collections::BTreeMap<u64,rigging::BakeInfo>,
}
fn mark_edits(d:&mut Document,prior:(u64,u64),grant:u64){
    // A tab or scene switch can replace the whole Document. Never claim
    // history entries in the destination, including entries restored by Redo.
    if d.mcp_id==prior.0 && d.serial>prior.1{
        for entry in d.undo.iter_mut().rev().take_while(|entry|entry.change_id>prior.1){
            entry.mcp_grant=Some(grant);
        }
    }
}
fn owns_history(d:&Document,redo:bool,grant:u64)->bool{
    !d.has_drafts() && !(redo && d.can_restore_pose()) &&
        (if redo{d.redo.last()}else{d.undo.last()}).is_some_and(|entry|entry.mcp_grant==Some(grant))
}
impl Access {
    pub(super) fn render_allowed(&self)->bool{self.host.mode()==Mode::Edit && self.output.directory.is_some()}
    pub(super) fn grant(&self)->&'static str{
        match self.host.mode(){Mode::Off=>"off",Mode::Read=>"read",Mode::Edit=>"edit"}
    }
    pub(super) fn update_activity(&mut self,label:String,busy:bool){
        if busy&&self.host.mode()==Mode::Edit{self.busy.insert(label);}
        else{self.busy.remove(&label);}
    }
}

#[tauri::command]
pub(super) fn editing(bridge:tauri::State<'_,Bridge>,window:tauri::WebviewWindow,busy:bool){
    let _=bridge.tx.send(Mail::Activity(window.label().to_owned(),busy));
}
impl Editor{
    // Only the editor's permission panel can request the native picker.
    // A tentative choice must not change a live client's grant.
    pub(super) fn access_location(&mut self,pick:bool)->Result<Value>{
        if pick{
            let title=if self.prefs.english(){"Choose a folder for exports from connected apps"}
                else{"接続したアプリからの書き出し先を選択"};
            let mut dialog=self.picker(self.d(),"export").set_title(title);
            if let Some(dir)=self.access.picked_directory.as_ref().or(self.access.output.directory.as_ref()){
                dialog=dialog.set_directory(dir);
            }
            let Some(dir)=dialog.pick_folder() else{return Ok(Value::Null)};
            self.access.picked_directory=Some(crate::project::local_directory(&dir)?);
        }else{
            self.access.picked_directory=None;
        }
        Ok(json!({"defaultPath":finishing::default_directory(),"active":self.access.output.directory,
            "picked":self.access.picked_directory}))
    }
    pub(super) fn set_access(&mut self,grant:&str,confirmed:bool,render:bool,directory:Option<PathBuf>)->Result<()>{
        let next=match grant{"off"=>Mode::Off,"read"=>Mode::Read,"edit"=>Mode::Edit,_=>bail!("接続方法を確認してください")};
        let before=self.access.host.mode();
        ensure!(!render || (next==Mode::Edit && confirmed),"画像・動画の書き出しには編集許可が必要です");
        ensure!(next==Mode::Off || before==Mode::Edit||confirmed,"この起動中に許可する操作を確認してください");
        ensure!(render==directory.is_some(),"書き出し先を確認してください");
        let directory=directory.map(|path|finishing::grant_directory(
            &path,finishing::default_directory().as_deref(),self.access.picked_directory.as_deref(),
            self.access.output.directory.as_deref())).transpose()?;
        self.access.picked_directory=None;
        if next==before && directory==self.access.output.directory{return Ok(())}
        let tx=self.tx.clone();
        if before!=next{self.access.busy.clear();}
        self.access.output=Default::default();
        self.access.inspection=Default::default();
        self.access.grant_id=mcp::new_id();
        self.access.rig_bakes.clear();
        let result=self.access.host.listen(next,move||{let _=tx.send(Mail::Client);});
        if result.is_err(){self.send_state();}else{self.access.output.directory=directory;}
        result
    }
    fn client_playing(&self)->bool{self.play.is_some()||self.residency.play.is_some()}
    fn client_scene(&self)->Value{
        let d=self.d();
        let mut result=mcp::scene_report(d,self.handles.is_dragging(),self.client_playing(),self.play.as_ref().and_then(|v|v.until));
        result["activeActorId"]=json!(d.scene.actors.get(d.actor).map(|_|mcp::actor_id(d,d.actor)));
        let edit=self.access.host.mode()==Mode::Edit;
        for (redo,field) in [(false,"canUndo"),(true,"canRedo")]{
            result[field]=json!(edit && owns_history(d,redo,self.access.grant_id));
        }
        result
    }
    fn prepare_client_read(&mut self,call:&mcp::Call)->Result<Box<dyn FnOnce()->Result<Value>+Send>>{
        let name=mcp::text_field(&call.payload,"name")?;
        if name=="get_preview"{return Ok(Box::new(self.read_for_client()?));}
        inspection::prepare(self,name,&call.payload["args"],&call.cancelled)
    }
    pub(super) fn process_client(&mut self){
        let call=match self.access.host.next_call(){
            Ok(Some(call))=>call,
            Ok(None)=>return,
            Err(e)=>{self.messages.push(e.to_string());self.send_state();return}
        };
        match self.client_request(&call){
            Ok(None)=>match self.prepare_client_read(&call){
                Ok(read)=>{
                    std::thread::spawn(move||{if call.alive(){call.reply(read())}});
                }
                Err(e)=>call.reply(Err(e)),
            },
            Ok(Some(value))=>call.reply(Ok(value)),
            Err(e)=>call.reply(Err(e)),
        }
    }
    /// None schedules a read-only inspection outside the editor thread.
    fn client_request(&mut self,call:&mcp::Call)->Result<Option<Value>>{
        use mcp::{project_id,text_field,number,resolve_actor};
        let name=text_field(&call.payload,"name")?;
        let args=&call.payload["args"];
        let mode=self.access.host.mode();
        let read=mcp::access(name,args,mode)?;
        ensure!(self.decision.is_none()&&self.after_write.is_none()&&!self.shutdown && self.change.pending.is_none()&&!self.pmd.open()&&self.library.warning.is_none(),
            "編集中のダイアログを閉じてください");
        if name=="list_projects"{
            let projects=mcp::project_list(&self.tabs,&mut self.access.captions,self.prefs.english(),self.index,self.handles.is_dragging());
            return Ok(Some(json!({"mode":self.access.grant(),"renderAllowed":self.access.render_allowed(),"activeProjectId":project_id(self.d()),"projects":projects})))
        }
        let id=text_field(args,"projectId")?;
        let i=self.tabs.iter().position(|d|project_id(d)==id).context("タブが見つかりません。list_projects で確認してください")?;
        ensure!(self.index==i||name=="activate_project","選択中のタブと projectId が異なります");
        if let Some(expected)=args["revision"].as_str(){
            ensure!(expected==revision(self.d()), "編集対象が変わりました。get_scene で確認してください");
        }
        if read{
            let data=match name{
                "get_sequence"=>scenes::view(self.d(),args)?,
                "list_motion_clips"=>motion::read(self,name,args)?,
                "get_dialogue"|"list_presets"=>expressions::read(self,name,args)?,
                "get_composite"|"get_render_status"=>finishing::read(self,name,args)?,
                "get_rig"|"get_physics"=>rigging::read(self,name,args)?,
                "get_scene"=>self.client_scene(),
                #[cfg(feature="mme-runtime")]
                "inspect_mme"|"preview_mme"=>return Ok(None),
                "get_preview"|"inspect_project"|"preview_frames"|"compare_frames"|"inspect_framing"=>return Ok(None),
                "list_tracks"=>mcp::list_tracks(self.d(),args)?,
                "get_keys"|"sample_track"=>mcp::read_keys(self.d(),args,name=="sample_track")?,
                "list_markers"=>mcp::markers(self.d(),args)?,
                _=>bail!("未対応の読み取り操作です")
            };
            return Ok(Some(with_context(self.d(),data)))
        }
        ensure!(self.dialog.is_none() && !self.models.open() && self.d().transfer.queue.is_empty()
            && self.composite.preview(self.d()).is_none(), "編集中の操作を完了してください");
        ensure!(!self.calculating.contains_key(&self.d().mcp_id) || (name=="bake_physics" && args["op"]=="cancel"), "計算が終わってから操作してください");
        ensure!(!self.d().is_sequence() || matches!(name,
            "edit_layer"|"edit_effect"|"start_render"|"cancel_render"|"edit_scene"|"edit_cut"|"seek"|"playback"|"set_playback_range"|"activate_project"|"undo"|"redo"|"set_markers"),
            "キーの編集には元のシーンを開いてください");
        ensure!(self.access.busy.is_empty()&&!self.handles.is_dragging()&&(self.exporting.is_none()||name=="cancel_render")
            &&self.loading.is_empty()&&self.saving.is_empty()&&self.change.reading.is_none()
            &&self.d().clip_state.preview.is_none()&&!self.expression,
            "入力・ドラッグ・書き出し・表情の編集を終了してください");
        mcp::check_draft(self.d(),name,self.client_playing())?;
        ensure!(!self.client_playing()||name=="playback","再生中です。先に playback で停止してください");
        ensure!(call.alive(),"要求の期限を過ぎました");
        let prior=(self.d().mcp_id,self.d().serial);
        let mut report=None;
        let mut command=None;
        match name{
            "edit_layer"|"edit_effect"|"start_render"|"cancel_render"=>report=Some(finishing::edit(self,name,args)?),
            "edit_scene"|"edit_cut"=>report=Some(scenes::edit(self,name,args)?),
            "edit_camera"|"edit_light"|"edit_camera_cut"|"set_camera_motion"|"set_camera_projection"|
            "set_physics"|"set_physics_key"|"bake_physics"=>report=Some(rigging::edit(self,name,args)?),
            "select_actor"|"edit_dialogue"|"set_blink"|"set_gaze"|"place_preset"=>
                report=Some(expressions::edit(self,name,args)?),
            "select_bones"|"edit_keys"|"set_key_curves"|"create_motion_clip"|"edit_motion_clip"=>
                report=Some(motion::edit(self,name,args)?),
            "activate_project"=>command=Some(Action::Tab{id:self.tabs[i].mcp_id.to_string()}),
            "seek"=>{
                let frame=number(args,"frame",0);
                ensure!(frame<=self.d().scene.end,"シーンの範囲外です");
                command=Some(Action::Seek{frame,preview:false});
            }
            "playback"=>{
                if self.client_playing()!=(args["playing"]==true){command=Some(Action::Play);}
                else{return Ok(Some(self.client_scene()))}
            }
            "set_playback_range"=>{
                let (start,end,_)=mcp::interval(args)?;
                command=Some(Action::Range{start,end});
            }
            "set_work_visibility"=>{
                let mode=text_field(args,"mode")?;
                let index=if mode=="reset"{
                    ensure!(args.get("actorId").is_none(),"reset は actorId を省略してください");
                    None
                }else{
                    let index=resolve_actor(self.d(),text_field(args,"actorId")?)?;
                    if (mode=="hide")==self.d().hidden.contains(&index){return Ok(Some(self.client_scene()))}
                    Some(index)
                };
                command=Some(Action::Object{actor:self.d().actor,command:objects::Control::Hide{index,solo:false}});
            }
            "set_model_matte"=>{
                let id=resolve_actor(self.d(),text_field(args,"actorId")?)?;
                let kind=match text_field(args,"mode")?{
                    "None"=>MatteMode::None,"Isolated"=>MatteMode::Isolated,"Visible"=>MatteMode::Visible,
                    _=>bail!("マットの指定が不正です"),
                };
                self.dm().set_matte(id,kind);
            }
            "select_track"=>{
                let target=mcp::resolve(self.d(),args)?;
                let bone=matches!(target,Target::Bone(..));
                let ambient=target==Target::Light&&self.d().scene.rig.kind()==crate::rig::Kind::Ambient;
                let axis=number(args,"axis",if bone{5}else if ambient{3}else{0}) as usize;
                ensure!(!ambient||axis>=3,"環境光は色の軸を選択してください");
                ensure!(axis<target.labels().len(),"軸が範囲外です");
                if bone{self.handles.translate=axis<3;}
                command=Some(Action::Choose{target:super::keyframes::Row::Property(target),axis:Some(axis),frames:None,base:None});
            }
            "set_keys"=>report=Some(mcp::set_keys(self.dm(),args)?),
            "set_markers"=>report=Some(mcp::set_markers(self.dm(),args)?),
            "undo"|"redo"=>{
                let redo=name=="redo";
                ensure!(owns_history(self.d(),redo,self.access.grant_id),
                    "直前の履歴がこの接続での編集ではありません。手作業の履歴はM3WEで操作してください");
                command=Some(if redo{Action::Redo}else{Action::Undo});
            }
            _=>bail!("未対応の編集操作です")
        }
        if let Some(command)=command{
            // Route transport, tab switches, axis selection and history through
            // the same code as the UI, preserving audio and preview ownership.
            self.act(command)?;
        }else if !matches!(name,"start_render"|"cancel_render"){
            if self.d().dirty(){self.starter=false;}
            self.display_current()?;
        }
        let grant=self.access.grant_id;
        mark_edits(self.dm(),prior,grant);
        self.send_state();
        Ok(Some(with_context(self.d(),report.unwrap_or_else(||self.client_scene()))))
    }
}

#[cfg(test)]
mod safety_tests {
    use super::*;
    #[test]
    fn connection_cannot_revert_human_edits_or_a_previous_grant() -> Result<()> {
        let mut doc=Document::new_blank();
        let mark=|doc:&mut Document,frame| mcp::set_markers(doc,
            &json!({"markers":[{"name":"点","frame":frame}]}));
        mark(&mut doc, 1)?;
        let prior=(doc.mcp_id,doc.serial);
        mark(&mut doc, 2)?;
        mark_edits(&mut doc,prior,5);
        assert!(owns_history(&doc,false,5));
        assert!(!owns_history(&doc,false,6));
        doc.history(false);
        assert!(!owns_history(&doc,false,5));
        assert!(owns_history(&doc,true,5));
        assert!(!owns_history(&doc,true,6));
        doc.history(true);
        mark(&mut doc, 3)?;
        assert!(!owns_history(&doc,false,5));
        doc.history(false);
        assert!(!owns_history(&doc,true,5));
        Ok(())
    }
}
