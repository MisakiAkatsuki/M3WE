//! Stage PMX/PMD files outside the document. The accepted actor is exactly
//! the one rendered in the chooser, even if the source changed in the meantime.
use super::*;
use crate::{motion::{Actor,CameraKey},project,render::ModelImages};
use std::collections::VecDeque;

struct Card {
    actor: Box<Actor>,
    images: Arc<ModelImages>,
    picture: Option<Picture>,
    warning: Option<String>,
}

struct Picture {
    image: String,
    thumb: String,
    done: usize,
}

enum Update {
    Parsed(Result<Card>),
    Preview(Result<Picture>),
}

pub(super) struct Ready {
    token: u64,
    update: Update,
}

struct Request {
    batch: assets::Batch,
    paths: Vec<PathBuf>,
    index: usize,
    token: u64,
    stop: Arc<AtomicBool>,
    result: Option<Result<Card>>,
    thumbnails: Vec<Option<String>>,
}

#[derive(Default)]
pub(super) struct Session {
    queue: VecDeque<Request>,
}

impl Session {
    pub(super) fn open(&self)->bool { !self.queue.is_empty() }
    pub(super) fn clear(&mut self) {
        for r in self.queue.drain(..){r.stop.store(true,Ordering::Relaxed);}
    }
    fn current(&self,token:u64)->Result<&Request>{
        self.queue.front().filter(|p|p.token==token).context("モデルの候補が変わりました。選び直してください")
    }
}

fn render(actor:Actor, images:&Arc<ModelImages>, stop:&AtomicBool, show:impl Fn(Picture))->Result<()> {
    let mut doc=Document::new_blank();
    doc.scene.actors.push(actor);
    let mut job=crate::export::Job {width:960,height:540,transparent:true,..Default::default()};
    job.resolve_toon(None,&doc.scene.actors);
    job.check(&doc.scene)?;
    let pose=doc.cache.pose(&doc.scene,0.,job.version,&job.physics,false,job.simulate_still);
    let camera=crate::viewport::initial_work_camera(&pose,&doc,16./9.)
        .context("表示できる頂点がありません")?;
    doc.scene.camera.push(CameraKey {
        target:camera.target, rotation:camera.rotation, distance:camera.distance, fov:camera.fov,
        perspective:true, curves:[crate::scene::LINE;6], ..Default::default()
    });
    let mut view=crate::scene::view_with_pose(&doc.scene,0.,&pose);
    view.aspect=job.width as f32/job.height as f32;
    if stop.load(Ordering::Relaxed){return Ok(())}
    let mut gpu=Renderer::new()?;
    if stop.load(Ordering::Relaxed){return Ok(())}
    gpu.style=job.style;
    gpu.style.transparent=true;
    gpu.style.mipmaps=job.mipmaps;
    gpu.capture_aspect=Some(view.aspect);
    gpu.shared_toon=job.toon_source();
    let models=[&doc.scene.actors[0].model];
    gpu.upload_geometry(&models)?;
    let draw=|gpu:&mut Renderer,done:usize|->Result<()> {
        if stop.load(Ordering::Relaxed){return Ok(())}
        let bytes=gpu.draw(&pose,&view,job.width,job.height)?;
        if stop.load(Ordering::Relaxed){return Ok(())}
        let pixels=image::RgbaImage::from_raw(job.width,job.height,bytes)
            .context("プレビューの画素数が一致しません")?;
        show(Picture{image:output::image_url(&pixels,960,false)?,thumb:output::image_url(&pixels,128,false)?,done});
        Ok(())
    };
    draw(&mut gpu,0)?;
    if images.len()>0&&!stop.load(Ordering::Relaxed){
        gpu.paint_model(&models,images,stop,draw)?;
    }
    Ok(())
}

fn parse(path:&Path)->Result<Actor>{
    let path=project::local(path,false)?;
    ensure!(matches!(project::extension(&path).as_str(),"pmx"|"pmd"),"PMXまたはPMDファイルを選択してください");
    let mut actor=project::open_model(&path)?;
    actor.model.actor_guid=Some(project::guid()?);
    Ok(actor)
}

