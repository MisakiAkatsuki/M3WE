use super::*;
use serde::Serialize;
use crate::{language::UiLanguage,scene};

#[derive(Clone,Copy,Default,Deserialize,Serialize)]
#[serde(rename_all="camelCase")]
pub(super) enum ScrollMode { #[default] Auto, Pan, Zoom }

#[derive(Clone,Copy,Deserialize,Serialize,Debug,PartialEq,Eq)]
#[serde(rename_all="camelCase")]
pub(super) enum TrackpadAction { Pan, Orbit, Zoom }

#[derive(Clone,Copy,Deserialize,Serialize,Debug,PartialEq,Eq)]
#[serde(default,rename_all="camelCase")]
pub(super) struct Trackpad {
    two_finger:TrackpadAction,
    modified:TrackpadAction,
    pinch:bool,
    pan_speed:i32,
    orbit_speed:i32,
    zoom_speed:i32,
    reverse_pan:bool,
    reverse_orbit:bool,
    reverse_zoom:bool,
}
impl Default for Trackpad {
    fn default()->Self{
        Self{
            two_finger:TrackpadAction::Pan,modified:TrackpadAction::Orbit,pinch:true,
            pan_speed:100,orbit_speed:100,zoom_speed:100,
            reverse_pan:false,reverse_orbit:false,reverse_zoom:false,
        }
    }
}
impl Trackpad {
    pub(super) fn bounded(mut self)->Self{
        for speed in [&mut self.pan_speed,&mut self.orbit_speed,&mut self.zoom_speed]{
            *speed=(*speed).clamp(25,250);
        }
        self
    }
}

#[cfg(test)]
mod trackpad_tests {
    use super::*;
    #[test]
    fn old_settings_keep_scroll_mode_and_new_preferences_round_trip(){
        let mut prefs:Prefs=serde_json::from_str(r#"{"scrollMode":"zoom","theme":2}"#).unwrap();
        assert!(matches!(prefs.scroll_mode,ScrollMode::Zoom));
        assert_eq!(prefs.trackpad,Trackpad::default());
        prefs.trackpad=serde_json::from_str::<Trackpad>(r#"{"twoFinger":"orbit","modified":"pan",
            "pinch":false,"panSpeed":-8,"orbitSpeed":170,"zoomSpeed":500,"reverseZoom":true}"#).unwrap().bounded();
        let copy:Prefs=serde_json::from_slice(&serde_json::to_vec(&prefs).unwrap()).unwrap();
        assert_eq!(copy.trackpad,prefs.trackpad);
        assert_eq!(copy.theme,2);
        assert_eq!((copy.trackpad.pan_speed,copy.trackpad.orbit_speed,copy.trackpad.zoom_speed),(25,170,250));
        assert!(copy.trackpad.reverse_zoom && !copy.trackpad.pinch);
        assert!(matches!(copy.trackpad.two_finger,TrackpadAction::Orbit));
    }
}

#[derive(Default,Clone,Deserialize,Serialize)]
#[serde(default,rename_all="camelCase")]
pub(super) struct Prefs {
    #[serde(skip)]
    pub previewing:bool,
    pub scroll_mode:ScrollMode,
    pub trackpad:Trackpad,
    pub theme:usize,
    pub layout:super::layout::Layout,
    pub saved_layout:Option<super::layout::Layout>,
    pub named_layouts:Vec<super::layout::Named>,
    pub language:UiLanguage,
    pub english_names:bool,
    pub maximize:bool,
    pub bounds:Option<(i32,i32,u32,u32)>,
    pub quality:LiveQuality,
    pub preview_device:quality::Device,
    pub display_color:crate::render::present::DisplayColor,
    pub cpu_skin:bool,
    pub gpu_physics:bool,
    pub model_occlusion:bool,
    pub preview_cap:u32,
    pub overlay:super::screen::Options,
    pub project_folders:bool,
    pub thumbnail:crate::project::thumbnail::Options,
    #[serde(default="super::preferences::default_interval")]
    pub recovery_seconds:u32,
    pub reopen_last:bool,
    #[serde(skip_serializing_if="Option::is_none")]
    pub last_project:Option<PathBuf>,
    pub startup_maximized:Option<bool>,
    pub large_text:bool,
    pub default_preview_hz:u32,
    pub mmd_keys:bool,
    #[serde(skip_serializing_if="std::collections::BTreeMap::is_empty")]
    pub browse:std::collections::BTreeMap<String,PathBuf>,
    pub overscan:bool,
    pub margin:crate::ui::output_tools::Margin,
    pub hide_outside:bool,
    pub monitor:bool,
    pub mouth_ease:[u8;2],
    pub scene_face_light:bool,
    pub curves:std::collections::BTreeMap<String,[u8;4]>,
    pub grid:Option<bool>,
    pub png_dir:Option<PathBuf>,
    pub export_dir:Option<PathBuf>,
}
impl Prefs {
    pub fn load(theme:usize,windowed:bool)->Self{
        let mut prefs=Self::path().ok()
            .and_then(|p|std::fs::read(p).ok())
            .and_then(|b|serde_json::from_slice::<Self>(&b).ok())
            .unwrap_or_default();
        prefs.trackpad=prefs.trackpad.bounded();
        prefs.normalize_defaults();
        if theme!=0{prefs.theme=theme;}
        // Explicit overlay choices set show to Some. Only the inherited
        // defaults duplicated both numbers in the transport.
        let hud=&mut prefs.overlay;
        if hud.show.is_none() && hud.frame && hud.time && hud.fps && !hud.counts {
            hud.frame=false;
            hud.time=false;
        }
        if prefs.margin==crate::ui::output_tools::Margin::Fit{prefs.margin=Default::default();}
        if windowed{prefs.maximize=false;}
        prefs
    }
    pub(super) fn path()->Result<PathBuf>{
        Ok(crate::locations::profile()?.join("desk.json"))
    }
    pub fn save(&self)->Result<()>{
        if self.previewing{return Ok(())}
        let path=Self::path()?;
        std::fs::create_dir_all(path.parent().unwrap())?;
        std::fs::write(path,serde_json::to_vec_pretty(self)?)?;
        Ok(())
    }
    pub fn english(&self)->bool{ self.language.english() }
    pub fn remember(&mut self,w:&WebviewWindow)->Result<()>{
        if !w.is_minimized()?{
            self.maximize=w.is_maximized()?;
            if !self.maximize{
                let p=w.outer_position()?;
                let s=w.inner_size()?;
                self.bounds=Some((p.x,p.y,s.width,s.height));
            }
        }
        self.save()
    }
    pub fn restore(&self,w:&WebviewWindow)->Result<()>{
        if let Some((x,y,width,height))=self.bounds
            && let Some(m)=w.available_monitors()?.into_iter().find(|m|{
                let p=m.position();
                x>=p.x-16 && y>=p.y-16 && x<p.x.saturating_add(m.size().width as i32-120)
                    && y<p.y.saturating_add(m.size().height as i32-72)
            }){
            w.set_position(tauri::PhysicalPosition::new(x,y))?;
            w.set_size(tauri::PhysicalSize::new(width.min(m.size().width).max(640),height.min(m.size().height).max(400)))?;
        }
        if self.startup_maximized.unwrap_or(self.maximize){w.maximize()?;}
        Ok(())
    }
}

impl Editor {
    pub(super) fn update_follow(&mut self,action:crate::camera_follow::Action)->Result<()> {
        use crate::camera_follow::{Action::*,Anchor};
        let d=self.dm();
        match action{
            Playback=>d.follow.playback^=true,
            Edit=>{
                d.restore_work_camera(None);
                d.restore_work_selection();
                d.follow.edit^=true;
            }
            Center|Bone|Focus=>{
                let anchor=if action==Center{Anchor::Center}else{Anchor::Bone};
                d.restore_work_camera(None);
                d.restore_work_selection();
                d.follow.edit=false;
                if action!=Focus && d.follow.anchor==Some(anchor){
                    d.follow.stop_tracking();
                    return Ok(())
                }
                let (slot,bone)=d.selected_anchor(anchor).context("モデルまたはボーンを選択してください")?;
                ensure!(!d.hidden_in_work_view(slot),"モデルを操作ビューに表示してください");
                let poses=d.evaluated(d.frame as f32,false);
                let pos=poses.get(slot).filter(|p|p.opacity>0.).and_then(|p|p.joints.get(bone.unwrap_or(0))).copied()
                    .context("選んだボーンを表示できません")?;
                d.follow.stop_tracking();
                if action==Focus{
                    if let Some(work)=&mut d.orbit{work.target=pos;}
                }else{
                    d.follow.anchor=Some(anchor);
                    d.follow.tracked=Some((slot,bone));
                }
            }
            _=>anyhow::bail!("追従方法を選んでください"),
        }
        Ok(())
    }
    pub(super) fn display_current(&mut self)->Result<()> {
        self.sync_audio();
        for (i,d) in self.tabs.iter_mut().enumerate() {
            if i!=self.index && d.ground_preview_open(){d.ground_panel(None,false)?;}
            if d.clip_state.shelf.open {
                if i!=self.index || !d.scene.actors.get(d.actor).is_some_and(|a|a.accessory.is_empty()){
                    d.clip_state.shelf.open=false;
                }
                d.clip_state.shelf.drop_stale(d.actor,d.frame,d.version);
            }
        }
        let f=self.d().frame as f32;
        self.draw(f,false)
    }

