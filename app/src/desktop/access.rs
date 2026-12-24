//! Dispatch only on the editor thread. User grants and the list of busy
//! windows live in memory, independently of files, settings and undo history.
use super::*;
use crate::mcp::{self,Mode};
use crate::export::MatteMode;
use std::collections::BTreeSet;
use anyhow::bail;

#[derive(Default)]
pub(super) struct Access{
    host:mcp::Host,
    captions:crate::ui::ProjectCaptions,
    busy:BTreeSet<String>,
}
impl Access {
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
    pub(super) fn set_access(&mut self,grant:&str,confirmed:bool)->Result<()>{
        let next=match grant{"off"=>Mode::Off,"read"=>Mode::Read,"edit"=>Mode::Edit,_=>bail!("接続方法を確認してください")};
        let before=self.access.host.mode();
        if next==before{return Ok(())}
        ensure!(next==Mode::Off || before==Mode::Edit||confirmed,"この起動中に許可する操作を確認してください");
        let tx=self.tx.clone();
        self.access.busy.clear();
        let result=self.access.host.listen(next,move||{let _=tx.send(Mail::Client);});
        if result.is_err(){self.send_state();}
        result
    }
    fn client_playing(&self)->bool{self.play.is_some()||self.residency.play.is_some()}
    fn client_scene(&self)->Value{
        mcp::scene_report(self.d(),self.handles.is_dragging(),self.client_playing(),self.play.as_ref().and_then(|v|v.until))
    }
    pub(super) fn process_client(&mut self){
        let call=match self.access.host.next_call(){
            Ok(Some(call))=>call,
            Ok(None)=>return,
            Err(e)=>{self.messages.push(e.to_string());self.send_state();return}
        };
        match self.client_request(&call){
            Ok(None)=>match self.read_for_client(){
                Ok(read)=>{
                    std::thread::spawn(move||{if call.alive(){call.reply(read())}});
                }
                Err(e)=>call.reply(Err(e)),
            },
            Ok(Some(value))=>call.reply(Ok(value)),
            Err(e)=>call.reply(Err(e)),
        }
    }
    /// None requests an asynchronous preview of the active project.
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
            return Ok(Some(json!({"mode":self.access.grant(),"activeProjectId":project_id(self.d()),"projects":projects})))
        }
        let id=text_field(args,"projectId")?;
        let i=self.tabs.iter().position(|d|project_id(d)==id).context("タブが見つかりません。list_projects で確認してください")?;
        ensure!(self.index==i||name=="activate_project","選択中のタブと projectId が異なります");
        if read{
            return Ok(Some(match name{
                "get_scene"=>self.client_scene(),
                "get_preview"=>return Ok(None),
                "list_tracks"=>mcp::list_tracks(self.d(),args)?,
                "get_keys"|"sample_track"=>mcp::read_keys(self.d(),args,name=="sample_track")?,
                "list_markers"=>mcp::markers(self.d(),args)?,
                _=>bail!("未対応の読み取り操作です")
            }))
        }
        ensure!(self.access.busy.is_empty()&&!self.handles.is_dragging()&&self.exporting.is_none()
            &&self.loading.is_empty()&&self.saving.is_empty()&&self.change.reading.is_none()
            &&self.d().clip_state.preview.is_none()&&!self.expression,
            "入力・ドラッグ・書き出し・表情の編集を終了してください");
        mcp::check_draft(self.d(),name,self.client_playing())?;
        ensure!(!self.client_playing()||name=="playback","再生中です。先に playback で停止してください");
        ensure!(call.alive(),"要求の期限を過ぎました");
        let mut report=None;
        let mut command=None;
        match name{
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
                let axis=number(args,"axis",if bone{5}else{0}) as usize;
                ensure!(axis<target.labels().len(),"軸が範囲外です");
                if bone{self.handles.translate=axis<3;}
                command=Some(Action::Choose{target:super::keyframes::Row::Property(target),axis:Some(axis),frames:None,base:None});
            }
            "set_keys"=>report=Some(mcp::set_keys(self.dm(),args)?),
            "set_markers"=>report=Some(mcp::set_markers(self.dm(),args)?),
            "undo"|"redo"=>{
                let redo=name=="redo";
                ensure!(if redo{!self.d().can_restore_pose()&&!self.d().redo.is_empty()}else{!self.d().undo.is_empty()},
                    "対象の履歴がありません");
                command=Some(if redo{Action::Redo}else{Action::Undo});
            }
            _=>bail!("未対応の編集操作です")
        }
        if let Some(command)=command{
            // Route transport, tab switches, axis selection and history through
            // the same code as the UI, preserving audio and preview ownership.
            self.act(command)?;
        }else{
            if self.d().dirty(){self.starter=false;}
            self.display_current()?;
        }
        self.messages.push(format!("MCP   {}　{} F　{}",self.d().name,self.d().frame,name));
        self.send_state();
        Ok(Some(report.unwrap_or_else(||self.client_scene())))
    }
}
