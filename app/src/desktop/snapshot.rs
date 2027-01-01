use super::*;
use serde::Serialize;

#[derive(Serialize)]
struct Lane {
    target:Target,
    name:String,
    kind:&'static str,
    frames:Vec<u32>,
    bands:Vec<Value>,
    selected:Vec<u32>,
    group:u8,
}
fn lane(d:&Document,target:Target,group:u8) -> Lane {
    let kind=match target {
        Target::Camera=>"camera", Target::Light=>"light", Target::Wind=>"wind",
        Target::Bone(..)=>"bone",Target::Face(..)=>"morph",Target::Accessory(_)=>"accessory"
    };
    let name=d.display_target(&target);
    let frames=target.frames_in(&d.scene,0,d.scene.end).1;
    let selected=if d.timeline.mode==crate::sheet::Mode::Overview&&!d.timeline.group.is_empty(){
        d.timeline.group.get(&target).map(|s|s.iter().copied().collect()).unwrap_or_default()
    }else if target==d.target{d.sel.iter().copied().collect()}else{vec![]};
    let bands=d.clip_bands(&target).into_iter().map(|band|json!({
        "lo":band.lo,"hi":band.hi,"base":band.base,"front":band.front,"editingBase":band.editing_base
    })).collect();
    Lane{target,name,kind,frames,group,bands,selected}
}

fn frame_groups(d:&Document)->Value{
    use crate::model::DisplayMember;
    let Some(actor)=d.scene.actors.get(d.actor).filter(|a|a.accessory.is_empty())
        else{return json!({"index":0,"labels":[],"rows":[]})};
    let m=&actor.model;
    let labels=(0..m.display_group_count()).map(|i|
        m.display_group(i).map(|g|g.label(d.english_names)).unwrap_or("")
    ).collect::<Vec<_>>();
    let active=d.group.checked_sub(1).and_then(|i|m.display_group(i));
    // First three lanes are for camera, light and wind. PMX display frames
    // can interleave bones with morphs, so preserve the model's sequence.
    let rows=active.into_iter().flat_map(|g|g.ordered_members()).filter_map(|item|match item{
        DisplayMember::Bone(n) if n<m.bones.len()=>Some(n+3),
        DisplayMember::Face(n) if n<m.morphs.len()=>Some(n+3+m.bones.len()),
        _=>None,
    }).collect::<Vec<_>>();
    json!({"index":if active.is_some(){d.group}else{0},"labels":labels,"rows":rows})
}

fn lanes(d:&Document)->Vec<Lane>{
    let mut rows=vec![lane(d,Target::Camera,0),lane(d,Target::Light,0),lane(d,Target::Wind,0)];
    let i=d.actor;
    if let Some(actor)=d.scene.actors.get(i){
        let m=&actor.model;
        if actor.accessory.is_empty(){
            rows.extend(m.bones.iter().map(|b|lane(d,Target::Bone(i,b.name.clone()),0)));
            rows.extend(m.morphs.iter().map(|f|lane(d,Target::Face(i,f.name.clone()),f.panel)));
        }else{rows.push(lane(d,Target::Accessory(i),0))}
    }
    rows
}