    pub(super) fn viewer_detached(&self)->bool{
        !self.composite.open(self.d()) && self.prefs.layout.detached.contains(&super::layout::Panel::View)
    }

    pub(super) fn draw_surface(&mut self, f:f32, playing:bool) -> Result<()> {
        // Compositing temporarily takes the camera into the main window. The
        // editing layout and its detached window remain intact when switching.
        let detached=self.viewer_detached();
        if detached!=self.display_detached{
            self.display=None;
            self.display_detached=detached;
        }
        self.recompose=false;
        let r=self.rect;
        // Geometry and textures have no dependency on viewport dimensions.
        // Their transfer can overlap the first layout and menu installation.
        if !r.valid(){
            if !self.d().scene.actors.is_empty(){self.ensure_preview()?;}
            return Ok(())
        }
        if !self.ensure_preview()? || self.residency.opening{return Ok(())}
        self.restore_springs();
        let host=if self.display.is_none(){self.preview_window()?}else{self.window.clone()};
        let d=&mut self.tabs[self.index];
        let gpu=self.gpu.as_mut().context("プレビューの準備が必要です")?;
        let display=match &mut self.display {
            Some(w)=>w,
            None=>{
                let display=Display::open(host,gpu,r)?;
                startup::mark("surface");
                self.display.insert(display)
            }
        };
        gpu.style=d.preview_style();
        if !gpu.supports_dxr() && gpu.style.shadows==crate::render::Shadows::Dxr{
            gpu.style.shadows=crate::render::Shadows::Soft;
        }
        gpu.set_stage_receivers(&d.output.shadow_mattes.stages);
        gpu.surfaces.clone_from(&d.output.surfaces);
        gpu.draw_order.clone_from(&d.scene.draw_order);
        let cap=self.memory.cap(self.prefs.preview_cap);
        let size=self.target_image.unwrap_or_else(||crate::render::present::fit_preview(r.w,r.h,cap));
        let aspect=d.scene.width.max(1) as f32/d.scene.height.max(1) as f32;
        let comp=self.composite.open(d);
        let margin=if self.dialog.is_none()&&!comp&&self.prefs.overscan{self.prefs.margin.scale()}else{1.0};
        let gate=(size.1 as f32).min(size.0 as f32/aspect)*margin;
        let mut projection=None;
        let f=if let Some(reel)=&d.output.reel{
            let layout=(((gate*aspect).round() as u32).max(1),(gate.round() as u32).max(1));
            let (stamp,image)=self.sequence_player.image(reel,f,layout,1,d.output.size(&d.scene).1)?;
            display.upload_images(gpu,[(Some(stamp),Some(image)),(None,None)])?;
            crate::export::sequence_render::configure(projection.insert(d.output.clone()));
            f
        }else if d.output.use_plate||gpu.style.screen_mode==3{
            let Some(at)=self.plate.preview_time(&d.output,f,playing)? else{
                self.recompose=true;
                return Ok(())
            };
            if gpu.style.screen_mode==3{self.plate.screen(&d.output,at,gpu)?;}
            display.upload_images(gpu,self.plate.preview_sources(&d.output,at)?)?;
            at
        }else{
            display.upload_images(gpu,[(None,None);2])?;
            f
        };
        self.last_frame=f;
        gpu.post.frame=f;
        gpu.post.analyze=comp&&!playing;
        gpu.post.gallery=gpu.post.analyze&&self.composite.gallery;
        gpu.post.compare=if comp{self.composite.compare}else{Default::default()};
        gpu.post.picker=comp&&self.composite.picker;
        gpu.post.draft=self.composite.preview(d);
        let fx_cpu=false;
        #[cfg(all(feature="mme-runtime",any(windows,target_os="macos")))]
        let fx=self.scene_effects.current(d,self.residency.key(d.mcp_id),gpu)
            .filter(|_|!comp && !self.starter && !d.is_sequence());
        #[cfg(all(feature="mme-runtime",any(windows,target_os="macos")))]
        if let Some(program)=fx {program.viewer_tick(f,playing);}
        #[cfg(all(feature="mme-runtime",any(windows,target_os="macos")))]
        let fx_cpu=fx_cpu || fx.is_some_and(|program|program.uses_mesh());
        let gpu_mask=if !fx_cpu && !self.live.cpu_skin && !(d.fit_work_pending&&!playing) {
            gpu.deformation_plan()
        }else{Vec::new()};
        let geometry=self.residency.key(d.mcp_id);
        let deform=gpu_mask.contains(&true);
        if self.live.rays && deform && !self.live.ray_skip.matches(geometry,&gpu_mask){
            match gpu.prepare_rays(&d.scene,&gpu_mask){
                Ok((n,t))=>{
                    self.live.ray_skip.clear();
                    self.live.ray_models=n;
                    self.live.ray_triangles=t;
                }
                Err(_)=>{
                    self.live.ray_skip.remember(geometry,&gpu_mask);
                    self.live.ray_models=0;
                    self.live.ray_triangles=0;
                    gpu.reset_rays();
                }
            }
        }else{
            gpu.reset_rays();
            self.live.ray_models=0;self.live.ray_triangles=0;
        }
        let mut using_chains=false;
        if self.live.springs{
            let status=if !deform{"vertices"}
                else if self.live.spring_skip.matches(geometry,&gpu_mask){"unsupported"}
                else if d.cache.frozen().is_some()||d.scene.actors.iter().any(|a|!a.motion.physics_off.is_empty()){"authored"}
                // Finish a run on the solver it started with. Switching
                // halfway through would drop hair and cloth history.
                else if self.live.preparing_springs || playing&&self.live.spring_status=="next" {
                    if playing{"next"}else{"preparing"}
                }
                else if !playing&&(d.clip_state.preview.is_some()||d.has_drafts()||d.shelf_joints().is_some()){"edit"}
                else{
                    match gpu.try_chains(&d.scene,&gpu_mask){
                        Ok(n)=>{
                            self.live.spring_skip.clear();
                            self.live.spring_count=n;
                            if d.physics.runs(playing,false){
                                self.live.spring_updates+=gpu.schedule_chains(d,f);
                                using_chains=true;
                                "active"
                            }else{"paused"}
                        }
                        Err(_)=>{
                            self.live.spring_skip.remember(geometry,&gpu_mask);
                            self.live.spring_count=0;
                            "unsupported"
                        }
                    }
                };
            self.live.spring_status=status;
            if !using_chains{gpu.reset_chains();}
        }
        if !playing{startup::mark("pose-start");}
        let mut poses=if using_chains{
            d.cache.pose_for_chains(&d.scene,f,d.version,&gpu_mask)
        }else{
            d.evaluated_for_view(f,playing,&gpu_mask)
        };
        if !playing{startup::mark("pose-ready");}
        if d.fit_work_pending && !playing {
            if let Some(camera)=crate::viewport::initial_work_camera(&poses,d,aspect){d.orbit=Some(camera)}
            d.fit_work_pending=false;
        }
        let output=d.projected_output(&poses,f);
        gpu.post.canvas=[d.scene.width as f32,d.scene.height as f32];
        let alternate=d.scene.rig.other_shot(f,d.scene.end).map(|(index,weight)|{
            let mut other=d.camera_projection(&poses,f,index);
            other.aspect=aspect;
            other.output_fov=other.fov;
            d.scene.illumination(f,&mut other);
            (other,weight)
        });
        gpu.post.monitor_alternate=alternate;
        use crate::clips::audition::Lens;
        let review=d.clip_state.audition.library.as_ref().and(d.clip_state.preview).is_some();
        let lens=if comp{Lens::Scene}else if review{d.audition_lens()}else if self.expression{
            match self.face_lens{0=>Lens::Face,1=>Lens::Body,_=>Lens::Scene}
        }else{Lens::Scene};
        let portrait=lens!=Lens::Scene && d.actor<poses.len();
        let work=d.output.reel.is_none()&&(portrait||(!comp&&!self.expression&&!d.using_output(playing)));
        let custom_background=work && !portrait && !review && !self.starter
            && d.output_state.work_background.mode!=crate::camera_follow::WorkBackgroundMode::Output;
        if custom_background {
            // A reference must not retime the output camera, halt playback or
            // enter a capture. Retry outstanding paused seeks without waiting.
            match self.work_preview.show(&self.tx,d,f,playing,display,gpu) {
                Ok(false)=>self.recompose=true,
                Ok(true)=>{},
                Err(e)=>{
                    self.work_preview.fail(d,display);
                    self.messages.push(format!("{e:#}"));
                }
            }
        } else {
            self.work_preview.clear(display);
        }
        let selected=if self.dialog.as_ref().is_some_and(|p|p.tool==dialog::Tool::Camera){
            Some(d.camera_projection(&poses,f,d.scene.rig.camera))
        }else if !playing{d.finder_camera().map(|i|d.camera_projection(&poses,f,i))}else{None};
        let mut camera=if portrait{d.expression_camera(&poses,output,lens==Lens::Body)}
            else if comp||self.expression{output}else{d.work_projection(&poses,selected.unwrap_or(output),playing)};
        let hidden:Vec<_>=if portrait{(0..poses.len()).filter(|&i|i!=d.actor).collect()}
            else if work{(0..poses.len()).filter(|&i|d.hidden_in_work_view(i)).collect()}else{Vec::new()};
        camera.light=output.light;
        camera.color=output.color;
        camera.extra=output.extra;
        camera.shadow_mode=output.shadow_mode;
        camera.shadow_keyed=output.shadow_keyed;
        camera.shadow_step_distance=output.shadow_step_distance;
        camera.shadow_distance=output.shadow_distance;
        if portrait && !self.prefs.scene_face_light {
            // Offset the camera-relative key to give the cheeks some relief.
            // Leave room for the material's ambient colour and nose highlights.
            camera.light=scene::rotate(-camera.rotation)*glam::Vec3::new(-0.52,-0.54,1.0);
            camera.color=glam::Vec3::splat(0.53);
            camera.extra=Default::default();
            camera.shadow_keyed=true;
            camera.shadow_mode=0;
        }
        camera.aspect=aspect;
        camera.output_fov=camera.fov;
        let framed=camera;
        let alternate=alternate.filter(|_|!work && (comp||self.expression||selected.is_none()));
        gpu.post.alternate=alternate.map(|(mut view,weight)|{
            crate::viewport::widen(&mut view,size.1 as f32/gate.max(1.));
            (view,weight)
        });
        crate::viewport::widen(&mut camera,size.1 as f32/gate.max(1.));
        gpu.style.transparent=work || d.scene.actors.is_empty() || d.output.use_plate;
        gpu.post.work=work;
        let mut wire=d.wireframe.for_view(work&&!self.expression&&!review,d.actor);
        wire.light_surface = wire.lines_only() && r.light;
        gpu.prepare_wire(&d.scene.actors,&poses,wire)?;
        let extra=crate::render::present::View{
            #[cfg(all(feature="mme-runtime",any(windows,target_os="macos")))]
            fx:fx.map(|program|(program,&d.scene,f,framed)),
            work_plate:custom_background.then(||self.work_preview.layout()),
            preview_hz:d.preview_hz,
            color:self.prefs.display_color,
            #[cfg(windows)]
            playing,
            grid:work&&!portrait&&self.prefs.grid.unwrap_or(d.pmm_view.axes),gate:[gate*aspect,gate],
            mask:self.prefs.hide_outside,job:projection.as_ref().unwrap_or(&d.output),hidden:&hidden,
            fade:if work&&!portrait{d.faded_actor().map(|i|(i,d.preview_opacity))}else{None},
            preview_cap:cap,
            monitor:(self.prefs.monitor||self.monitor.is_some()).then_some(output),
        };
        let main=Rect{monitor:if self.monitor.is_some(){None}else{r.monitor},..r};
        let second=match self.monitor.as_mut(){
            Some(m)=>m.prepare(gpu,aspect,cap,r.light)?,
            None=>None,
        };
        if !playing{startup::mark("draw-start");}
        if display.draw(gpu,main,size,&mut poses,&camera,wire,extra,second)?{
            // PNG and clipboard captures use the framed camera, not overscan.
            gpu.post.alternate=alternate;
            if !playing{startup::mark("draw-submitted");}
            // Project editing handles while the GPU is rendering the pose.
            // A skipped presentation must not install handles for a new frame.
            if !playing && self.bench.is_none(){
                self.recompose|=self.handles.update(&self.window,d,camera,&poses,r,work&&!self.expression&&!review&&!self.starter);
            }
            if playing && self.dialog.is_none() && let Some(at)=display.latest_submit {self.rate.record(f,at);}
            // The temporary ground adjustment and mesh overlay are not capture settings.
            if d.ground_preview_open(){
                let transparent=gpu.style.transparent;
                gpu.style=d.output.style;
                gpu.style.transparent=transparent;
            }
            // Store the widened viewport camera for picking, separately from
            // the output-frame camera used for image copy and PNG.
            let picking=(!comp && !playing && !self.expression && !self.starter && !review
                && !d.has_drafts() && d.clip_state.preview.is_none()
                && !d.clip_state.shelf.open).then_some((d.version,d.changed,camera));
            self.shot=Some(super::capture::Shot::new(d.mcp_id,f,framed,&mut poses,r.light,picking));
            self.preview_presented();
        }else if !playing {self.recompose=true;}
        Ok(())
    }

