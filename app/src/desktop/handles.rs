//! The preview stays on the GPU. Only screen-space handles cross the webview boundary.
//! A gesture owns the original channels and produces a single history entry.
use super::*;
use crate::{pose_clipboard, rig::Kind, scene::{self,Pose,Camera}, studio::Adjust, ui::{
    bone_pick::{self,Hierarchy}, bone_sets, rotation_ring::{Ring,Turn,STEPS},
    view_tools::{Handle,project,bone_axes,bone_basis,rig_geometry},
}};
use glam::{Vec2,Vec3,Quat};
use std::collections::BTreeSet;

#[derive(Deserialize)]
pub(super) struct PoseGuard {
    version:String, frame:u32, actor:usize, names:Vec<String>, manual:bool,
}

#[derive(Deserialize)]
#[serde(tag="cmd",rename_all="camelCase")]
pub(super) enum Control {
    Tool{bones:Option<bool>,controls:Option<bool>,translate:Option<bool>,global:Option<bool>},
    Trajectory{radius:u32,ghost:u32,tip:bool,numbers:bool},
    PathKey{stamp:u32,frame:u32,delta:[f32;2]},
    Contact{method:String},
    Grab{key:u32,axis:usize,x:f32,y:f32,stamp:u32},
    Slide{key:u32,x:f32,y:f32,slow:bool,end:bool},
    Abort{key:u32}, Frame, Focus{light:bool},
    Pick{actor:usize,names:Vec<String>,extend:bool,toggle:bool},
    Select{mode:String}, Copy, Paste{mirror:bool}, Reveal, Record, Finish{record:bool},
    Reset{mask:u8}, Values{values:[Option<f32>;6],guard:Option<PoseGuard>},
    Set{method:String,index:Option<usize>,name:Option<String>,mode:Option<i32>},
}
#[derive(Default)]
pub(super) struct Handles {
    pub(super) body_mode:u8, pub(super) show_links:bool,
    pub(super) paths:crate::motion_path::Paths, path_camera:Option<(Camera,f32)>,
    pub(super) scale:f32, stamp:u32, pub(super) bones:bool, controls:bool, pub(super) translate:bool, global:bool,
    origin:Option<(Vec3,Vec3)>, local:[Vec3;6], rotations:Vec<Vec<Quat>>,
    arrows:Vec<Handle>, rings:Vec<Ring>, turn:Option<(u32,Adjust)>,
    clipboard:Option<pose_clipboard::Clipboard>,
}

impl Handles {
    pub(super) fn initial()->Self { Self{bones:true,..Self::default()} }

    fn picking(&self,d:&Document)->bool {
        self.bones && matches!(d.target,Target::Bone(i,_) if i==d.actor)
    }