impl Editor {
    pub(super) fn tick(&self)->Value{
        let d=self.d();
        let at=if self.play.is_none(){d.frame as f32}else{self.last_frame};
        let values=if self.play.is_none()&&d.has_drafts(){d.property_values()}else{d.target.sample_values(&d.scene,at)};
        // Orbit gestures send only a tick, including in a detached viewer.
        let work=d.orbit.as_ref().filter(|_|!d.using_output(self.play.is_some()));
        json!({"tab":d.mcp_id.to_string(),"at":at,"values":values,
            "workAxes":work.map(crate::camera_follow::work_axes),
            "workLabel":work.map(|c|crate::camera_follow::work_projection_label(c,d.english_ui)),
            "audition":self.play.as_ref().and_then(|p| p.until.map(|end| [p.from as u32,end])),
            "rate":self.play.as_ref().and(self.rate.fps),
            "out":d.scene.rig.output_at(d.frame),"playing":self.play.is_some()||self.residency.play.is_some()})
    }
    pub(super) fn snapshot(&mut self)->Value{
        self.snapshot_from(None)
    }
    pub(super) fn cursor_identity(&self)->(u64,u64,u64,u32){
        let d=self.d();
        (d.mcp_id,d.version,d.changed,d.frame)
    }
    fn time_state(&self)->Value{
        let d=self.d();
        json!({"cursor":d.pmm_view.play_from_cursor,"follow":d.pmm_view.move_cursor,
            "marks":d.work_ranges,"span":d.sheet_limits(),"scope":d.column_scope_name(),
            "stage":d.column_environment(),"curves":d.selected_curve_span(),"active":d.inspector_playback_span()})
    }
    /// Only the selection changed. The caller has the exact same document,
    /// current frame and track. Do not rebuild the model tree, render settings,
    /// motion, display groups or other panels for each diamond click.
    pub(super) fn selected_keys(&mut self,basis:u64)->Value{
        if self.selection_source!=Some(self.cursor_identity()) || !self.messages.is_empty(){
            return self.snapshot();
        }
        self.serial+=1;
        let d=self.d();
        json!({"v":self.serial,"basis":basis,"tab":d.mcp_id.to_string(),"selectionOnly":true,
            "selection":d.sel,"selectedCount":d.time_field_count(),"time":self.time_state(),
            "interval":d.target.curve_segment(&d.scene,d.frame,&d.sel),
            "curveBlock":d.curve_axis_blocker().map(|(ja,en)|if d.english_ui{en}else{ja}),
            "audio":self.audio_snapshot(),"library":self.library_data(),"notices":[]})
    }
    pub(super) fn snapshot_from(&mut self,basis:Option<u64>)->Value{
        self.snapshot_lanes(basis,false)
    }
    pub(super) fn track_snapshot(&mut self,basis:u64)->Value{
        self.snapshot_lanes(Some(basis),true)
    }
    fn snapshot_lanes(&mut self,basis:Option<u64>,switch_track:bool)->Value{
        self.serial+=1;
        self.selection_source=Some(self.cursor_identity());
        // A loaded, restored or freshly recorded single track uses Document::sel.
        // Keep range and clipboard commands on the same selection shown in the list.
        let d=self.dm();
        if d.timeline.mode==crate::sheet::Mode::Overview && !d.sel.is_empty()
            && d.sheet_limits().is_none() && !d.control_row_active() {
            d.timeline.mode=crate::sheet::Mode::Graph;
        }
        let notes=std::mem::take(&mut self.messages).into_iter()
            .map(|note|feedback::display(note,self.prefs.english())).collect::<Vec<_>>();
        let d=self.d();
        let s=&d.scene;
        let actors:Vec<_>=s.actors.iter().enumerate().map(|(i,a)|json!({
            "index":i, "name":a.model.label(d.english_names), "accessory":!a.accessory.is_empty(),
            "hidden":d.hidden_in_work_view(i),"vertices":a.model.vertices.len(), "bones":a.model.bones.len(),
            "morphs":a.model.morphs.len(),"materials":a.model.materials.len(),"pmd":super::pmd::available(&a.model)
        })).collect();
        let tabs:Vec<_>=self.tabs.iter().map(|t|{
            let parked=t.book.iter().flat_map(|b|b.parked.values()).map(|d|d.mcp_id.to_string()).collect::<Vec<_>>();
            json!({"id":t.mcp_id.to_string(),"name":t.ui_title(),"dirty":t.dirty(),"parked":parked})
        }).collect();
        let titles:Vec<_>=(0..d.target.labels().len()).map(|axis|d.display_axis(&d.target,axis)).collect();
        let rows=basis.is_none().then(||lanes(d));
        let fresh_graph=basis.is_none()||switch_track;
        let graph=fresh_graph.then(||{
            let frames=d.target.frames_in(s,0,s.end).1;
            frames.into_iter().map(|f|json!({
                "f":f, "v":d.target.values_at(s,f), "curves":d.target.curves_at(s,f)
            })).collect::<Vec<_>>()
        });
        let clips=super::keyframes::clips(d);
        // This check must never access the filesystem on a snapshot.
        let copy=if d.pmm_view.origin.is_none(){"missing"}else if !s.rig.standard(){"rig"}
            else if crate::pmm_out::structure_changed(d){"structure"}else{"ready"};
        let flags=json!({"pmmCopy":copy,"undo":d.history_available(false),"redo":d.history_available(true),"paste":self.clipboard.is_some(),
            "manual":d.manual_key(),"morphReset":d.reviewing_face_reset(),"pending":d.draft_count(),"register":d.pending_property_values().is_some()});
        let info=self.gpu.as_ref().map(|r|json!({"gpu":r.adapter_name,"backend":format!("{:?}",r.backend)}));
        let lens=d.orbit.as_ref().map(|w|crate::camera_follow::work_projection_label(w,d.english_ui));
        let rig=&s.rig;
        let lens_key=crate::scene::local_view(s,d.frame as f32);
        let rig_state=json!({"perspective":lens_key.perspective,"camera":rig.camera,"cameras":rig.cameras.len(),"light":rig.light,
            "lights":rig.lights.iter().map(|l|json!({"kind":l.kind,"off":l.off})).collect::<Vec<_>>(),
            "out":rig.output_at(d.frame),"base":rig.output,"finder":d.finder_camera(),"cuts":rig.cuts,"dissolves":rig.dissolves,
            "gaze":crate::gaze::state(s,d.actor),
            "aim":rig.targets.get(&rig.camera), "aimPoint":lens_key.target,
            "aimed":rig.targets.iter().filter_map(|(id,c)|c.enabled.then_some(*id)).collect::<Vec<_>>(),
            "cameraRig":rig.motion.get(&rig.camera),
            "anchor":d.follow.anchor,"edit":d.follow.edit,"playback":d.follow.playback});
        json!({
            "v":self.serial, "tabs":tabs, "tab":d.mcp_id.to_string(), "startScreen":self.starter,
            "project":d.project_view(),
            "sceneFx":d.output.scene_fx, "fxLive":self.has_scene_fx(), "fxInputs":self.fx_inputs(),
            "fxSaved":d.path.as_deref().is_some_and(|p|crate::project::extension(p)=="m3we"),
            "fxEngine":if cfg!(all(feature="mme-runtime",windows)){"windows"}else if cfg!(all(feature="mme-runtime",target_os="macos")){"metal"}else{""},
            "access":self.access.grant(), "renderAllowed":self.access.render_allowed(), "modelAdd":self.model_dialog(),
            "compositing":d.output.compositing, "compositeOpen":self.composite.open(d),
            "displayStats":self.prefs.overlay.show.unwrap_or(d.pmm_view.info),
            "projector":self.monitor.as_ref().map(|m|json!({"full":m.full,"pin":m.pin})),
            "counts":s.actors.iter().fold([0usize;3],|[v,t,b],a|
                [v+a.model.vertices.len(),t+a.model.indices.len()/3,b+if a.accessory.is_empty(){a.model.bones.len()}else{0}]),
            "diagnosticMode":self.bench.as_ref().and_then(bench::Session::diagnostic_mode),
            "decision":self.dialog_state(),
            "recovery":self.recovery.state(d.english_ui),
            "flags":flags, "info":info, "quality":self.quality_state(),"preview":self.preview_state(), "actors":actors, "actor":d.actor, "lens":lens,
            "savedPng":self.last_png.is_some(),"busy": self.jobs(), "revision":d.changed.to_string(),"audio":self.audio_snapshot(),
            "replacement":self.change_review(),
            "pmd":self.pmd.data(),
            "tick":self.tick(), "end":s.end, "lastKey":d.last_scene_key(), "range":[d.start,d.last], "looped":d.looped,
            "hz":d.preview_hz,"speed":d.speed,"size":[s.width,s.height],
            "basis":basis,"display":frame_groups(d),"rows":rows,"events":d.studio_events(),"target":d.target,"axis":d.axis,"title":d.title(),"labels":titles,
            "selection":d.sel,"graph":graph,"markers":d.markers,"clips":clips,
            "refCurve":d.timeline.reference.as_ref().map(|r|json!({
                "id":d.timeline.reference_id,"title":d.timeline.reference_caption,
                "hidden":d.timeline.hide_reference,"sameUnit":r.compatible(d)
            })),
            "savedFrame":d.timeline.saved_frame,
            "interval":d.target.curve_segment(s,d.frame,&d.sel),
            "time":self.time_state(),
            "curveBlock":d.curve_axis_blocker().map(|(ja,en)|if d.english_ui{en}else{ja}),
            "dialogue":self.expression.then(||crate::lip::studio::data(d)),"faceLens":self.face_lens,
            "library":self.library_data(),"shelf":self.scratch_data(),
            "overlay":fresh_graph.then(||super::keyframes::layer_graph(d)),
            "correction":{"can":d.pending_correction(),"rows":d.scene.actors.get(d.actor).into_iter()
                .flat_map(|a|a.motion.corrections.iter()).map(|layer|json!({"start":layer.start,"end":layer.end,
                    "gain":layer.gain,"enabled":layer.enabled,"bones":layer.bones.keys().collect::<Vec<_>>(),
                    "faces":layer.faces.keys().collect::<Vec<_>>() })).collect::<Vec<_>>()},
            "prefs":self.prefs, "english":self.prefs.english(),"notices":notes, "rig":rig_state,
            "camera":d.using_output(self.play.is_some()),"physics":d.physics.mode,
            "grid":self.prefs.grid.unwrap_or(d.pmm_view.axes),
            "backdrop":self.backdrop_snapshot(),
            "output":self.output_snapshot(),
            "motion":self.motion_snapshot(),
            "handles":self.handles.snapshot(d),"object":super::objects::snapshot(d),
            "attachment":super::attachment::state(d),"bake":self.pending_task(),
            "forces":super::forces::data(d,self.handles.body_mode,self.handles.show_links),"version":d.version.to_string(),
            "drawing":{
                "wire":match d.wireframe {crate::render::WireMode::Off=>0,crate::render::WireMode::Overlay=>1,crate::render::WireMode::Lines=>2},
                "look":d.output.style.look, "edges":d.output.style.edges, "high":d.output.style.high_resolution_shadows,
                "ground":crate::ui::output_tools::Ground::read(&d.output.style),
                "gate":if self.prefs.overscan{self.prefs.margin.scale()}else{1.0}
            },
            "shadows":d.output.style.shadows,"modern":d.physics.modern
        })
    }
}