    pub(super) fn advance(&mut self)->Result<()>{
        let started=Instant::now();
        let Some(p)=&mut self.play else{return Ok(())};
        // The output monitor and detached viewer can remain visible while
        // the editor is minimized. Avoid a synchronous window query per frame.
        if started>=p.visibility_check{
            p.minimized=self.bench.is_none() && self.monitor.is_none()
                && !self.display_detached
                && self.window.is_minimized().unwrap_or(false);
            p.visibility_check=started+Duration::from_millis(250);
        }
        let minimized=p.minimized;
        let p=self.play.as_ref().unwrap();
        let d=self.d();
        let fixed=crate::edit::fixed_preview_rate(d.preview_hz);
        let saving=minimized||self.throttle();
        let hz=if saving{Some(15)}else{fixed};
        let rate=scene::SCENE_FPS as f64*d.speed;
        // Fixed rates snap to their own grid. Adaptive rates sample elapsed
        // time directly. Neither changes the scene, audio or physics clock.
        let elapsed=(started-p.epoch).as_secs_f64();
        let (seconds,next)=if let Some(hz)=hz{
            let hz=hz as f64;
            let tick=(elapsed*hz+0.00001).floor();
            (if saving{elapsed}else{tick/hz},p.epoch+Duration::from_secs_f64((tick+1.)/hz))
        }else{(elapsed,started)};
        let mut f=(p.from as f64+seconds*rate) as f32;
        let end=p.until.unwrap_or(d.last) as f32;
        let stop=f>=end && (p.until.is_some()||!d.looped);
        if f>end {
            if stop{ f=end; }else{
                let range=end-d.start as f32+1.;
                f=(f-d.start as f32).rem_euclid(range.max(1.))+d.start as f32;
                f=f.min(end);
            }
        }
        let frame=f;
        let update_ui=fixed.is_some()||started>=p.next_ui;
        // If audio startup or the OS held the first tick, initialize the
        // solver at zero before advancing rather than losing the first step.
        if p.resume_zero && !minimized {
            let missed=frame*d.physics.hz as f32>=0.5*scene::SCENE_FPS as f32;
            if let Some(play)=&mut self.play {play.resume_zero=false;}
            if missed {self.draw(0.,true)?;}
        }
        let submitted=self.display.as_ref().map(|d|d.frames);
        self.dm().frame=frame.floor() as u32;
        self.sync_audio();
        if !minimized {self.draw(frame,true)?;}else{self.last_frame=frame;}
        // A lost surface or pending texture has no swap-chain backpressure.
        // Keep servicing input while waiting for something to present.
        let next=if hz.is_none() && submitted==self.display.as_ref().map(|d|d.frames){
            Instant::now()+Duration::from_millis(8)
        }else{next};
        self.measure_frame(frame,started);
        if stop {
            self.stop_preview()?;
            self.send_state();
        } else {
            if let Some(play)=&mut self.play{
                play.next=next;
                if update_ui{play.next_ui=started+Duration::from_millis(15);}
            }
            if update_ui{let _=self.window.emit("tick",self.tick());}
        }
        Ok(())
    }
}