    pub(super) fn is_dragging(&self)->bool{self.turn.is_some()}
    pub(super) fn snapshot(&self,d:&Document)->Value{
        json!({"bones":self.picking(d),"controls":self.controls,"translate":self.translate,"global":self.global,"paste":self.clipboard.is_some(),
            "path":{"radius":self.paths.radius,"tip":self.paths.tip,"numbers":self.paths.numbers,"ghost":self.paths.ghost,
                "contact":self.paths.check_info(d),"info":self.paths.description(d,false,false)},
            "picked":d.pose_selection(),"sets":d.bone_set_rows(),
            "drafts":d.draft.changes.keys().filter(|(i,_)|*i==d.actor).count()})
    }
    fn invalidate(&mut self){
        self.origin=None;
        self.arrows.clear();self.rings.clear();
        self.stamp=self.stamp.wrapping_add(1);
    }
    pub(super) fn update(&mut self, window:&WebviewWindow, d:&Document, view:Camera, poses:&[Pose], r:Rect, active:bool)->bool {
        self.invalidate();
        if !active {
            if self.path_camera.take().is_some(){let _=window.emit("handles",Value::Null);}
            return false;
        }
        let size=Vec2::new(r.w as f32,r.h as f32)/self.scale.clamp(0.5,8.);
        let at=|v|project(view,v,size.x,size.y).filter(|p|p.is_finite());
        let in_view=|p:Vec2|p.min_element()>=-54. && (size-p).min_element()>=-54.;
        let unit=|n:usize|[Vec3::X,Vec3::Y,Vec3::Z][n%3];
        let f=d.frame as f32;
        let mut lines=vec![];
        let mut joints=vec![];
        let actor=d.actor;
        let shown=bone_pick::visible(d,actor);
        let picking=self.picking(d) && shown;
        if picking && let Some(pose)=poses.get(actor) {
            let model=&d.scene.actors[actor].model;
            let picked=d.picked_bones();
            for (i,b) in model.bones.iter().enumerate() {
                // An explicit selection from the tree or a selection set must stay visible.
                let selected=picked.contains(&b.name);
                if self.controls && b.auxiliary && !selected {continue}
                let Some(p)=pose.joints.get(i).and_then(|p|at(*p)).filter(|p|in_view(*p)) else{continue};
                let tip=bone_pick::display_tip(pose,i,b.display_tail).and_then(at).map(|p|p.to_array());
                let role=if b.ik.is_some(){2}else if b.movable{1}else if b.ik_link{3}else{0};
                joints.push((p.to_array(),&b.name,b.label(d.english_names),role,selected,tip,b.auxiliary));
            }
        }
        self.local=[Vec3::ZERO;6];
        let mut enabled=[true;6];
        let mut basis=[Vec3::ZERO;6];
        let mut lens=None;
        match &d.target {
            Target::Bone(i,n) if shown && *i==actor=>{
                if let Some(j)=d.scene.actors[*i].model.bones.iter().position(|b|b.name==*n)
                    && let Some(&p)=poses.get(*i).and_then(|pose|pose.joints.get(j)){
                    self.origin=Some((p,p));
                    // In selection mode even a bone at the centre of a ring must be pickable.
                    if !picking {
                        self.rotations.resize_with(poses.len(),Vec::new);
                        for (a,b) in self.rotations.iter_mut().zip(poses){a.clone_from(&b.orientations)}
                        let axes=bone_axes(d);
                        for k in 0..6{
                            enabled[k]=axes.enabled(k);
                            if let Some((local,world))=bone_basis(d,&self.rotations,self.global,k,*i,j){
                                self.local[k]=local;basis[k]=world;
                            }
                        }
                    }
                }
            }
            Target::Camera=>{
                let mount=crate::parenting::mount(&d.scene,f,|i,j|Some(scene::Joint{p:*poses.get(i)?.joints.get(j)?,q:*poses.get(i)?.orientations.get(j)?}));
                let here=scene::local_view(&d.scene,f);
                let c=crate::parenting::transform(here,mount);
                self.origin=Some((c.target+scene::rotate(-c.rotation)*Vec3::Z*c.distance,c.target));
                for k in 0..6{
                    self.local[k]=if self.global{mount.q.conjugate()*unit(k)}else{scene::rotate(here.rotation)*unit(k)};
                    basis[k]=mount.q*self.local[k];
                }
                lens=Some(c);
            }
            Target::Light=>{
                let v=d.scene.light_at(d.scene.rig.light,f).direction;
                let focus=Vec3::Y*10.;
                self.origin=match d.scene.rig.kind(){
                    Kind::Ambient=>None, Kind::Point=>Some((v,focus)), Kind::Directional=>Some((focus-v*8.,focus))
                };
                for k in 0..3 {basis[k]=unit(k);}
            }
            Target::Accessory(i) if !d.hidden_in_work_view(*i)=>{
                if let Some((p,q,_))=poses.get(*i).and_then(|pose|pose.x_transform){
                    self.origin=Some((p,p));
                    for k in 0..6{basis[k]=if self.global{unit(k)}else{q*unit(k)};}
                }
            }
            _=>{}
        }
        let directional=d.target==Target::Light && d.scene.rig.kind()==Kind::Directional;
        if let Some((origin,_))=self.origin && matches!(d.target,Target::Camera|Target::Light){
            rig_geometry(origin,lens,directional,|a,b,c|{
                if let (Some(a),Some(b))=(at(a),at(b)){
                    lines.push((a.to_array(),b.to_array(),if c==0xffba56ff{1}else{2}));
                }
            });
        }
        let pivot=self.origin.and_then(|(p,_)|at(p)).filter(|p|in_view(*p));
        if let Some(p)=pivot && !picking {
            let view_dir=scene::rotate(-view.rotation);
            let is_move=if let Some((_,a))=&self.turn{a.axis<3}
                else{self.translate||d.target==Target::Light};
            for k in 0..6 {
                if (k<3)!=is_move || !enabled[k] {continue}
                let Some(world)=basis[k].try_normalize() else{continue};
                if k<3{
                    if let Some(mut h)=Handle::new(k,view,self.origin.unwrap().0,world,size){
                        if directional{h.gain/= -8.;}
                        self.arrows.push(h);
                    }
                }else{
                    self.rings.push(Ring::new(k,p,world,view_dir*Vec3::X,view_dir*Vec3::Y,view_dir*Vec3::Z));
                }
            }
            Handle::separate(&mut self.arrows);
        }
        let mut axes:Vec<_>=self.arrows.iter().map(|h|(h.axis,vec![h.a.to_array(),(h.a+h.dir*54.).to_array()])).collect();
        axes.extend(self.rings.iter().map(|r|(r.axis,(0..=STEPS).map(|i|r.point(i).to_array()).collect())));
        self.path_camera=Some((view,size.y));
        let (path,pending)=self.paths.view_lines(d,view,size,self.turn.is_some());
        let _=window.emit("handles",json!({"path":path,"tab":d.mcp_id.to_string(),"target":d.target,"stamp":self.stamp,
            "size":size.to_array(),"joints":joints,"lines":lines,"axes":axes,"ready":self.origin.is_some(),
            "bodies":super::forces::guide_paths(d,view,poses,size,self.body_mode,self.show_links),
            "position":pivot.map(|p|p.to_array()),"frame":d.frame,"actor":actor,
            "movement":self.turn.as_ref().map(|(_,a)|(a.axis,a.turn.map_or_else(||a.axis_drag.map_or(0.,|(_,total)|total*a.amount),|t|t.degrees)))}));
        pending
    }

