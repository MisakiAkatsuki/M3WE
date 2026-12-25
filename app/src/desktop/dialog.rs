//! A modal preview borrows the editor's native GPU surface. It owns its own
//! playhead, so inspecting a movie never seeks the project or clears a pose.
use super::*;
use crate::track::Keys;

#[derive(Clone,Copy,Debug,PartialEq,Eq,Deserialize)]
#[serde(rename_all="camelCase")]
pub(super) enum Tool { Work, Background, Ground, Quality, Paths, Bone, Camera }

#[derive(Deserialize)]
#[serde(tag="kind",rename_all="camelCase")]
pub(super) enum Request {
    Open{tool:Tool,window:String,rect:Rect,scale:f32},
    Resize{rect:Rect,scale:f32},
    Frame{frame:u32,playing:bool},
    Original{visible:bool},
    Camera{values:[Option<f32>;8],perspective:bool},
    Bone{values:[Option<f32>;6]},
    Close{apply:bool},
}

struct PathOptions {
    params:(u32,u32,bool,bool),
    target:Target,
    row:usize,
    selection:crate::edit::Selection,
    rows:Vec<Target>,
}

pub(super) struct Preview {
    pub id:String,
    pub tool:Tool,
    pub window:String,
    tab:u64,
    rect:Rect,
    scale:f32,
    at:u32,
    playing:bool,
    original:bool,
    starter:bool,
    prefs:stage::Prefs,
    live:(quality::Device,bool,bool,bool),
    bones:Option<crate::pose_edit::Draft>,
    camera:Option<Keys>,
    paths:Option<PathOptions>,
    pub pending:bool,
    revision:u64,
}

impl Preview {
    pub fn remember_stage(&mut self,rect:Rect,scale:f32){
        self.rect=rect;
        self.scale=scale;
    }
    fn owns_settings(&self)->bool{
        matches!(self.tool,Tool::Work|Tool::Background|Tool::Ground|Tool::Quality)
    }
}

impl Editor {
    pub(super) fn preview_window(&self)->Result<WebviewWindow>{
        if let Some(p)=&self.dialog {
            return self.window.get_webview_window(&p.window).context("プレビューを表示するウィンドウがありません");
        }
        if self.viewer_detached(){
            layout::Panel::View.window(&self.window).context("ビューワーが閉じられました")
        }else{Ok(self.window.clone())}
    }

    fn locate_dialog(&mut self,rect:Rect,scale:f32)->Result<()>{
        ensure!(rect.valid() && rect.monitor.is_none() && (0.5..=8.).contains(&scale),"プレビューの大きさを確認してください");
        self.rect=rect;
        self.handles.scale=scale;
        Ok(())
    }

    pub(super) fn inspect(&mut self,id:String,request:Request)->Result<Value>{
        if let Request::Open{tool,window,rect,scale}=request {
            ensure!(self.dialog.is_none() && !id.is_empty() && self.decision.is_none(),"先に設定画面を閉じてください");
            ensure!(matches!(window.as_str(),"main"|"panel-scene"|"panel-view"|"panel-properties"|"panel-timeline")
                && self.window.get_webview_window(&window).is_some(),"表示先がありません");
            self.cancel_grab();
            self.play=None;
            self.residency.play=None;
            self.sync_audio();
            let d=self.d();
            let paths=&self.handles.paths;
            let preview=Preview {
                id,window,tool,tab:d.mcp_id,rect:self.rect,scale:self.handles.scale,
                at:d.frame,playing:false,original:false,starter:self.starter,
                prefs:self.prefs.clone(),live:(self.live.device,self.live.cpu_skin,self.live.springs,self.live.rays),
                paths:(tool==Tool::Paths).then(||PathOptions{
                    params:(paths.radius,paths.ghost,paths.tip,paths.numbers),target:d.target.clone(),
                    row:d.axis,selection:d.sel.clone(),rows:d.timeline.selected_rows.iter().cloned().collect(),
                }),
                bones:None,camera:None,pending:false,revision:self.serial,
            };
            self.locate_dialog(rect,scale)?;
            if preview.window!=if self.viewer_detached(){"panel-view"}else{"main"}{self.display=None;}
            if preview.owns_settings(){self.dm().begin_settings();}
            self.prefs.previewing=matches!(tool,Tool::Quality|Tool::Work);
            self.dialog=Some(preview);
            if let Err(error)=self.display_current(){
                self.finish_dialog(false)?;
                return Err(error);
            }
            return Ok(self.snapshot())
        }
        let Some(p)=&mut self.dialog else{return Ok(Value::Null)};
        if p.id!=id{return Ok(Value::Null)}
        let d=&mut self.tabs[self.index];
        ensure!(p.tab==d.mcp_id,"作品が切り替わりました");
        match request {
            Request::Open{..}=>unreachable!(),
            Request::Close{apply}=>{
                if apply {
                    ensure!(!p.pending,"背景の読み込み中です");
                    ensure!(p.tool!=Tool::Quality||!self.live.pending,"描画設定を反映中です");
                }
                self.finish_dialog(apply)?;
                self.display_current()?;
                return Ok(self.snapshot())
            }
            Request::Resize{rect,scale}=>self.locate_dialog(rect,scale)?,
            Request::Frame{frame,playing}=>{
                ensure!(matches!(p.tool,Tool::Work|Tool::Background|Tool::Ground|Tool::Quality),"動画を再生できません");
                p.at=frame.min(d.scene.end);
                p.playing=playing;
            }
            Request::Original{visible}=>p.original=visible,
            Request::Camera{values,perspective}=>{
                ensure!(p.tool==Tool::Camera&&d.target==Target::Camera,"カメラを選択してください");
                p.camera=d.camera_fields(values,Some(perspective))?.and_then(|view|d.camera_field_keys(view));
            }
            Request::Bone{values}=>{
                ensure!(p.tool==Tool::Bone && values.iter().flatten().all(|n|n.is_finite()&&n.abs()<=1e6),"ボーンの数値を確認してください");
                p.revision=p.revision.wrapping_add(1);
                p.bones=Some(d.bone_field_preview(values));
            }
        }
        self.draw(0.,false)?;
        Ok(Value::Null)
    }

