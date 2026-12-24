//! Measure the same commands and native surface that the editor uses normally.
use super::*;
use crate::{app::Stats,playback_report::{self, Options, PreviewIntervals}};
use std::io::Write;

pub(super) struct Session {
    output:PathBuf, frames:u32, strict:bool, summary:bool, full:bool, opened:Instant,
    first_display_ms:Option<f64>,
    resize:Option<(Instant,usize)>, stats:Option<Stats>, presented:u64, waiting:Option<Instant>,
    work_view:Option<bool>, configured:bool,
    composite:Option<bool>, graded_samples:u64,
    start:u32, soft_shadows:bool, dxr_shadows:bool, reflections:bool, preview_hz:u32,
    capture_last:bool, captured:Option<Result<image::RgbaImage>>, readback_ms:f64,
    face:Option<(bool,Option<Box<Document>>)>,
    pacing:Vec<[f64;8]>,
}

impl Session {
    fn new(output:PathBuf, frames:u32, strict:bool, summary:bool, full:bool)->Self{
        let work_view=std::env::var("M3WE_BENCH_MONITOR").ok().and_then(|v|match v.as_str(){
            "on"=>Some(true),"off"=>Some(false),_=>None,
        });
        Self{first_display_ms:None,capture_last:false,captured:None,readback_ms:0.,work_view,composite:None,graded_samples:0,
            start:0,soft_shadows:false,dxr_shadows:false,reflections:false,preview_hz:crate::edit::MONITOR_SYNC,face:None,pacing:Vec::new(),configured:false,output,frames,strict,summary,full,opened:Instant::now(),resize:None,stats:None,presented:0,waiting:None}
    }