fn load_card(path:&Path,stop:&AtomicBool,send:impl Fn(Update)){
    let actor=match super::uploads::safely(||parse(path)){
        Ok(actor)=>actor,
        Err(e)=>{send(Update::Parsed(Err(e)));return}
    };
    if stop.load(Ordering::Relaxed){return}
    let images=ModelImages::for_model(&actor.model);
    // The accepted actor must be available even if drawing has not started
    // or a GPU error prevents the preview from ever completing.
    let card=Card{actor:Box::new(actor.clone()),images:images.clone(),picture:None,warning:None};
    send(Update::Parsed(Ok(card)));
    if !stop.load(Ordering::Relaxed)
        &&let Err(e)=super::uploads::safely(||render(actor,&images,stop,|frame|send(Update::Preview(Ok(frame))))){
        send(Update::Preview(Err(e)));
    }
}

impl Editor {
    pub(super) fn browse_models(&mut self,token:Option<u64>)->Result<()>{
        if let Some(t)=token {self.models.current(t)?;}
        let title=if self.prefs.english(){"Select models"}else{"追加するモデルを選択"};
        let Some(paths)=self.picker(self.d(),"model").set_title(title)
            .add_filter("PMX / PMD",&["pmx","pmd"]).pick_files() else{return Ok(())};
        if let Some(first)=paths.first(){self.picked("model",first);}
        if token.is_some(){return self.replace_candidates(paths)}
        let mut batch=self.start_batch(paths)?;
        let paths=batch.take_candidates();
        let ticket=batch.ticket;
        self.loading.insert(ticket);
        if let Err(e)=self.review_models(batch,paths){self.loading.remove(&ticket);return Err(e)}
        Ok(())
    }

    pub(super) fn review_models(&mut self,batch:assets::Batch,paths:Vec<PathBuf>)->Result<()>{
        ensure!(self.tabs.iter().any(|d|d.mcp_id==batch.tab),"追加先の作品は閉じられています");
        let thumbnails=vec![None;paths.len()];
        self.models.queue.push_back(Request{batch,paths,index:0,token:0,stop:Default::default(),result:None,thumbnails});
        if self.models.queue.len()==1 {self.next_model();}
        Ok(())
    }

    fn next_model(&mut self){
        while let Some(p)=self.models.queue.front(){
            if self.tabs.iter().any(|d|d.mcp_id==p.batch.tab) {
                match self.request_model_card(p.token,0) {
                    Ok(())=>break,
                    Err(e)=>self.messages.push(format!("{e:#}")),
                }
            }
            if let Some(p)=self.models.queue.pop_front(){self.loading.remove(&p.batch.ticket);}
        }
    }

    pub(super) fn replace_candidates(&mut self,paths:Vec<PathBuf>)->Result<()>{
        ensure!((1..=64).contains(&paths.len()),"ファイルを1～64件選んでください");
        let p=self.models.queue.front_mut().context("モデルの選択画面を開いてください")?;
        p.thumbnails=vec![None;paths.len()];
        p.paths=paths;
        p.result=None;
        let token=p.token;
        self.request_model_card(token,0)
    }

    pub(super) fn request_model_card(&mut self,token:u64,index:usize)->Result<()>{
        let path=self.models.current(token)?.paths.get(index).context("モデルを選択してください")?.clone();
        self.ticket+=1;
        let token=self.ticket;
        let stop=Arc::new(AtomicBool::new(false));
        let cancelled=stop.clone();
        let tx=self.tx.clone();
        std::thread::Builder::new().name("M3WE model preview".into()).spawn(move||{
            load_card(&path,&cancelled,|update|{
                if !cancelled.load(Ordering::Relaxed){let _=tx.send(Mail::ModelCard(Ready{token,update}));}
            });
        })?;
        let p=self.models.queue.front_mut().unwrap();
        p.stop.store(true,Ordering::Relaxed);
        p.stop=stop;
        p.index=index;
        p.token=token;
        p.result=None;
        Ok(())
    }

    pub(super) fn receive_model_card(&mut self,ready:Ready){
        if let Some(p)=self.models.queue.front_mut().filter(|p|p.token==ready.token){
            match ready.update{
                Update::Parsed(result)=>p.result=Some(result),
                Update::Preview(result)=>{
                    let Some(Ok(card))=&mut p.result else{return};
                    match result{
                        Ok(picture)=>{
                            p.thumbnails[p.index]=Some(picture.thumb.clone());
                            card.picture=Some(picture);
                        }
                        Err(e)=>card.warning=Some(format!("{e:#}")),
                    }
                }
            }
            self.send_state();
        }
    }