    fn begin(&mut self, d:&mut Document, key:u32, axis:usize, start:Vec2, stamp:u32)->Result<()>{
        ensure!(stamp==self.stamp && start.is_finite() && axis<6 && self.origin.is_some(),"操作する軸を選び直してください");
        let (turn,screen,amount)=if axis>=3{
            let ring=self.rings.iter().find(|r|r.axis==axis).context("回転軸を選んでください")?;
            (Some(Turn::pick(&[*ring],start).context("回転軸の線上をドラッグしてください")?),Vec2::ZERO,1.)
        }else{
            let h=self.arrows.iter().find(|h|h.axis==axis).context("移動軸を選んでください")?;
            (None,h.dir,h.gain)
        };
        let bones=crate::pose_edit::BoneChannels::capture(d,axis,|j|{
            let model=&d.scene.actors[d.actor].model;
            let bone=model.bones.get(j)?;
            if axis<3&&!bone.movable{return None}
            let local=bone_basis(d,&self.rotations,self.global,axis,d.actor,j)?.0.try_normalize()?;
            Some((local,!model.pmx&&bone.axis.is_some()))
        });
        ensure!(!matches!(d.target,Target::Bone(..)) || bones.is_some(),"このボーンは指定した方向に動かせません");
        d.focus_property_axis(axis);
        let before=d.snapshot();
        let saved=match d.target{
            Target::Bone(..)=>crate::track::Keys::Bone(Vec::new()),
            Target::Accessory(i)=>crate::track::Keys::Accessory(vec![d.accessory_sample(i)]),
            _=>d.property_keys()
        };
        self.turn=Some((key,Adjust{turn,axis_drag:turn.is_none().then_some((start,0.)),bones,
            fixed_gain:false,at_origin:false,prior:d.prior_draft(),axis,start,screen,before,saved,amount,
            direction:self.local[axis],changed:false}));
        Ok(())
    }
    fn slide(&mut self,d:&mut Document,key:u32,p:Vec2,slow:bool,end:bool)->Result<()>{
        let Some((id,a))=&mut self.turn else{return Ok(())};
        if *id!=key{return Ok(())}
        ensure!(p.is_finite(),"ドラッグ位置を確認してください");
        if a.changed||a.start.distance_squared(p)>=4.{
            let delta=if let Some(t)=&mut a.turn{t.advance(p,slow)}else{
                let (last,total)=a.axis_drag.as_mut().unwrap();
                *total+=(p-*last).dot(a.screen)*if slow{0.1}else{1.};
                *last=p;
                *total*a.amount
            };
            if delta.is_finite(){a.preview(d,delta);}
        }
        if end{self.turn.take().unwrap().1.finish(d,false)}
        Ok(())
    }
    pub(super) fn cancel(&mut self,d:&mut Document){
        if let Some((_,a))=self.turn.take(){a.finish(d,true);}
    }
}

