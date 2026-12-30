use super::*;
use crate::{camera_follow as nav, edit::Selection, language::UiLanguage};

#[derive(Deserialize,Default)]
#[serde(rename_all="camelCase")]
pub(super) enum MotionPicker {
    #[default]
    Motion,
    Pose,
    Score,
    Voicevox,
}

#[derive(Deserialize)]
#[serde(rename_all="camelCase")]
pub(super) enum MorphAction { Reset, Restore, Record }

#[derive(Deserialize)]
#[serde(tag="op", rename_all="camelCase")]
pub(super) enum Action {
    #[cfg(windows)]
    Environment,
    Inspector{id:String,request:super::dialog::Request},
    Sequence{command:super::sequence::Command},
    Composite{control:super::composite::Control},
    Access{grant:String,#[serde(default)] confirmed:bool,#[serde(default)] render:bool,directory:Option<PathBuf>},
    AccessLocation{pick:bool},
    SaveDecision{token:String,except:Option<Vec<String>>,#[serde(default)] choices:closing::KeyChoices},
    ReadSavePending{token:String,id:String},
    Recovery{command:String,id:Option<String>},
    CollectAssets{command:super::collect::Command,#[serde(default)] include:bool},
    State, RetryPreview, SaveAsset{kind:String,review:Option<crate::ui::assign::model_export::Selection>},
    Quality{change:super::quality::Change},
    Screen{item:super::screen::Toggle,at:Option<[f32;2]>},
    Layout{change:super::layout::Change},
    Time{command:super::time::Event,revision:Option<String>},
    Adjust{request:crate::sheet::curves::adjustment::Adjust},
    Batch{request:crate::ui::batch::Request},
    AllMorphs{actor:usize,change:MorphAction},
    Correction{actor:usize,version:String,kind:String,index:Option<usize>,value:Option<u8>},
    Library{command:super::library::Control}, FaceLight,
    Shelf{actor:usize,at:u32,version:String,current:Option<String>,command:super::library::Scratch},
    CancelOpen,Motion{command:super::assets::Control},PickMotion{#[serde(default)] kind:MotionPicker},
    OpenModels, OpenAccessories, OpenProjects,
    ModelCard{token:u64}, ModelChoice{token:u64,index:Option<usize>}, AddModel{token:u64,apply:bool,solo:bool},
    ChangeModel, ConfirmModel{token:u64,apply:bool,#[serde(default)]images:bool}, EnglishNames,
    ReadNotes, WriteNotes{actor:usize,slot:u8,value:String,previous:String},
    ReadPending, ReviewPending{frame:u32,version:String,targets:Vec<Target>,record:bool},
    Pmd{command:super::pmd::Command,revision:Option<u64>},
    ReadAssignment, Assign{actor:usize,version:String,kind:u8,name:String,to:String},
    Audio {command:super::audio::Control},
    Background{command:super::backdrop::Control},
    Capture{method:super::capture::Method},
    RenderFolder, RenderTarget{settings:super::output::Settings},
    Render{settings:super::output::Settings,preview:bool,index:Option<u32>,target:Option<usize>},
    CancelRender,CompareRender,RenderMonitor{visible:bool},OutputSize{width:u32,height:u32},
    Mattes{items:Vec<(usize,crate::export::MatteMode)>, shadows:Option<crate::export::ShadowOutput>,maps:Option<crate::export::MapOutput>},
    PresetTrace{index:usize,generation:u64,actor:usize,lane:usize,duration:u32,gain:f32},
    Samples{target:Target,left:f32,right:f32,width:usize,axes:Vec<usize>,speed:bool},
    Wave {left:f32,span:f32,width:usize},
    Viewport { rect:Rect,scale:Option<f32>,#[serde(default)] detached:bool },
    ReferenceTarget { window:String,owner:Option<String> },
    Handles {command:super::handles::Control},
    Object{actor:usize,command:super::objects::Control},
    Parent{command:super::attachment::Control,target:Target,frame:u32,version:String},
    ParentOptions{index:usize}, Bake{kind:super::bakes::Task},
    FocusOptions{index:usize}, Gaze{actor:usize,revision:String,setting:Option<crate::gaze::Gaze>},
    TargetCamera{index:usize,revision:String,setting:Option<crate::target_camera::TargetCamera>},
    CameraRig{index:usize,revision:String,setting:Option<crate::camera_rig::CameraRig>,rebase:bool},
    Force{version:String,command:super::forces::Command},
    Quit, New, Open, Tab {id:String}, Close {id:String}, Save { #[serde(default)] copy:bool }, SaveAll,
    Appearance { theme:usize, language:UiLanguage },
    Preferences { settings:super::preferences::Changes },
    CoverFrame { clear:bool },
    Shortcuts{mmd:bool}, ProjectFolders, Remember,
    Actor {index:usize},
    Choose {target:super::keyframes::Row, axis:Option<usize>, frames:Option<Selection>,base:Option<bool>},
    Expression{open:bool,lens:Option<u8>}, MouthDefault{ease:[u8;2]},
    Listen{start:u32,end:u32},
    Dialogue{actor:usize,slot:Option<usize>,revision:String,command:crate::lip::studio::Control},
    Pick{items:Vec<super::keyframes::Pick>,add:bool},
    Clip{id:Option<String>,lane:Option<usize>,command:super::keyframes::Control},
    Seek {frame:u32, #[serde(default)] preview:bool}, Jump {forward:bool},
    Range {start:u32, end:u32}, Length {end:u32},
    Play, Loop, Rate {hz:u32,speed:f64},
    Key {axis:usize,value:Option<f32>,frame:Option<u32>}, Delete, Copy, Cut, Paste,
    Move {delta:i32}, Ease {change:super::keyframes::Change, axes:Vec<usize>},
    SaveCurve{name:String,curve:Option<[u8;4]>,expected:Option<[u8;4]>},
    GraphReference{kind:super::keyframes::Compare},
    ScaleGraph{axis:usize,upper:bool,by:f32,target:Target,keys:Selection,revision:String},
    MoveGraph{axis:usize,frame:u32,delta:i32,value:f32,target:Target,keys:Selection,revision:String},
    Undo, Redo, AutoKey, RecordAll, RecordRow, Arm{target:Option<crate::sheet::control::RecordTarget>}, Discard, Property { target:Target, axis:usize, value:f32 },
    DisplayFrame{actor:usize,index:usize,select:bool},
    CameraValues{camera:usize,frame:u32,revision:String,values:[Option<f32>;8],perspective:Option<bool>},
    LightPreset{light:usize,preset:crate::studio::LightPreset},
    Camera {output:bool}, Fit, Outside, Mask, Grid, Monitor,
    Margin{value:crate::ui::output_tools::Margin},
    Look{look:crate::render::Look}, Wire{mode:u8}, Edges, HighShadow,
    Ground{settings:Option<crate::ui::output_tools::Ground>,apply:bool},
    Rig {action:crate::rig::Action}, Follow {action:nav::Action}, BindView,
    EditCut {from:u32,to:Option<u32>,frames:Option<u32>,source:Option<usize>},
    PlaceCut {at:u32,source:usize,frames:u32},
    View {side:usize}, Perspective, Orbit {dx:f32,dy:f32,middle:bool,shift:bool,ctrl:bool},
    RecordEvent{target:crate::sheet::control::Lane},
    ShadowKey{mode:Option<u8>,range:Option<f32>},
    ScrollMode{mode:stage::ScrollMode,trackpad:Option<stage::Trackpad>}, Magnify{ratio:f32},
    Zoom {change:f32}, Shadows {style:crate::render::Shadows}, Physics {mode:crate::physics::Mode,modern:bool},
}

pub(super) fn check_target(doc:&Document,t:&Target)->Result<()>{
    let a=&doc.scene.actors;
    ensure!(match t{
        Target::Bone(i,n)=>a.get(*i).is_some_and(|a|a.model.bones.iter().any(|b|b.name==*n)),
        Target::Face(i,n)=>a.get(*i).is_some_and(|a|a.model.morphs.iter().any(|m|m.name==*n)),
        Target::Accessory(i)=>a.get(*i).is_some_and(|a|!a.accessory.is_empty()),
        _=>true
    },"対象が変わりました。選び直してください");
    Ok(())
}

impl Editor{
    pub(super) fn show_expression(&mut self,open:bool){
        if open {
            self.leave_shelf();
            self.composite=Default::default();
        }
        self.expression=open;
    }

    fn tab_index(&self,id:&str)->Result<usize>{
        self.tabs.iter().position(|d|d.mcp_id.to_string()==id).context("作品は既に閉じられています")
    }
    // Resolve channel names and before/after values only when opening the
    // review dialog, never on each pointer move or timeline snapshot.
    fn pending_changes(d:&Document)->Result<Value>{
        d.validate_recording_drafts()?;
        let en=d.english_ui;
        let mut rows=Vec::with_capacity(d.draft_count());
        for target in d.pending_targets(){
            let keys=d.pending_keys_for(&target).context("未登録の内容が変わりました")?;
            let from=target.values_at(&d.scene,d.frame);
            let to=keys.components(d.frame as f32,false);
            let mut changes:Vec<_>=(0..target.labels().len()).filter(|&i|from[i]!=to[i])
                .map(|i|json!([d.display_axis(&target,i),from[i],to[i],(3..=5).contains(&i)])).collect();
            if let Target::Accessory(i)=&target{
                let before=crate::track::accessory_at(&d.scene.actors[*i].accessory,d.frame);
                let after=&d.draft.accessories[i];
                if before.hidden!=after.hidden{
                    changes.push(json!([if en{"Visible"}else{"表示"},!before.hidden,!after.hidden]));
                }
                if before.shadow!=after.shadow{
                    changes.push(json!([if en{"Shadow"}else{"影"},before.shadow,after.shadow]));
                }
                if before.parent!=after.parent{
                    let label=|parent:Option<(usize,usize)>|parent.and_then(|(actor,bone)|{
                        let m=&d.scene.actors.get(actor)?.model;
                        Some(format!("{}. {} / {}",actor+1,m.label(d.english_names),m.bone_label(&m.bones.get(bone)?.name,d.english_names)))
                    }).unwrap_or_else(||if en{"None".into()}else{"なし".into()});
                    changes.push(json!([if en{"Parent"}else{"親"},label(before.parent),label(after.parent)]));
                }
            }
            let actor=match &target {
                Target::Bone(i,_) | Target::Face(i,_) | Target::Accessory(i)=>*i,
                _=>unreachable!(),
            };
            rows.push(json!({"target":target,"label":d.display_target(&target),"changes":changes,
                "model":d.scene.actors[actor].model.label(d.english_names),
                "replace":target.has_key(&d.scene,d.frame)}));
        }
        Ok(json!({"frame":d.frame,"version":d.version.to_string(),"rows":rows}))
    }
    fn work(&mut self)->&mut crate::scene::Camera{
        let d=self.dm();
        d.follow.edit=false;
        d.restore_work_camera(None);
        d.orbit.as_mut().unwrap()
    }

    pub(super) fn act(&mut self,action:Action)->Result<Value>{
        self.act_from(action,None)
    }
    pub(super) fn act_from(&mut self,action:Action,basis:Option<u64>)->Result<Value>{
        if let Action::AccessLocation{pick}=action{return self.access_location(pick)}
        if let Action::Access{grant,confirmed,render,directory}=action{
            self.set_access(&grant,confirmed,render,directory)?;
            return Ok(self.snapshot())
        }
        use Action::*;
        #[cfg(windows)]
        if matches!(action,Environment){
            let adapter=self.gpu.as_ref().map(|r| json!({
                "name":r.adapter_name, "driver":r.driver_info(), "backend":format!("{:?}",r.backend)
            }));
            return Ok(json!({"adapter":adapter}))
        }
        if let Inspector{id,request}=action{return self.inspect(id,request)}
        if let Some(p)=&self.dialog{
            use super::dialog::Tool;
            use super::handles::Control;
            let allowed=matches!(&action,State|Viewport{..}|Wave{..}|Samples{..}|ReferenceTarget{..}|FocusOptions{..}|ParentOptions{..}|CancelRender|RenderMonitor{..}) ||
                match p.tool{
                    Tool::Quality=>matches!(&action,Quality{..}|Look{..}|Screen{..}|Edges|HighShadow|Shadows{..}),
                    Tool::Ground=>matches!(&action,Ground{..}),
                    Tool::Work=>matches!(&action,Grid|Follow{action:nav::Action::Playback}|Background{..}),
                    Tool::Background=>matches!(&action,Background{..}),
                    Tool::Paths=>matches!(&action,Choose{..}|Handles{command:Control::Trajectory{..}|Control::Contact{..}}),
                    Tool::Bone=>matches!(&action,Handles{command:Control::Values{..}}),
                    Tool::Camera=>matches!(&action,CameraValues{..}),
                };
            ensure!(allowed,if self.prefs.english(){"Close the settings dialog first."}else{"先に設定画面を閉じてください。"});
        }
        if let ReferenceTarget{window,owner}=action{
            if let Some(id)=owner.and_then(|key|key.parse().ok()){
                self.work_preview.drop_targets.insert(window,id);
            }else{
                self.work_preview.drop_targets.remove(&window);
            }
            return Ok(Value::Null)
        }
        if let PresetTrace{index,generation,actor,lane,duration,gain}=action{
            return self.preset_trace(index,generation,actor,lane,duration,gain)
        }
        if let Samples{target,left,right,width,axes,speed}=action{
            if target!=self.d().target{return Ok(Value::Null)}
            return super::keyframes::samples(self.d(),left,right,width,axes,speed)
        }
        if let ReadSavePending{token,id}=action{
            return Self::pending_changes(self.save_review_document(&token,&id)?)
        }
        if let SaveDecision{token,except,choices}=action{
            if let Err(error)=self.decide(token,except,choices){
                self.send_state();
                return Err(error)
            }
            if self.shutdown{return Ok(Value::Null)}
            self.display_current()?;
            return Ok(self.snapshot())
        }
        ensure!(self.decision.is_none()||matches!(action,State|Viewport{..}|Wave{..}),"保存の確認画面で操作を選択してください");
        if let Screen{item,at}=action{
            self.display_options(item,at)?;
            return Ok(self.snapshot())
        }
        if let Layout{change}=action{
            self.edit_layout(change)?;
            return Ok(self.snapshot())
        }
        if self.pmd.open()&&!matches!(action,Pmd{..}|State|Viewport{..}|Wave{..}){
            anyhow::bail!("PMDの編集を完了してください")
        }
        if let ParentOptions{index}=&action{return super::attachment::choices(self.d(),*index);}
        if let FocusOptions{index}=&action {
            let d=self.d();
            let m=&d.scene.actors.get(*index).context("モデルがありません")?.model;
            return Ok(json!(m.bones.iter().map(|b|(&b.name,m.bone_label(&b.name,d.english_names))).collect::<Vec<_>>()));
        }
        if let RenderTarget{settings}=action{return self.render_target(&settings)}
        if let ModelCard{token}=action{return self.model_card(token)}
        if matches!(action,ReadNotes){return Ok(self.d().studio_notes())}
        if matches!(action,ReadPending){return Self::pending_changes(self.d())}
        if matches!(action,ReadAssignment){return self.d().assignment_channels()}
        if let Batch{request}=&action && !request.apply{return request.run(self.dm())}
        if let Adjust{request}=&action && !request.apply{
            return request.open(self.dm())
        }
        // Changing diamonds on the same track doesn't affect the camera,
        // pose or gizmo. Ending a live preview/drag or changing the source
        // still needs the regular redraw, even on the same track.
        let stable_view=self.play.is_none() && self.residency.play.is_none() && self.shot.is_some()
            && self.owner==Some(self.d().mcp_id) && !self.recompose
            && !self.handles.is_dragging() && !self.d().control_row_active()
            && self.d().clip_state.preview.is_none() && !self.d().clip_state.shelf.open;
        let selection_only=stable_view && matches!(&action,
            Choose{target:super::keyframes::Row::Property(target),base:None,..} if target==&self.d().target);
        // Another bone/morph of the same actor only changes the selection.
        // A tracking camera, a layer switch or a pending edit can also move
        // the actual scene. In those cases use the regular draw path.
        let d=self.d();
        let local_track=|target:&Target|matches!(target,Target::Bone(i,_)|Target::Face(i,_) if *i==d.actor);
        let switch_track=stable_view && !self.expression && !self.starter
            && !d.has_drafts() && !d.fit_work_pending && !d.ground_preview_open()
            && d.follow.anchor.is_none() && d.finder_camera().is_none()
            && d.timeline.group.is_empty() && local_track(&d.target)
            && matches!(&action,Choose{target:super::keyframes::Row::Property(t),base:None,..}
                if t!=&d.target && local_track(t))
            && self.selection_source==Some(self.cursor_identity());
        // The pointer-up event confirms the last scrub position. Its snapshot
        // is still needed, but that same frame was already presented on drag.
        let same_frame=stable_view && !self.d().has_drafts() && matches!(&action,Seek{frame,..}
            if *frame==self.d().frame && self.last_frame==*frame as f32);
        // A single-window client may reuse its lane data only when it has
        // this exact snapshot. These actions leave the source, keys and
        // property track unchanged. A multi-row selection needs fresh lanes.
        let view_only=stable_view && matches!(&action,Expression{..})
            && self.selection_source==Some(self.cursor_identity());
        let reuse=basis.filter(|_| (selection_only||view_only||matches!(&action,Seek{preview:false,..}))
            && self.d().timeline.group.is_empty() && !self.d().control_row_active()
            && self.d().clip_state.preview.is_none() && !self.handles.is_dragging()
            && !self.d().has_drafts());
        let compact=reuse.filter(|_|selection_only && !self.expression && self.d().timeline.mode==crate::sheet::Mode::Graph
            && matches!(&action,Choose{frames:Some(_),axis,..} if axis.is_none_or(|a|a==self.d().axis)));
        if !matches!(action,Handles{..}|State|Wave{..}|Viewport{..}) {self.cancel_grab();}
        if matches!(action,CancelRender|RenderMonitor{..}|CompareRender){
            if let Some(task)=&self.exporting{
                match action{
                    CancelRender=>task.stop(),
                    RenderMonitor{visible}=>task.feed.set_visible(visible),
                    _=>{}
                }
            }
            if matches!(action,CompareRender){self.compare_output()?;}
            return Ok(self.snapshot())
        }
        if self.library.warning.is_some() && !matches!(action,Library{..}|State|Wave{..}|Viewport{..}) {
            anyhow::bail!("配置の確認が必要です。プリセットの画面で選択してください");
        }
        if let Composite{control}=action{
            return self.composite_control(control);
        }
        if let Quality{change}=action{
            self.quality_request(change)?;
            return Ok(self.snapshot())
        }
        if !matches!(action,Library{..}|State|Wave{..}|Viewport{..}|Monitor|FaceLight|Capture{..}|Outside|Margin{..}|Mask|Appearance{..}) {
            self.end_library_preview();
        }
        if self.d().is_sequence() && matches!(action,
            OpenModels|OpenAccessories|PickMotion{..}|Length{..}|ChangeModel|Expression{open:true,..}
            |Background{..}|Physics{..}|Bake{..}|Rig{..}|Follow{..}|EditCut{..}|PlaceCut{..}
            |RecordRow|RecordEvent{..}|Key{..}|Property{..}|SaveAsset{..}|Paste|Object{..}
            |LightPreset{..}|Look{..}|Shadows{..}|ShadowKey{..}|Mattes{..}|Ground{..}
            |Library{..}|Shelf{..}|Force{..}|CameraRig{..}|TargetCamera{..}|Gaze{..}|Parent{..}|Handles{..}){
            anyhow::bail!(if self.d().english_ui{"Open the source scene to use this command."}else{"シーケンスから元のシーンを開いてください。"});
        }
        if (self.d().is_sequence()||self.expression||self.composite.open(self.d())) && matches!(action,Wire{..}|Orbit{..}|Zoom{..}|Magnify{..}|Fit|View{..}|Perspective|Camera{..}|CameraValues{..}|BindView) {
            return Ok(Value::Null);
        }
        if !matches!(action,Time{command:super::time::Event::Mode{..}|super::time::Event::Columns{confirm:false,..}|super::time::Event::Paste{preview:true,..},..}|State|Wave{..}|Audio{..}|Viewport{..}|Loop|Rate{..}|Play|Appearance{..}|Mask|Outside|Margin{..}|Capture{..}){
            let stopped=self.play.is_none() && self.residency.play.is_none();
            self.play=None;
            self.review_source=None;
            self.residency.play=None;
            // A paused ruler seek synchronizes the new position in display_current.
            if !stopped || !matches!(action,Seek{..}){self.sync_audio();}
        }
        match action{
            CollectAssets{command,include}=>return self.collect_assets(command,include),
            State=>{
                self.connected=true;
                startup::mark("state");
                return Ok(self.snapshot())
            }
            RetryPreview=>self.retry_preview(),
            Sequence{command}=>{
                let review=matches!(command,super::sequence::Command::Review{..});
                self.sequence_edit(command)?;
                if review{return Ok(self.snapshot())}
            }
            Inspector{..}|Composite{..}|SaveDecision{..}|Access{..}|AccessLocation{..}|Quality{..}|Layout{..}|Screen{..}|Samples{..}|PresetTrace{..}=>unreachable!(),
            Pmd{command,revision}=>{
                if matches!(command,super::pmd::Command::Open){
                    ensure!(self.loading.is_empty()&&self.change.reading.is_none()&&self.change.pending.is_none(),"素材の読み込みが終わるまでお待ちください");
                }
                self.handle_pmd(command,revision)?;
                return Ok(self.snapshot())
            }
            Object{actor,command}=>self.object_command(actor,command)?,
            Parent{command,target,frame,version}=>super::attachment::change(self.dm(),command,target,frame,version)?,
            Gaze{actor,revision,setting}=>crate::gaze::change(self.dm(),actor,revision,setting)?,
            TargetCamera{index,revision,setting}=>crate::target_camera::set(self.dm(),index,revision,setting)?,
            CameraRig{index,revision,setting,rebase}=>crate::camera_rig::set(self.dm(),index,revision,setting,rebase)?,
            ParentOptions{..}|FocusOptions{..}=>unreachable!(),
            ReadNotes|ReadAssignment|ReadPending|ReadSavePending{..}=>unreachable!(),
            ReviewPending{frame,version,targets,record}=>{
                ensure!(!self.d().is_sequence()&&!self.expression&&!self.composite.open(self.d()),
                    if self.d().english_ui{"Open the scene’s key list to review pending changes."}else{"未登録の変更を確認するには、シーンの「キー一覧」に戻ってください。"});
                self.dm().review_pending(frame,&version,targets,record)?;
            }
            WriteNotes{actor,slot,value,previous}=>{
                ensure!(self.d().actor==actor||slot<2,"選択中のモデルが変わりました");
                self.dm().apply_studio_credit(slot,value,&previous)?;
            }
            Assign{actor,version,kind,name,to}=>{
                ensure!(self.d().actor==actor&&self.d().version.to_string()==version,"操作対象が変わりました。もう一度選択してください");
                self.dm().attach_track(kind,&name,&to)?;
            }
            OpenModels=>self.browse_models(None)?,
            ModelCard{..}=>unreachable!(),
            ModelChoice{token,index}=>{
                if let Some(i)=index{self.request_model_card(token,i)?;}
                else{self.browse_models(Some(token))?;}
            }
            AddModel{token,apply,solo}=>{
                self.finish_model(token,apply,solo)?;
                return Ok(self.snapshot())
            }
            OpenProjects|OpenAccessories=>{
                let projects=matches!(action,OpenProjects);
                let (kind,label,types)=if projects{("open","M3WE / PMM",["m3we","pmm"])}
                    else{("model","X / VAC",["x","vac"])};
                if let Some(paths)=self.picker(self.d(),kind).add_filter(label,&types).pick_files(){
                    if let Some(first)=paths.first(){self.picked(kind,first);}
                    self.queue_files(paths)?;
                }
            }
            ChangeModel=>self.change_model()?,
            ConfirmModel{token,apply,images}=>self.change_finish(token,apply,images)?,
            EnglishNames=>{
                self.prefs.english_names=!self.prefs.english_names;
                for d in &mut self.tabs{d.english_names=self.prefs.english_names;}
                self.prefs.save()?;
            }
            Bake{kind}=>self.calculate(kind,false)?,
            Force{version,command}=>self.dynamics(command,version)?,
            Handles{command}=>{
                ensure!(!self.expression,if self.d().english_ui{"Leave the expression editor to change the pose."}else{"ポーズを変更するには「表情編集」を閉じてください。"});
                if self.manipulate(command)?{return Ok(json!({"tick":self.tick()}));}
            }
            Batch{request}=>{
                ensure!(!self.expression,if self.d().english_ui{"Switch to the key list to edit multiple keys."}else{"キーをまとめて編集するには「キー一覧」に戻ってください。"});
                request.run(self.dm())?;
            }
            AllMorphs{actor,change}=>{
                let en=self.d().english_ui;
                ensure!(!self.expression&&!self.d().is_sequence()&&!self.composite.open(self.d()),
                    if en{"Open the scene’s key list to edit all morphs."}else{"表情をまとめて操作するには、シーンの「キー一覧」に戻ってください。"});
                let d=self.dm();
                ensure!(actor==d.actor&&d.scene.actors.get(actor).is_some_and(|a|a.accessory.is_empty()&&!a.model.morphs.is_empty()),
                    if en{"Select a model with morphs."}else{"モーフがあるモデルを選択してください。"});
                let empty_reset=d.with_pending_undo(|d|match change{
                    MorphAction::Reset=>Ok(d.preview_neutral()?==0),
                    MorphAction::Restore=>{
                        ensure!(d.reviewing_face_reset(),if en{"There is no morph reset to undo."}else{"取り消せる表情のリセットはありません。"});
                        d.revert_faces();
                        Ok(false)
                    }
                    MorphAction::Record=>{d.record_faces(None,true)?;Ok(false)}
                })?;
                if empty_reset{
                    self.messages.push(if en{"All morphs are already at zero."}else{"すべてのモーフの強さはすでに 0 です。"}.into());
                }
            }
            Adjust{request}=>{
                ensure!(!self.expression,"表情編集を閉じてから操作してください");
                request.open(self.dm())?;
                if request.selection(){
                    let result=self.save_asset("selection",None);
                    self.dm().timeline.close_selection_review();
                    result?;
                }
            }
            Correction{actor,version,kind,index,value}=>{
                use crate::corrections::Action as Edit;
                ensure!(!self.expression && self.d().actor==actor && self.d().version.to_string()==version,
                    "編集対象を選び直してください");
                let i=index.unwrap_or(usize::MAX);
                let act=match kind.as_str(){
                    "single"=>Edit::Capture(false),"range"=>Edit::Capture(true),
                    "toggle"=>Edit::Toggle(i),"remove"=>Edit::Remove(i),
                    "gain"=>{
                        let gain=self.d().scene.actors.get(actor).and_then(|a|a.motion.corrections.get(i))
                            .context("修正レイヤーが見つかりません")?.gain;
                        Edit::Gain(i,i16::from(value.context("補正の強さを指定してください")?)-i16::from(gain))
                    }
                    _=>anyhow::bail!("修正レイヤーの操作を選び直してください")
                };
                self.dm().edit_correction(act)?;
            }
            Time{command,revision}=>{
                ensure!(revision.is_none_or(|r|r==self.d().changed.to_string()),"作品が更新されました。操作する範囲を確認してください");
                if let Some(data)=self.timeline_command(command)?{return Ok(data)}
            }
            SaveAsset{kind,review}=>return self.run_asset_export(&kind,review),
            Capture{method}=>{self.capture_frame(method)?;return Ok(self.snapshot());}
            #[cfg(windows)]
            Environment=>unreachable!(),
            RenderTarget{..}=>unreachable!(),
            RenderFolder=>{self.pick_render_folder()?;return Ok(self.snapshot())}
            Render{settings,preview,index,target}=>{
                self.export_scene(settings,preview,index,target)?;
                return Ok(self.snapshot())
            }
            CancelRender|RenderMonitor{..}|CompareRender=>unreachable!(),
            OutputSize{width,height}=>self.dm().scene_size(width,height)?,
            Mattes{items,shadows,maps}=>{
                let mut set=std::collections::BTreeSet::new();
                ensure!(items.iter().all(|&(i,_)|i<self.d().scene.actors.len()&&set.insert(i)),"マットの対象を選び直してください");
                let shadows=shadows.unwrap_or_else(||self.d().output.shadow_mattes.clone());
                shadows.check(&self.d().scene)?;
                let maps=maps.unwrap_or_else(||self.d().output.maps.clone());
                maps.check()?;
                self.dm().assign_render_layers(items,shadows,maps);
            }
            Audio{command}=>self.control_audio(command)?,
            Background{command}=>self.control_background(command)?,
            Wave{left,span,width}=>{
                ensure!(left.is_finite()&&span.is_finite()&&span>0.,"表示する時間の幅を確認してください");
                let offset=self.d().output.offset;
                return Ok(json!(self.audio.player.waveform(left,span,offset,width).levels()));
            }
            ReferenceTarget{..}=>unreachable!(),
            Viewport{rect,scale,detached}=>{
                if detached!=self.viewer_detached(){return Ok(Value::Null)}
                ensure!(rect.valid(),"表示領域のサイズが不正です");
                let scale=scale.unwrap_or(1.).clamp(0.5,8.);
                ensure!(scale.is_finite(),"表示倍率を確認してください");
                if let Some(dialog)=&mut self.dialog{
                    dialog.remember_stage(rect,scale);
                    return Ok(Value::Null)
                }
                if self.rect==rect && self.handles.scale==scale && self.display.is_some(){return Ok(Value::Null);}
                if self.display.is_none(){startup::mark("viewport");}
                self.handles.scale=scale;
                self.rect=rect;
                let waiting=self.shot.is_none();
                self.display_current()?;
                if waiting && self.shot.is_some(){
                    self.try_deferred_play()?;
                    return Ok(self.snapshot())
                }
                return Ok(json!({"view":true,"tick":self.tick(),"gpu":self.gpu.as_ref().map(|g|&g.adapter_name)}));
            }
            New=>{
                let mut tab=Document::new_blank();
                tab.preview_hz=self.prefs.default_preview_hz;
                self.add(tab);
            }
            CancelOpen=>{self.loading.clear();self.models.clear();self.change.reading=None;}
            Motion{command}=>self.edit_motion(command)?,
            PickMotion{kind}=>{
                let dialog=self.picker(self.d(),"motion");
                let dialog=match kind {
                    MotionPicker::Motion=>dialog.add_filter("VMD",&["vmd"]),
                    MotionPicker::Pose=>dialog.add_filter("VPD",&["vpd"]),
                    MotionPicker::Voicevox=>{
                        self.pick_voicevox()?;
                        return Ok(self.snapshot())
                    }
                    MotionPicker::Score=>{
                        if let Some(path)=dialog.add_filter(crate::vsq::FORMATS,crate::vsq::EXTENSIONS).pick_file(){
                            self.picked("motion",&path);
                            self.queue_files(vec![path])?;
                        }
                        return Ok(self.snapshot())
                    },
                };
                let types=[&["vmd","vpd"][..],crate::vsq::EXTENSIONS].concat();
                if let Some(paths)=dialog.add_filter(&format!("VMD / VPD / {}",crate::vsq::FORMATS),&types).pick_files(){
                    if let Some(first)=paths.first(){self.picked("motion",first);}
                    self.queue_files(paths)?;
                }
            }
            Open=>{
                let types=[&["m3we","pmm","pmx","pmd","x","vac","vmd","vpd"][..],crate::vsq::EXTENSIONS].concat();
                if let Some(paths)=self.picker(self.d(),"open")
                    .add_filter(&format!("M3WE / MMD / {}",crate::vsq::FORMATS),&types)
                    .add_filter(crate::vsq::FORMATS,crate::vsq::EXTENSIONS)
                    .add_filter(if self.prefs.english(){"Audio, video and images"}else{"音声・動画・画像"},&["wav","mp3","ogg","flac","m4a","aac","mp4","avi","mov","m4v","mkv","wmv","png","bmp","jpg","jpeg","tga","dds","tiff","tif"]).pick_files(){
                    if let Some(first)=paths.first(){self.picked("open",first);}
                    self.queue_files(paths)?;
                }
            }
            Tab{id}=>{
                let next=self.tab_index(&id)?;
                if next!=self.index{self.leave_shelf();}
                self.index=next;
                self.refresh_audio();
            }
            Quit=>{
                let _=self.tx.send(Mail::Quit);
                return Ok(Value::Null)
            }
            Close{id}=>{
                let owner=self.tabs[self.tab_index(&id)?].mcp_id;
                self.prepare_save(closing::Goal::Close(owner))?;
            }
            Save{copy}=>self.prepare_save(closing::Goal::Save(self.index,copy))?,
            SaveAll=>self.prepare_save(closing::Goal::All)?,
            Recovery{command,id}=>self.recovery_action(&command,id)?,
            Preferences{settings}=>self.apply_preferences(settings)?,
            CoverFrame{clear}=>{
                let pin=(!clear).then(||self.d().current_cover());
                self.dm().set_cover_frame(pin);
            }
            Appearance{theme,language}=>{
                self.prefs.theme=theme.min(2);
                self.prefs.language=language;
                for d in &mut self.tabs{d.english_ui=self.prefs.english();}
                self.prefs.save()?;
            }
            Shortcuts{mmd}=>{
                self.prefs.mmd_keys=mmd;
                for tab in &mut self.tabs{tab.mmd_keys=mmd;}
                self.prefs.save()?;
            }
            ProjectFolders=>{self.prefs.project_folders=!self.prefs.project_folders;self.prefs.save()?;}
            Remember=>{let d=self.dm();d.timeline.saved_frame=d.frame;}
            Actor{index}=>{
                let d=self.dm();
                ensure!(index<d.scene.actors.len(),"モデルが見つかりません");
                d.follow.edit=false;
                d.choose_work_actor(index,None)?;
            }
            Library{command}=>self.library_command(command)?,
            Shelf{actor,at,version,current,command}=>self.scratch(actor,at,version,current,command)?,
            FaceLight=>{self.prefs.scene_face_light=!self.prefs.scene_face_light;self.prefs.save()?;}
            Expression{open,lens}=>{
                self.show_expression(open);
                if let Some(v)=lens{self.face_lens=v.min(2);}
            }
            MouthDefault{ease}=>{
                ensure!(ease.iter().all(|&n|n<=3),"補間を選び直してください");
                self.prefs.mouth_ease=ease;
                self.prefs.save()?;
            }
            Dialogue{actor,slot,revision,command}=>{
                ensure!(self.d().actor==actor&&self.d().changed.to_string()==revision,"対象が変わりました。選択中のセリフを確認してください");
                let defaults=self.prefs.mouth_ease;
                crate::lip::studio::edit(self.dm(),slot,command,defaults)?;
            }
            Listen{start,end}=>{
                ensure!(start<end,"再生するセリフを選んでください");
                self.start_preview(Some((start,end-1)))?;
                return Ok(json!({"tick":self.tick()}))
            }
            Pick{items,add}=>super::keyframes::pick(self.dm(),items,add)?,
            Clip{id,lane,command}=>{
                let message=super::keyframes::clip(self.dm(),id,lane,command)?;
                if !message.is_empty(){self.messages.push(message);}
            }
            Arm{target}=>self.dm().set_armed_row(target)?,
            RecordRow=>self.dm().studio_record()?,
            Choose{target:super::keyframes::Row::Event(lane),frames,..}=>{
                let d=self.dm();
                d.check_event_row(lane)?;
                d.timeline.clear_key_pick();
                d.sel.clear();
                d.finish_event_selection(Some(lane),[(lane,frames.unwrap_or_default())].into());
            }
            Choose{target:super::keyframes::Row::Property(target),axis,frames,base}=>{
                let d=self.dm();
                check_target(d,&target)?;
                if let Some(base)=base{d.edit_motion_source(&target,base)?;}
                if frames.is_some()||d.target!=target||d.control_row_active(){
                    d.timeline.clear_key_pick();
                    d.timeline.mode=crate::sheet::Mode::Graph;
                }
                if let Some(a)=axis{ensure!(a<target.labels().len(),"軸の番号が不正です");}
                if target!=d.target{d.choose_scene_row(target);}
                if let Some(a)=axis{d.axis=a;}
                if let Some(mut keys)=frames{
                    let all=d.keys().frames();
                    keys.retain(|f|all.binary_search(f).is_ok());
                    d.sel=keys;
                }
            }
            Seek{frame,preview}=>{
                startup::mark(if preview{"seek-preview"}else{"seek-commit"});
                if self.d().frame!=frame{self.dm().discard_pose();}
                self.dm().ruler_seek(frame);
                if preview{
                    if !same_frame{self.display_current()?;}
                    return Ok(json!({"tick":self.tick()}))
                }
            }
            Jump{forward}=>{self.dm().discard_pose();self.dm().jump(forward);}
            Range{start,end}=>{
                ensure!(start<=end&&end<=self.d().scene.end,"再生範囲が作品の長さを超えています");
                self.dm().set_range(start,end);
            }
            Length{end}=>self.dm().resize_scene(end)?,
            Loop=>{let d=self.dm();d.looped=!d.looped;d.mark_project_change();}
            Rate{hz,speed}=>{
                ensure!(crate::edit::valid_preview_rate(hz)&&(0.125..=4.).contains(&speed),"再生設定が不正です");
                if self.d().speed==speed && (self.play.is_some()||self.residency.play.is_some()){
                    // The presentation cadence can change without resetting
                    // the play range, physics history, audio or elapsed time.
                    self.dm().set_preview_hz(hz);
                    self.rate=Default::default();
                    if let Some(p)=self.play.as_mut(){
                        let now=Instant::now();
                        p.next=crate::edit::fixed_preview_rate(hz).map_or(now,|rate|{
                            let n=rate as f64;
                            let step=((now-p.epoch).as_secs_f64()*n).floor()+1.;
                            p.epoch+Duration::from_secs_f64(step/n)
                        });
                        p.next_ui=p.next;
                    }
                    return Ok(self.snapshot())
                }
                self.review_source=None;self.play=None;self.residency.play=None;
                let d=self.dm();
                if d.speed!=speed{d.speed=speed;d.mark_project_change();}
                d.set_preview_hz(hz);
            }
            Play=>{
                if self.play.is_none()&&self.residency.play.is_none(){
                    self.start_preview(None)?;
                    return Ok(json!({"tick":self.tick()}))
                }
                self.stop_preview()?;
                return Ok(self.snapshot())
            }
            AutoKey=>{
                let d=self.dm();
                if d.reviewing_face_reset()&&matches!(d.target,Target::Face(..))&&let Some(hint)=d.face_key_mode_hint(){
                    anyhow::bail!("{hint}");
                }
                d.draft.manual=!d.draft.manual;
            }
            RecordAll=>{let d=self.dm();d.validate_recording_drafts()?;d.record_pose();}
            Discard=>self.dm().discard_pose(),
            Property{target,axis,value}=>{
                let d=self.dm();
                ensure!(target==d.target && axis<target.labels().len()&&value.is_finite(),"選択中の項目を確認してください");
                d.modify_value(axis,value);
            }
            Key{axis,value:None,frame:None}=>{
                let d=self.dm();
                ensure!(axis<d.target.labels().len(),"チャンネルが見つかりません");
                d.axis=axis;
                d.record_active_track()?;
            }
            Key{axis,value,frame}=>{
                let d=self.dm();
                ensure!(axis<d.target.labels().len(),"軸の番号が不正です");
                let f=frame.unwrap_or(d.frame);
                ensure!(f<=1_000_000,"時刻が大きすぎます");
                let value=value.unwrap_or_else(||d.target.sample_values(&d.scene,f as f32)[axis]);
                ensure!(value.is_finite(),"数値を確認してください");
                d.axis=axis;
                d.key_at(f,value);
            }
            Copy|Cut=>{
                let clip=crate::sheet::Clipboard::studio_copy(self.dm())?;
                if matches!(action,Cut){self.dm().delete_keys()?;}
                self.clipboard=Some(clip);
            }
            Paste=>{
                let clip=self.clipboard.as_ref().context("先にキーをコピーしてください")?;
                let d=&mut self.tabs[self.index];
                clip.studio_paste(d,d.frame,crate::sheet::PasteKind::Normal,false,true)?;
            }
            Delete=>{self.dm().delete_keys()?;}
            Move{delta}=>super::keyframes::move_by(self.dm(),delta)?,
            GraphReference{kind}=>super::keyframes::reference(self.dm(),kind)?,
            ScaleGraph{axis,upper,by,target,keys,revision}=>{
                let d=self.dm();
                ensure!(d.target==target&&d.sel==keys&&revision==d.changed.to_string(),
                    if d.english_ui{"Selection changed. Select the keys again."}else{"選択が変わりました。キーを選び直してください"});
                d.scale_graph_values(axis,upper,by)?;
            }
            MoveGraph{axis,frame,delta,value,target,keys,revision}=>{
                let d=self.dm();
                ensure!(d.target==target&&d.sel==keys&&revision==d.changed.to_string(),
                    if d.english_ui{"Selection changed. Select the keys again."}else{"選択が変わりました。キーを選び直してください"});
                d.drag_graph_keys(axis,frame,delta,value)?;
            }
            Ease{change,axes}=>super::keyframes::ease(self.dm(),change,axes)?,
            SaveCurve{name,curve,expected}=>super::keyframes::save_curve(&mut self.prefs,name,curve,expected)?,
            Undo|Redo=>{
                let redo=matches!(action,Redo);
                self.composite.draft=None;
                let count=self.d().scene.actors.len();
                let toon=self.d().output.toon_folder().clone();
                if !self.dm().step_pending_pose(redo){self.dm().history(redo);}
                if self.d().scene.actors.len()!=count||self.d().output.toon_folder()!=&toon{self.invalidate_preview(self.d().mcp_id,false);}
                self.refresh_audio();
            }
            Camera{output}=>{
                let d=self.dm();
                d.follow.edit=false;
                if output{d.select_output_camera();}else{
                    d.restore_work_camera(None);
                    d.restore_work_selection();
                }
            }
            DisplayFrame{actor,index,select}=>{
                ensure!(!self.expression,"表情編集中は表示枠を変更できません");
                let d=self.dm();
                ensure!(d.actor==actor,"操作するモデルを選び直してください");
                if select {
                    ensure!(index>0&&index==d.group,"表示枠を選び直してください");
                    d.pick_display_bones()?;
                    if d.orbit.is_none(){d.restore_work_camera(None);}
                    self.handles.bones=true;
                } else {
                    d.show_display_group(index)?;
                }
            }
            CameraValues{camera,frame,revision,values,perspective}=>{
                let d=self.dm();
                ensure!(d.target==Target::Camera && d.scene.rig.camera==camera && d.frame==frame && d.changed.to_string()==revision,
                    if d.english_ui{"The selection, frame or project has changed. Reopen the camera values."}else{"選択中のカメラ、現在のフレーム、または作品の内容が変わりました。カメラの数値入力を開き直してください。"});
                d.apply_camera_fields(values,perspective)?;
            }
            LightPreset{light,preset}=>{
                let d=self.dm();
                ensure!(d.target==Target::Light && light==d.scene.rig.light &&
                    (preset==crate::studio::LightPreset::Reset || d.scene.rig.kind()==crate::rig::Kind::Directional),
                    if d.english_ui{"Select the light again."}else{"ライトを選び直してください"});
                d.key_light_preset(preset);
            }
            BindView=>{
                let d=self.dm();
                ensure!(!d.using_output(false),"構図を登録するには操作ビューに切り替えてください");
                let view=d.capture_camera();
                d.commit_camera(view,6);
            }
            Follow{action}=>self.update_follow(action)?,
            Rig{action}=>{
                let d=self.dm();
                d.rig_action(action)?;
                if matches!(action, crate::rig::Action::Cut|crate::rig::Action::Base|crate::rig::Action::RemoveCut){
                    d.follow.finder=None;
                }
            }
            PlaceCut{at,source,frames}=>{
                let d=self.dm();
                ensure!(at<=d.scene.end && source<d.scene.rig.cameras.len() && frames<=1_000_000,"切り替えるカメラと位置を確認してください");
                let before=d.scene.rig.cuts.get(&at).map(|&camera|(at,camera));
                d.edit_shot(before,Some((at,source)),Some(frames));
                d.select_output_camera();
                self.starter=false;
            }
            EditCut{from,to,frames,source}=>{
                let d=self.dm();
                let camera=*d.scene.rig.cuts.get(&from).context("切り替え位置を選び直してください")?;
                ensure!(frames.is_none_or(|n|n<=1_000_000) && source.is_none_or(|i|i<d.scene.rig.cameras.len()),
                    "カメラとディゾルブの長さを確認してください");
                if let Some(to)=to{
                    ensure!(to<=d.scene.end,if d.english_ui{"Choose a camera switch within the scene."}else{"シーンの最終フレームまでの範囲で切り替え位置を指定してください。"});
                    ensure!(from==to||!d.scene.rig.cuts.contains_key(&to),if d.english_ui{"There is already a camera switch here. Choose another frame."}else{"このフレームにはすでにカメラの切り替えがあります。別のフレームを指定してください。"});
                }
                d.edit_shot(Some((from,camera)),to.map(|n|(n,source.unwrap_or(camera))),frames);
            }
            Margin{value}=>{
                self.prefs.overscan=value!=crate::ui::output_tools::Margin::Fit;
                if self.prefs.overscan{self.prefs.margin=value;}
                self.prefs.save()?;
            }
            Wire{mode}=>{
                use crate::render::WireMode;
                let wire=match mode{
                    0=>WireMode::Off,1=>WireMode::Overlay,2=>WireMode::Lines,
                    _=>anyhow::bail!("モデルの表示方法を選び直してください"),
                };
                if mode>0{
                    ensure!(!self.d().scene.actors.is_empty(),"先にモデルを開いてください");
                    if self.d().using_output(false){
                        self.work();
                        self.dm().restore_work_selection();
                    }
                }
                self.dm().wireframe=wire;
            }
            Ground{settings,apply}=>self.dm().ground_panel(settings,apply)?,
            Look{look}=>self.dm().set_look(look),
            HighShadow=>self.dm().toggle_shadow_resolution(),
            Edges=>self.dm().toggle_edges(),
            Outside|Mask=>{
                if matches!(action,Outside){self.prefs.overscan=!self.prefs.overscan;}
                else{self.prefs.hide_outside=!self.prefs.hide_outside;}
                self.prefs.save()?;
            }
            Grid|Monitor=>{
                if matches!(action,Grid){self.prefs.grid=Some(!self.prefs.grid.unwrap_or(self.d().pmm_view.axes));}
                else{self.prefs.monitor=!self.prefs.monitor;}
                self.prefs.save()?;
            }
            Fit=>{self.work();self.dm().fit_work_pending=true;}
            View{side}=>{
                ensure!(side<6,"視点が不正です");
                self.work().rotation=nav::work_rotation(side);
            }
            Perspective=>{let w=self.work();w.perspective=!w.perspective;}
            Orbit{dx,dy,middle,shift,ctrl}=>{
                let switched=self.d().using_output(false);
                let (mode,gain)=nav::view_drag(middle,shift,ctrl);
                nav::drag_work_view(self.work(),mode,glam::Vec2::new(dx,dy)*gain);
                self.display_current()?;
                if switched{return Ok(self.snapshot())}
                return Ok(json!({"tick":self.tick()}));
            }
            ScrollMode{mode,trackpad}=>{
                let mut next=self.prefs.clone();
                next.scroll_mode=mode;
                if let Some(options)=trackpad {next.trackpad=options.bounded();}
                next.save()?;
                self.prefs=next;
            }
            Magnify{ratio}=>{
                ensure!(ratio.is_finite() && ratio>0.,"拡大率が不正です");
                let switched=self.d().using_output(false);
                nav::magnify_work_view(self.work(),ratio);
                self.display_current()?;
                if switched{return Ok(self.snapshot())}
                return Ok(json!({"tick":self.tick()}));
            }
            Zoom{change}=>{nav::wheel_work_view(self.work(),change.clamp(-120.,120.));}
            RecordEvent{target}=>self.dm().record_event_row(target)?,
            ShadowKey{mode,range}=>{
                ensure!(mode.is_none_or(|m|m<=2) && range.is_none_or(|r|(0.0..=10000.0).contains(&r)),
                    "セルフ影の種類と範囲を確認してください");
                let d=self.dm();
                d.timeline.clear_key_pick();
                d.sel.clear();
                d.finish_event_selection(Some(crate::sheet::control::Lane::Shadow),Default::default());
                d.register_shadow(mode,range);
            }
            Shadows{style}=>{
                ensure!(style!=crate::render::Shadows::Dxr || self.gpu.as_ref().is_some_and(|g|g.supports_dxr()),
                    "レイトレーシングの影には DirectX 12 と DXR 1.1 対応のGPUが必要です");
                self.dm().set_shadow_mode(style)
            },
            Physics{mode,modern}=>{
                self.dm().edit_physics(|p|{p.mode=mode;p.modern=modern;});
            }
        }
        if self.d().dirty(){self.starter=false;}
        if switch_track && let Some((view,poses))=self.shot.as_ref().and_then(|p|p.pick_data(self.d())){
            let d=&self.tabs[self.index];
            if !d.using_output(false){
                self.recompose|=self.handles.update(&self.window,d,view,poses,self.rect,true);
            }
            if let Some(serial)=basis{return Ok(self.track_snapshot(serial))}
        }else if !selection_only && !same_frame{self.display_current()?;}
        if let Some(serial)=compact{return Ok(self.selected_keys(serial))}
        Ok(self.snapshot_from(reuse))
    }
}