    pub(super) fn model_dialog(&self)->Option<Value>{
        let p=self.models.queue.front()?;
        let dest=self.tabs.iter().find(|d|d.mcp_id==p.batch.tab);
        let available=dest.is_some_and(|d|!d.has_drafts() && d.scene.actors.len()<project::MAX_ACTORS);
        let solo=dest.is_some_and(|d|!d.scene.actors.is_empty() && d.mcp_id==self.d().mcp_id
            && !self.expression && !self.composite.open(d));
        let en=self.prefs.english();
        let blocked=match dest{
            None=>Some(if en{"The project has been closed. Open it again to add the model."}else{"追加先の作品が閉じています。作品を開き直してからモデルを追加してください。"}),
            Some(d) if d.has_drafts()=>Some(if en{"Record or discard pending changes before adding the model."}else{"モデルを追加する前に、未登録の変更をキーに登録するか、破棄してください。"}),
            _ if !available=>Some(if en{"This scene has reached its limit for models and accessories."}else{"このシーンのモデルとアクセサリの合計数が上限に達しました。"}),
            _=>None
        };
        let card=p.result.as_ref().and_then(|r|r.as_ref().ok());
        Some(json!({"id":p.batch.ticket,"token":p.token,"index":p.index,"project":dest.map(|d|d.ui_title()),
            "solo":solo,"blocked":blocked,"ready":p.result.is_some(),
            "done":card.and_then(|c|c.picture.as_ref().map(|p|p.done)),
            "failed":card.is_some_and(|c|c.warning.is_some()),
            "files":p.paths.iter().map(|path|path.file_name().unwrap_or_default().to_string_lossy()).collect::<Vec<_>>()}))
    }

    // Keep the PNG and author text out of frequently sent workspace snapshots.
    pub(super) fn model_card(&self,token:u64)->Result<Value>{
        let p=self.models.current(token)?;
        let loaded=p.result.as_ref().context("読み込み中です")?;
        let card=match loaded{
            Ok(c)=>c,
            Err(e)=>return Ok(json!({"error":feedback::display(format!("{e:#}"),self.prefs.english()),"thumbs":p.thumbnails})),
        };
        let m=&card.actor.model;
        let en=self.prefs.english();
        let comment=if (en||m.comment.trim().is_empty())&&!m.english_comment.trim().is_empty(){
            &m.english_comment
        }else{&m.comment};
        Ok(json!({"name":m.label(en),"comment":comment.trim(),"notice":m.import_notice(en),
            "image":card.picture.as_ref().map(|f|&f.image),"done":card.picture.as_ref().map(|f|f.done),
            "total":card.images.len(),"warning":card.warning.clone().map(|text|feedback::display(text,en)),"thumbs":p.thumbnails,
            "bones":m.bones.len(),"morphs":m.morphs.len(),"vertices":m.vertices.len()}))
    }

    pub(super) fn finish_model(&mut self,token:u64,apply:bool,solo:bool)->Result<()>{
        let p=self.models.current(token)?;
        if apply{
            ensure!(p.result.as_ref().is_some_and(Result::is_ok),"モデルの読み込みが完了していません");
            let d=self.tabs.iter().find(|d|d.mcp_id==p.batch.tab).context("追加先の作品は閉じられています")?;
            ensure!(!d.has_drafts()&&d.scene.actors.len()<project::MAX_ACTORS,"現在の作品にモデルを追加できません");
        }
        let mut p=self.models.queue.pop_front().unwrap();
        p.stop.store(true,Ordering::Relaxed);
        let ticket=p.batch.ticket;
        if apply{
            let card=p.result.take().unwrap()?;
            let solo=solo && !self.expression && !self.composite.open(self.d()) && self.d().mcp_id==p.batch.tab;
            let batch=p.batch;
            self.loaded(batch,Ok(assets::Item::Model(card.actor,solo,Some(card.images))));
        }else{
            // In a batch such as model + VMD, never redirect its tail to the old selection.
            self.loading.remove(&ticket);
        }
        if self.models.queue.front().is_some_and(|p|p.token==0){self.next_model();}
        Ok(())
    }
}