impl Editor {
    pub(super) fn cancel_grab(&mut self){ self.handles.cancel(&mut self.tabs[self.index]); }
    pub(super) fn manipulate(&mut self, command:Control)->Result<bool>{
        use Control::*;
        use bone_sets::Action as SetOp;
        if !matches!(command,Slide{..}|Abort{..}){self.cancel_grab();}
        let d=&mut self.tabs[self.index];
        let h=&mut self.handles;
        match command{
            Trajectory{radius,ghost,tip,numbers}=>h.paths.configure(radius,ghost,tip,numbers),
            PathKey{stamp,frame,delta}=>{
                ensure!(stamp==h.stamp&&!d.using_output(false),"軌跡のキーを選び直してください");
                let (camera,height)=h.path_camera.context("操作ビューで選択してください")?;
                h.paths.apply_point(d,camera,height,frame,Vec2::from_array(delta))?;
            }
            Contact{method}=>match method.as_str(){
                "measure"=>{
                    let tx=self.tx.clone();
                    h.paths.start_check(d,move||{let _=tx.send(Mail::FootChecked);})?;
                }
                "apply"=>h.paths.correct_checked(d)?,
                "cancel"=>h.paths.stop_check(),
                _=>anyhow::bail!("足IKの操作を選択してください")
            },
            Grab{key,axis,x,y,stamp}=>{
                ensure!(!self.expression&&!d.using_output(false),"操作ビューに切り替えてください");
                h.begin(d,key,axis,Vec2::new(x,y),stamp)?;
                return Ok(true)
            }
            Slide{key,x,y,slow,end}=>{
                h.slide(d,key,Vec2::new(x,y),slow,end)?;
                if !end{self.display_current()?;return Ok(true)}
            }
            Abort{key}=>{
                if h.turn.as_ref().is_some_and(|(id,_)|key==*id){h.cancel(d);}
            }
            Tool{bones,controls,translate,global}=>{
                if let Some(v)=controls {
                    if v {bone_pick::restrict_to_controls(d)?;}
                    h.controls=v;
                }
                if let Some(v)=bones {
                    if v {
                        ensure!(!self.expression && bone_pick::visible(d,d.actor),"操作するモデルを表示してください");
                        d.follow.edit=false;
                        if d.orbit.is_none(){d.restore_work_camera(None);}
                        if !matches!(d.target,Target::Bone(..)){
                            d.restore_work_selection();
                            if !matches!(d.target,Target::Bone(..)){
                                let target=Document::actor_target(&d.scene,d.actor);
                                d.choose_scene_row(target);
                            }
                        }
                    }
                    h.bones=v;
                }
                if let Some(v)=translate{
                    h.translate=v;
                    if matches!(d.target,Target::Bone(..)){h.bones=false;}
                }
                if let Some(v)=global{h.global=v;d.follow.camera_global=v;}
            }
            Focus{light}=>{
                d.choose_scene_row(if light{Target::Light}else{Target::Camera});
                d.follow.edit=false;
                d.restore_work_camera(None);
                let f=d.frame as f32;
                let (p,focus)=if light{
                    let v=d.scene.light_at(d.scene.rig.light,f).direction;
                    let focus=Vec3::Y*10.;
                    (match d.scene.rig.kind(){Kind::Ambient=>anyhow::bail!("環境光の色はプロパティで調整します"),Kind::Point=>v,Kind::Directional=>focus-v*8.},focus)
                }else{
                    let poses=d.evaluated(f,false);
                    let c=d.camera_projection(&poses,f,d.scene.rig.camera);
                    (c.target+scene::rotate(-c.rotation)*Vec3::Z*c.distance,c.target)
                };
                aim(d,p,focus);
            }
            Frame=>{
                let (p,q)=h.origin.context("操作対象を選択してください")?;
                aim(d,p,q);
            }
            Pick{actor,names,extend,toggle}=>{
                ensure!(actor==d.actor&&bone_pick::visible(d,actor),"操作するモデルを選び直してください");
                let model=&d.scene.actors[actor].model;
                let valid:BTreeSet<_>=model.bones.iter().map(|b|&b.name).collect();
                ensure!(names.iter().all(|n|valid.contains(n)),"選択したボーンはこのモデルにありません");
                let mut selected=if extend||toggle{d.picked_bones()}else{BTreeSet::new()};
                let mut focus=None;
                for name in names{
                    if toggle&&selected.remove(&name){continue}
                    focus=Some(name.clone());
                    selected.insert(name);
                }
                if let Some(name)=focus{d.choose_scene_row(Target::Bone(actor,name));}
                d.apply_rows(selected);
            }
            Select{mode}=>{
                match mode.as_str(){
                    "clear"=>{d.timeline.selected_rows.clear();}
                    "all"|"controls"=>{
                        let a=d.scene.actors.get(d.actor).filter(|a|a.accessory.is_empty()).context("モデルを選択してください")?;
                        let controls=mode=="controls";
                        let names:BTreeSet<_>=a.model.bones.iter().filter(|b|!controls||!b.auxiliary).map(|b|b.name.clone()).collect();
                        ensure!(!names.is_empty(),if d.english_ui{"No bones are available for this selection."}else{"選択できるボーンがありません。"});
                        h.controls=controls;
                        h.bones=true;
                        d.apply_rows(names);
                    }
                    "draft"=>{d.edit_bone_set(SetOp::Draft)?;}
                    _=>{
                        let op=match mode.as_str(){
                            "parent"=>Hierarchy::Parent, "children"=>Hierarchy::Children,"branch"=>Hierarchy::Branch,
                            "opposite"=>Hierarchy::Opposite,"both"=>Hierarchy::Both,
                            _=>anyhow::bail!("選択方法が不明です")
                        };
                        let report=bone_pick::apply_branch(d,op)?.details(d.english_ui);
                        if !report.is_empty(){self.messages.push(report);}
                    }
                }
            }
            Copy=>h.clipboard=Some(pose_clipboard::Clipboard::capture(d)?),
            Paste{mirror}=>{
                let pose=h.clipboard.as_ref().context("先にポーズをコピーしてください")?.resolve(d,mirror)?;
                pose_clipboard::apply(d,pose);
            }
            Reveal=>d.show_selected_bone_keys()?,
            Record=>{d.record_selected_bones()?;}
            Finish{record}=>{d.finish_bone_drafts(record)?;}
            Reset{mask}=>{d.edit_bone_set(SetOp::Zero(mask))?;}
            Values{values,guard}=>{
                if let Some(g)=guard{
                    ensure!(d.version.to_string()==g.version&&d.actor==g.actor&&d.frame==g.frame
                        &&d.draft.manual==g.manual&&d.pose_selection()==g.names,
                        if d.english_ui{"The selection or frame changed. Reopen the bone values."}
                        else{"選択範囲または現在のフレームが変わりました。ボーンの数値入力を開き直してください。"});
                }
                ensure!(values.iter().flatten().all(|v|v.is_finite()&&v.abs()<=1e6),"移動量と角度を確認してください");
                let names=d.pose_selection().into_iter().collect::<BTreeSet<_>>();
                ensure!(!names.is_empty(),"ボーンを選択してください");
                d.apply_bone_values(&names,values);
            }
            Set{method,index,name,mode}=>{
                let i=||index.context("ボーンの選択セットを選んでください");
                if let Some(name)=name{d.begin_set_name();d.sets.name=name;}
                let action=match method.as_str(){
                    "create"=>SetOp::New, "remove"=>SetOp::Remove(i()?), "rename"=>SetOp::Rename(i()?),
                    "add"|"subtract"=>SetOp::Update(i()?,method=="add"),"use"=>SetOp::Use(i()?,mode.unwrap_or_default()),
                    "undo"=>SetOp::UndoEdit,
                    _=>anyhow::bail!("選択セットの操作が不明です")
                };
                d.edit_bone_set(action)?;
                if method!="use"{d.mark_project_change();}
            }
        }
        Ok(false)
    }
}
fn aim(d:&mut Document,origin:Vec3,focus:Vec3) {
    if let Some(work)=&mut d.orbit{
        work.target=(origin+focus)*0.5;
        if origin!=focus {
            work.rotation=Vec3::new(-0.31,1.05,0.);
            work.fov=35.;
            work.distance=-(origin.distance(focus)*1.7+22.);
        }else{
            work.distance=-work.distance.abs().clamp(6.,18.);
        }
        d.fit_work_pending=false;
    }
}