    pub(super) fn attach(&mut self,editor:&mut Editor){
        if let Some((_,doc))=&mut self.face && let Some(doc)=doc.take(){
            editor.add(*doc);
        }
    }
    pub(super) fn diagnostic_mode(&self)->Option<&'static str>{
        self.face.as_ref().map(|(studio,_)|if *studio{"clips"}else{"graph"})
    }
    pub(super) fn resolution(&self)->Option<(u32,u32)> {
        if self.composite.is_some(){return Some((1920,1080))}
        self.full.then_some((1911,843))
    }
    fn update(&mut self,e:&mut Editor)->Result<bool>{
        if let Some(stats)=&self.stats{
            if e.play.is_some(){return Ok(false)}
            ensure!(stats.sample_frames.last().is_some_and(|f|*f==(self.start+stats.frames) as f32),"最終フレームを表示する前に停止しました");
            self.write(e)?;
            return Ok(true)
        }
        ensure!(self.opened.elapsed()<Duration::from_secs(60),"計測用のプレビューを表示できません");
        if !e.loading.is_empty() || e.audio_snapshot()["loading"]==true{return Ok(false)}
        ensure!(!e.starter,"指定した作品を開けませんでした");
        let r=e.rect;
        if !r.valid()||e.display.is_none()||e.owner!=Some(e.d().mcp_id){return Ok(false)}
        if self.first_display_ms.is_none() && e.shot.is_some(){
            self.first_display_ms=Some(self.opened.elapsed().as_secs_f64()*1000.);
        }
        if self.face.is_some(){
            // Only take the diagnostic window after it has shown the real upload.
            if e.display.as_ref().unwrap().frames==0 || e.recompose {return Ok(false)}
            if self.waiting.get_or_insert_with(Instant::now).elapsed()<Duration::from_millis(420){return Ok(false)}
            crate::expression_capture::save_editor(&e.window,&self.output)?;
            return Ok(true);
        }
        // Playback statistics must cover the requested solver, even if
        // the first frame appeared before its compute pipeline was ready.
        if e.live.preparing_springs{return Ok(false)}
        if let Some(on)=self.composite && !self.configured {
            // Keep the viewer, active controls and key data the same. Only
            // change layer visibility in this process, never save the scene.
            let stack=&mut e.dm().output.compositing;
            ensure!(!stack.is_empty(),"調整レイヤーを保存した作品を指定してください");
            if !on {
                for layer in &mut Arc::make_mut(stack).layers {layer.enabled=false;}
            }
            e.composite_control(super::composite::Control::Open{open:true})?;
            e.send_state();
            self.configured=true;
            return Ok(false);
        }
        if let Some((w,h))=self.resolution() && (w!=r.w||h!=r.h){
            let (at,count)=self.resize.unwrap_or((self.opened,0));
            if count>0&&at.elapsed()<Duration::from_millis(160){return Ok(false)}
            if count<3{
                let width=(r.client_w-r.w+w).max(880);
                let height=(r.client_h-r.h+h).max(580);
                e.window.set_size(tauri::PhysicalSize::new(width,height))?;
                self.resize=Some((Instant::now(),count+1));
                return Ok(false)
            }
        }
        if let Some(monitor)=self.work_view {
            if !self.configured {
                self.configured=true;
                e.prefs.monitor=monitor;
                let d=e.dm();
                d.follow.edit=false;
                d.follow.playback=false;
                d.restore_work_camera(None);
                e.display_current()?;
                e.send_state();
                self.waiting=None;
                return Ok(false)
            }
            if monitor!=r.monitor.is_some(){return Ok(false)}
        }
        ensure!(!(self.reflections||self.dxr_shadows)||e.gpu.as_ref().is_some_and(|r|r.supports_dxr()),"DXR 1.1 対応のGPUで DirectX 12 を選択してください");
        let d=e.dm();
        ensure!(!d.scene.actors.is_empty()||d.output.use_plate,"再生できるモデル・背景がありません");
        let remaining=d.scene.end.saturating_sub(self.start);
        ensure!(remaining>0,"開始位置はシーン末尾の {} F より前に設定してください",d.scene.end);
        ensure!(!self.strict||remaining>=self.frames,"開始位置からシーン末尾まで {} F です",remaining);
        let frames=remaining.min(self.frames);
        if self.waiting.is_none(){
            if self.reflections{d.output.style.dxr.reflections=true;}
            if self.dxr_shadows{d.output.style.shadows=crate::render::Shadows::Dxr;}
            if self.soft_shadows {
                d.output.style.shadows=crate::render::Shadows::Soft;
                d.output.style.ground=true;
            }
            d.seek(self.start);
            d.start=self.start;
            d.last=self.start+frames;
            d.looped=false;
            d.speed=1.;
            d.preview_hz=self.preview_hz;
            d.pmm_view.move_cursor=true;
            e.display_current()?;
            e.send_state();
            self.waiting=Some(Instant::now());
        }
        if self.waiting.is_none_or(|t|t.elapsed()<Duration::from_millis(260)){return Ok(false)}
        let begin=Instant::now();
        e.act(Action::Play)?;
        let handler_ms=begin.elapsed().as_secs_f64()*1000.;
        if let Some(gpu)=e.gpu.as_mut(){gpu.graph_counts=Default::default();gpu.timing=Some(Default::default());}
        self.presented=e.display.as_ref().unwrap().frames;
        self.stats=Some(Stats {
            path:self.output.clone(),compat:self.summary,begin,
            preview_ready_ms:begin.duration_since(self.opened).as_secs_f64()*1000.,handler_ms,
            timestamps:vec![handler_ms/1000.],sample_frames:vec![self.start as f32],sample_costs:vec![handler_ms],
            advance_ms:0.,render_samples:Vec::new(),inactive_updates:Vec::new(),first:None,
            preview:Box::new(PreviewIntervals::new(Some(self.start as f32))),shown:0,frames,last:self.start,
        });
        let _=e.window.emit("tick",e.tick());
        Ok(false)
    }
    fn pacing_report(&self,stats:&Stats,intervals:&[f64])->Value {
        if self.pacing.len()!=intervals.len() || intervals.is_empty(){return Value::Null}
        // Rank only after playback. Samples include the wait imposed by the
        // swap chain and OS, and are not GPU execution times.
        let mut order=(0..intervals.len()).collect::<Vec<_>>();
        order.sort_unstable_by(|&i,&j|intervals[i].total_cmp(&intervals[j]));
        let percentile=|p:usize|intervals[order[(order.len()*p).div_ceil(100)-1]];
        let parts=|parts:[f64;8]|json!({"between_ms":parts[0],"prepare_ms":parts[1],
            "acquire_ms":parts[2],"scene_ms":parts[3],"composite_ms":parts[4],
            "submit_ms":parts[5],"vblank_ms":parts[6],"present_ms":parts[7]});
        let mut mean=[0.;8];
        for sample in &self.pacing{
            for (avg,t) in mean.iter_mut().zip(sample){*avg+=t/self.pacing.len() as f64;}
        }
        let slow=order.iter().rev().take(10).map(|&i|{
            json!({"frame":stats.sample_frames[i+1],"interval_ms":intervals[i],
                "previous_ms":i.checked_sub(1).map(|p|intervals[p]),
                "next_ms":intervals.get(i+1),"parts":parts(self.pacing[i])})
        }).collect::<Vec<_>>();
        json!({"p50_ms":percentile(50),"p95_ms":percentile(95),"p99_ms":percentile(99),
            "mean":parts(mean),"slowest":slow})
    }
    fn write(&self,e:&Editor)->Result<()> {
        let s=self.stats.as_ref().unwrap();
        let d=e.d();
        let gpu=e.gpu.as_ref().context("描画装置を利用できません")?;
        let image=self.resolution().unwrap_or((e.rect.w,e.rect.h));
        let elapsed=*s.timestamps.last().unwrap();
        let intervals=s.timestamps.windows(2).map(|w|(w[1]-w[0])*1000.).collect::<Vec<_>>();
        let stop_ms=((s.begin.elapsed().as_secs_f64()-elapsed)*1000.-self.readback_ms).max(0.);
        let capture=if self.capture_last{
            use image::ImageEncoder;
            let pixels=self.captured.as_ref().context("最終フレームを取得できませんでした")?
                .as_ref().map_err(|e|anyhow::anyhow!("{e:#}"))?;
            let file=std::fs::File::create_new(self.output.join("last-frame.png"))?;
            let mut writer=std::io::BufWriter::new(file);
            image::codecs::png::PngEncoder::new(&mut writer).write_image(
                pixels.as_raw(),pixels.width(),pixels.height(),image::ExtendedColorType::Rgba8)?;
            writer.flush()?;
            Some(json!({"file":"last-frame.png","frame":self.start+s.frames,
                "pixels":[pixels.width(),pixels.height()],"readback_ms":self.readback_ms}))
        }else{None};
        let data=json!({"stopHandlerMs":stop_ms,"capture":capture,"pacing":self.pacing_report(s,&intervals),
            "compositing":self.composite.map(|on|json!({
                "enabled":on, "preset":d.output.compositing.preset, "layers":d.output.compositing.layers.len(),
                "gradedSamples":self.graded_samples, "workspace":e.composite.open(d)
            })),
            "physicsPreparedThrough":e.prefetched,"idleBeforePlayMs":self.waiting.map(|at|s.begin.duration_since(at).as_secs_f64()*1000.),
            "dxrShadows":d.output.style.shadows==crate::render::Shadows::Dxr,
            "modernShadows":d.output.style.shadows==crate::render::Shadows::Soft,
            "actor_count":d.scene.actors.len(),"start":self.start,"preview_hz":d.preview_hz,
            "previewMode":if d.preview_hz==crate::edit::MONITOR_SYNC{"sync"}else{"fixed"},
            "presentation":e.display.as_ref().map(|d|format!("{:?}",d.presentation())),
            "live_quality":e.prefs.quality,"modern":d.physics.modern,"physics_mode":d.physics.mode,
            "deformation":e.quality_state(),
            "graph":gpu.graph_counts, "monitor":e.rect.monitor, "work_view":self.work_view.is_some(),
            "backend":format!("{:?}",gpu.backend),"adapter":gpu.adapter_name,
            "audio_loaded":e.audio.player.path.is_some(),"audio_muted":e.audio_snapshot()["muted"],
            "mean_draw_pass":gpu.timing.as_ref().map(|t|t.report()),"image_pixels":image,
            "surface_pixels":[e.rect.w,e.rect.h],"first_display_ms":self.first_display_ms,"preview_ready_ms":s.preview_ready_ms,
            "play_handler_ms":s.handler_ms,"timeline_frames":s.frames,"elapsed_s":elapsed,
            "ui_frames":s.shown,"ui_fps":s.shown as f64/elapsed,"first_frame_s":s.first,
            "over_33ms":intervals.iter().filter(|&&n|n>1000./30.).count(),
            "max_interval_ms":intervals.into_iter().fold(0f64,f64::max),
            "sample":"native preview submitted"});
        if self.summary{
            playback_report::write(&self.output,s,&data)?;
        }else{
            std::fs::File::create_new(&self.output)?.write_all(&serde_json::to_vec_pretty(&data)?)?;
        }
        Ok(())
    }
}
impl Editor {
    pub(super) fn measure_frame(&mut self,frame:f32,started:Instant){
        let Some(session)=&mut self.bench else{return};
        let Some(stats)=&mut session.stats else{return};
        let Some(display)=&self.display else{return};
        if display.frames==session.presented||stats.sample_frames.last().is_some_and(|f|frame<=*f){return}
        session.presented=display.frames;
        let now=display.latest_submit.unwrap_or_else(Instant::now);
        let seconds=now.duration_since(stats.begin).as_secs_f64();
        if session.composite.is_some() && self.gpu.as_ref().is_some_and(|gpu|gpu.graded_preview()){
            session.graded_samples+=1;
        }
        if let Some((draw,parts))=display.pacing{
            let mut sample=[0.;8];
            let start_s=started.duration_since(stats.begin).as_secs_f64();
            sample[0]=(start_s-stats.timestamps.last().copied().unwrap_or(start_s))*1e3;
            sample[1]=draw.duration_since(started).as_secs_f64()*1e3;
            sample[2..].copy_from_slice(&parts);
            session.pacing.push(sample);
        }
        stats.timestamps.push(seconds);
        stats.sample_frames.push(frame);
        stats.sample_costs.push(now.duration_since(started).as_secs_f64()*1000.);
        stats.first.get_or_insert(seconds);
        stats.shown+=1;
        // Record the submitted pose before stop_preview resets physics. Never
        // charge readback or encoding to a frame's interval or CPU sample.
        if session.capture_last && frame==(session.start+stats.frames) as f32 {
            let begin=Instant::now();
            session.captured=Some(self.gpu.as_ref().context("描画装置を利用できません")
                .and_then(|gpu|gpu.last_preview()));
            session.readback_ms=begin.elapsed().as_secs_f64()*1000.;
        }
    }
    pub(super) fn check_bench(&mut self){
        let Some(mut m)=self.bench.take() else{return};
        match m.update(self){
            Ok(false)=>{self.bench=Some(m);return}
            Err(e)=>eprintln!("計測を中止しました。{e:#}"),
            Ok(true)=>{}
        }
        self.shutdown=true;
        self.play=None;
        self.sync_audio();
        self.display=None;
        self.gpu=None;
        let _=self.window.destroy();
    }
}
pub(crate) fn capture_expressions(mut doc:Document,path:PathBuf,studio:bool)->Result<()> {
    doc.pmm_view.axes=false;
    doc.follow.edit=true;
    let mut job=Session::new(path.clone(),0,false,false,false);
    job.face=Some((studio,Some(Box::new(doc))));
    run_engine(Vec::new(),1,true,None,Some(job))?;
    ensure!(path.is_file(),"表情エディターの画面を保存できませんでした");
    Ok(())
}