    pub(super) fn finish_dialog(&mut self,apply:bool)->Result<()>{
        let Some(p)=self.dialog.take() else{return Ok(())};
        if p.window!=if self.viewer_detached(){"panel-view"}else{"main"}{self.display=None;}
        self.rect=p.rect;
        self.handles.scale=p.scale;
        let save=std::mem::take(&mut self.prefs.previewing);
        let show_paths=p.paths.as_ref().is_some_and(|before|{
            let path=&self.handles.paths;
            (path.radius>0||path.ghost>0) &&
                (before.params!=(path.radius,path.ghost,path.tip,path.numbers)||before.target!=self.d().target)
        });
        if p.tool==Tool::Work{self.work_preview.cancel_replacement(p.tab);}
        let owns_settings=p.owns_settings();
        if let Some(paths)=p.paths {
            self.handles.paths.stop_check();
            if !apply{
                let (radius,ghost,tip,numbers)=paths.params;
                self.handles.paths.configure(radius,ghost,tip,numbers);
                if let Some(d)=self.tabs.iter_mut().find(|d|d.mcp_id==p.tab) {
                    d.target=paths.target;
                    d.axis=paths.row;
                    d.sel=paths.selection;
                    d.timeline.selected_rows=paths.rows.into_iter().collect();
                }
            }
        }
        if owns_settings && let Some(d)=self.tabs.iter_mut().find(|d|d.mcp_id==p.tab) {
            d.finish_settings(apply);
        }
        if apply {
            if show_paths || (p.tool==Tool::Work && self.d().output_state.work_background.mode!=crate::camera_follow::WorkBackgroundMode::Output){
                let d=self.dm();
                d.restore_work_camera(None);
                d.follow.edit=false;
            }
            if save && let Err(error)=self.prefs.save(){self.problem(error);}
            if self.d().dirty(){self.starter=false;}
        }else{
            self.starter=p.starter;
            if p.tool==Tool::Work {self.prefs.grid=p.prefs.grid;}
            if p.tool==Tool::Quality {
                self.restore_display_settings(&p.prefs,p.live)?;
            }
        }
        Ok(())
    }

    pub(super) fn draw(&mut self,frame:f32,playing:bool)->Result<()>{
        let Some(p)=&mut self.dialog else{return self.draw_surface(frame,playing)};
        let d=&mut self.tabs[self.index];
        if p.tab!=d.mcp_id {
            self.finish_dialog(false)?;
            return self.draw_surface(frame,playing);
        }
        let (at,moving,original,tool)=(p.at,p.playing,p.original,p.tool);
        let saved=(d.orbit,d.follow.clone(),d.fit_work_pending,d.version,self.starter,self.expression);
        self.starter=false;
        d.fit_work_pending=false;
        let saved_grid=self.prefs.grid;
        if original {
            d.swap_settings_preview();
            self.prefs.grid=p.prefs.grid;
        }
        if matches!(tool,Tool::Work|Tool::Paths|Tool::Bone) {
            d.restore_work_camera(None);
            d.follow.edit=false;
            d.follow.playback=false;
        }else if matches!(tool,Tool::Background|Tool::Camera) {
            d.orbit=None;
            d.follow.finder=None;
            self.expression=false;
        }
        if !original {
            if let Some(ref mut bones)=p.bones{
                std::mem::swap(&mut d.draft,bones);
                d.version=u64::MAX-p.revision;
            }
            if let Some(Keys::Camera(keys))=&mut p.camera{std::mem::swap(&mut d.scene.camera,keys);}
        }
        let result=self.draw_surface(at as f32,moving);
        let p=self.dialog.as_mut().unwrap();
        let d=&mut self.tabs[self.index];
        if original {
            d.swap_settings_preview();
            self.prefs.grid=saved_grid;
        }else{
            if let Some(ref mut bones)=p.bones{std::mem::swap(&mut d.draft,bones);}
            if let Some(Keys::Camera(keys))=&mut p.camera{std::mem::swap(&mut d.scene.camera,keys);}
        }
        (d.orbit,d.follow,d.fit_work_pending,d.version,self.starter,self.expression)=saved;
        result
    }
}
