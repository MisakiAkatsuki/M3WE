//! Stage PMX/PMD files outside the document. The accepted actor is exactly
//! the one rendered in the chooser, even if the source changed in the meantime.
use super::*;
use crate::{motion::{Actor,CameraKey},project};
use std::collections::VecDeque;

struct Card {
    actor: Box<Actor>,
    image: Option<String>,
    thumb: Option<String>,
    warning: Option<String>,
}

pub(super) struct Ready {
    token: u64,
    result: Result<Card>,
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

fn render(doc:&mut Document,stop:&AtomicBool)->Result<(String,String)> {
    let camera=crate::viewport::initial_work_camera(&crate::scene::pose(&doc.scene,0.),doc,16./9.)
        .context("表示できる頂点がありません")?;
    doc.scene.camera.push(CameraKey {
        target:camera.target, rotation:camera.rotation, distance:camera.distance, fov:camera.fov,
        perspective:true, curves:[crate::scene::LINE;6], ..Default::default()
    });
    let mut job=crate::export::Job {width:960,height:540,transparent:true,..Default::default()};
    job.resolve_toon(None,&doc.scene.actors);
    let frame=crate::export::preview_layer(&doc.scene,&job,&mut doc.cache,0,None,None,None,
        |_|!stop.load(Ordering::Relaxed))?;
    Ok((output::image_url(&frame.pixels,960,false)?,output::image_url(&frame.pixels,128,false)?))
}

fn load_card(path:&Path,stop:&AtomicBool)->Result<Card>{
    let path=project::local(path,false)?;
    ensure!(matches!(project::extension(&path).as_str(),"pmx"|"pmd"),"PMXまたはPMDファイルを選択してください");
    let mut actor=project::open_model(&path)?;
    actor.model.actor_guid=Some(project::guid()?);
    ensure!(!stop.load(Ordering::Relaxed),"読み込みを中止しました");
    let mut doc=Document::new_blank();
    doc.scene.actors.push(actor);
    let result=render(&mut doc,stop);
    let actor=Box::new(doc.scene.actors.pop().unwrap());
    // A renderer failure should not prevent importing an otherwise valid file.
    Ok(match result {
        Ok((image,thumb))=>Card{actor,image:Some(image),thumb:Some(thumb),warning:None},
        Err(error)=>Card{actor,image:None,thumb:None,warning:Some(format!("{error:#}"))},
    })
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
            let result=load_card(&path,&cancelled);
            if !cancelled.load(Ordering::Relaxed){let _=tx.send(Mail::ModelCard(Ready{token,result}));}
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
            if let Ok(card)=&ready.result{p.thumbnails[p.index]=card.thumb.clone();}
            p.result=Some(ready.result);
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
        Some(json!({"id":p.batch.ticket,"token":p.token,"index":p.index,"project":dest.map(|d|d.ui_title()),
            "solo":solo,"blocked":blocked,"ready":p.result.is_some(),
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
            "image":card.image,"warning":card.warning.clone().map(|text|feedback::display(text,en)),"thumbs":p.thumbnails,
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
            self.loaded(batch,Ok(assets::Item::Model(card.actor,solo)));
        }else{
            // In a batch such as model + VMD, never redirect its tail to the old selection.
            self.loading.remove(&ticket);
        }
        if self.models.queue.front().is_some_and(|p|p.token==0){self.next_model();}
        Ok(())
    }
}