pub(crate) fn benchmark(options:Options)->Result<()>{
    let dir=options.directory;
    println!("{}",dir.display());
    let mut m=Session::new(dir.clone(),options.frames,options.explicit_frames,true,true);
    ensure!(options.composite.is_none()||m.work_view.is_none(),
        "コンポジットの計測と操作ビューの計測は別々に実行してください");
    m.composite=options.composite;
    m.start=options.start;
    m.preview_hz=options.preview_hz;
    m.soft_shadows=options.soft_shadows;
    m.dxr_shadows=options.dxr_shadows;
    m.reflections=options.reflections;
    m.capture_last=options.capture_last;
    run_engine(vec![options.scene],1,true,options.toon,Some(m))?;
    ensure!(dir.join("timing.csv").is_file(),"計測結果を保存できませんでした");
    let res:Value=serde_json::from_reader(std::fs::File::open(dir.join("result.json"))?)?;
    ensure!(res["passed"]==true,"目標の30fpsに届いていません。result.json を確認してください");
    Ok(())
}

pub(crate) fn measure_ui(file:PathBuf,path:PathBuf,frames:u32,full:bool,theme:usize)->Result<()>{
    let path=crate::project::local(&path,true)?;
    let m=Session::new(path.clone(),frames,false,false,full);
    run_engine(vec![file],theme,true,None,Some(m))?;
    ensure!(path.is_file(),"計測結果を保存できませんでした");
    Ok(())
}
