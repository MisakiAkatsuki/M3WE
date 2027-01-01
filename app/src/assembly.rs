//! A project has one editable sequence (slot 0) and independent 3D scenes.
//! Only the active document owns the book. The parked documents have their
//! own animation, history, cameras, output settings and physics caches.
use crate::{compositing::Stack, edit::Document, export::Job, motion::Scene, physics::Cache};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{collections::{BTreeMap, BTreeSet}, sync::Arc};

pub(crate) const MAX_SCENES: usize = 128;
pub(crate) const MAX_CUTS: usize = 4096;
pub(crate) const LIMIT: u32 = 1_000_000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all="camelCase", deny_unknown_fields)]
pub(crate) struct Cut {
    pub id: u32,
    pub scene: u32,
    pub offset: u32,
    // None follows the source out point when the scene grows or shrinks.
    pub length: Option<u32>,
    /// Keep the cut duration on source replacement. A short source holds its last frame.
    #[serde(default,skip_serializing_if="std::ops::Not::not")]
    pub hold:bool,
    pub dissolve: u32,
    // Edit history follows the cut. The file stores this optional view preference
    // outside the strict manifest so older readers can still open the project.
    #[serde(skip)]
    pub thumbnail:Option<u32>,
    #[serde(default, skip_serializing_if="Stack::is_empty")]
    pub effects: Arc<Stack>,
}
impl Cut {
    pub fn new(id:u32, scene:u32)->Self {
        Self{id,scene,offset:0,length:None,hold:false,dissolve:0,thumbnail:None,effects:Default::default()}
    }
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all="camelCase", deny_unknown_fields)]
pub(crate) struct EditList {
    pub cuts: Vec<Cut>,
    pub selected: Option<u32>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all="camelCase", deny_unknown_fields)]
pub(crate) struct Manifest {
    pub active:u32,
    pub last_scene:u32,
    pub names:BTreeMap<u32,String>,
    pub sequence:String,
    pub edit:EditList,
}
impl Manifest {
    pub fn first(english:bool)->Self{
        Self{
            active:1, last_scene:1,
            names:BTreeMap::from([(1,scene_name(1,english))]),
            sequence:if english{"Sequence 1"}else{"シーケンス 1"}.into(),
            edit:EditList{cuts:vec![Cut::new(1,1)],selected:Some(1)},
        }
    }
    pub fn validate(&self, slots:&BTreeSet<u32>)->Result<()>{
        ensure!((1..=MAX_SCENES).contains(&self.names.len()) && !self.names.contains_key(&0)
            && self.names.contains_key(&self.last_scene) && slots.contains(&self.active)
            && slots.contains(&0) && slots.len()==self.names.len()+1
            && self.names.keys().all(|k|slots.contains(k)&&*k<=LIMIT),
            "シーンの一覧と参照先が一致しません");
        for name in self.names.values().chain(std::iter::once(&self.sequence)){check_name(name)?;}
        let mut ids=BTreeSet::new();
        ensure!(self.edit.cuts.len()<=MAX_CUTS,"シーケンスに配置できる数を超えています");
        for c in &self.edit.cuts {
            ensure!(self.names.contains_key(&c.scene)&&c.id>0&&ids.insert(c.id)
                && c.offset<=LIMIT && c.length.is_none_or(|v|(1..=LIMIT+1).contains(&v)) && c.dissolve<=LIMIT,
                "シーケンスの参照先または使用範囲が不正です");
            c.effects.validate(0)?;
        }
        ensure!(self.edit.selected.is_none_or(|k|ids.contains(&k)),"シーケンスの選択が不正です");
        Ok(())
    }
}
pub(crate) fn check_name(name:&str)->Result<()>{
    ensure!(!name.trim().is_empty()&&name.chars().count()<=80&&!name.chars().any(char::is_control),
        "名前は1〜80文字で入力してください");
    Ok(())
}
pub(crate) fn scene_name(id:u32,english:bool)->String{
    if english{format!("Scene {id}")}else{format!("シーン {id}")}
}
pub(crate) struct Book{
    pub next_id:u32,
    pub meta:Manifest,
    pub parked:BTreeMap<u32,Box<Document>>,
    // Scene additions and names are project metadata, independent of each
    // scene's revision counter. A switch alone never dirties the file.
    pub modified:bool,
}
pub(crate) struct Loaded{
    pub meta:Manifest,
    pub parked:Vec<(u32,Scene,crate::project::Settings)>,
}
#[derive(Clone,Debug)]
pub(crate) struct Span{
    pub cut:Cut,
    pub start:u32,
    pub offset:u32,
    pub len:u32,
    pub source_len:u32,
    pub blend:u32,
}
impl Span{
    pub fn thumbnail_frame(&self)->u32{
        // Keep the source frame if a trim is later undone or a scene grows back.
        self.cut.thumbnail.unwrap_or(self.offset).clamp(self.offset,self.offset+self.source_len-1)
    }
    pub fn sequence_frame(&self,source:u32)->Option<u32>{
        let relative=source.checked_sub(self.offset)?;
        (relative<self.source_len).then(||self.start+relative)
    }
    pub fn end(&self)->u32{self.start+self.len-1}
    pub fn source_time(&self,frame:f32)->f32{
        self.offset as f32+(frame-self.start as f32).clamp(0.,(self.source_len-1) as f32)
    }
}
/// Use the same inclusive endpoints for the time ruler, mixer and exporter.
/// Keep the requested trim when a source is temporarily shortened or undone.
pub(crate) fn arrange(cuts:&[Cut],mut last:impl FnMut(u32)->Option<u32>)->Result<Vec<Span>>{
    let mut spans:Vec<Span>=Vec::with_capacity(cuts.len());
    for cut in cuts {
        let end=last(cut.scene).context("参照先のシーンがありません")?;
        let offset=cut.offset.min(end);
        let available=end-offset+1;
        let requested=cut.length.unwrap_or(available);
        let source_len=requested.min(available);
        let len=if cut.hold{requested}else{source_len};
        ensure!(len>0,"長さは1フレーム以上にしてください");
        let (start,blend)=spans.last().map_or((0,0),|p|{
            // Reserve at least one frame in each shot with no transition.
            let blend=cut.dissolve.min(p.len-p.blend-1).min(len-1);
            (p.end()+1-blend,blend)
        });
        ensure!(start.saturating_add(len-1)<=LIMIT,"シーケンスの長さが上限を超えています");
        spans.push(Span{cut:cut.clone(),start,offset,len,source_len,blend});
    }
    Ok(spans)
}
/// Include a second on either side of each transition, limited to the adjacent cuts.
pub(crate) fn context_range(spans:&[Span],index:usize)->(u32,u32){
    let cut=&spans[index];
    let start=index.checked_sub(1).map_or(cut.start,|i|cut.start.saturating_sub(30).max(spans[i].start));
    let end=spans.get(index+1).map_or(cut.end(),|next|cut.end().saturating_add(30).min(next.end()));
    (start,end)
}
pub(crate) fn locate(spans:&[Span],frame:f32)->Option<(usize,f32)>{
    let i=spans.partition_point(|s|s.start as f32<=frame).checked_sub(1)?;
    let s=&spans[i];
    let delta=frame-s.start as f32;
    if delta>=s.len as f32{return None}
    let weight=if s.blend>0{((delta+1.)/(s.blend+1) as f32).min(1.)}else{1.};
    Some((i,weight))
}
// Immutable inputs may be read by a running export while the project changes.
#[derive(Clone)]
pub(crate) struct Source {
    pub scene:Scene,
    pub job:Job,
    pub cache:Cache,
}
#[derive(Clone)]
pub(crate) struct Reel {
    pub spans:Vec<Span>,
    pub sources:BTreeMap<u32,Arc<Source>>,
}
impl std::fmt::Debug for Reel{
    fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result{
        f.debug_struct("Reel").field("shots",&self.spans.len()).finish()
    }
}
impl Document{
    pub(crate) fn is_sequence(&self)->bool{self.book.as_ref().is_some_and(|b|b.meta.active==0)}
    pub(crate) fn scene_slot(&self,id:u32)->Option<&Document>{
        let active=self.book.as_ref().map_or(1,|b|b.meta.active);
        if id==active {Some(self)}else{self.book.as_ref()?.parked.get(&id).map(Box::as_ref)}
    }
    pub(crate) fn spans(&self,cuts:&[Cut])->Result<Vec<Span>>{
        arrange(cuts,|id|self.scene_slot(id).map(|d|d.scene.end))
    }
    pub(crate) fn ensure_book(&mut self){
        if self.book.is_some(){return}
        let mut seq=Box::new(Document::new(crate::scene::blank(),None));
        seq.scene.width=self.scene.width;
        seq.scene.height=self.scene.height;
        seq.scene.end=self.scene.end;
        seq.last=self.scene.end;
        seq.output.width=self.output.width;
        seq.output.height=self.output.height;
        seq.output.fps=self.output.fps;
        seq.preview_hz=self.preview_hz;
        seq.orbit=None;
        seq.follow.start_in_camera_view=Some(true);
        seq.follow.explicit_output=true;
        self.book=Some(Box::new(Book{next_id:2,meta:Manifest::first(self.english_ui),
            parked:BTreeMap::from([(0,seq)]),modified:false}));
    }
    pub(crate) fn switch_slot(&mut self,id:u32)->Result<()>{
        self.ensure_book();
        let current=self.book.as_ref().unwrap();
        if current.meta.active==id{return Ok(())}
        ensure!(current.parked.contains_key(&id),"指定したシーンがありません");
        if id==0 {self.spans(&current.meta.edit.cuts)?;}
        ensure!(!self.has_drafts() && self.draft_count()==0,
            "未登録の変更をキーに登録するか、取り消してから切り替えてください");
        let mut book=self.book.take().unwrap();
        let mut next=book.parked.remove(&id).unwrap();
        self.output.reel=None;
        next.recovery_id=self.recovery_id;
        next.name.clone_from(&self.name);
        next.path.clone_from(&self.path);
        next.imported_project.clone_from(&self.imported_project);
        next.english_ui=self.english_ui;
        next.english_names=self.english_names;
        next.mmd_keys=self.mmd_keys;
        // The file cover belongs to the whole project, not to the active editor.
        next.cover=self.cover.take();
        std::mem::swap(self,&mut *next);
        book.parked.insert(book.meta.active,next);
        book.meta.active=id;
        if id!=0{book.meta.last_scene=id;}
        self.book=Some(book);
        self.refresh_sequence()
    }
    pub(crate) fn refresh_sequence(&mut self)->Result<()>{
        if !self.is_sequence(){return Ok(())}
        let book=self.book.as_ref().unwrap();
        let spans=self.spans(&book.meta.edit.cuts)?;
        let mut sources=BTreeMap::new();
        for s in &spans{
            let id=s.cut.scene;
            sources.entry(id).or_insert_with(||{
                if let Some(existing)=self.output.reel.as_ref().and_then(|r|r.sources.get(&id)){
                    return existing.clone()
                }
                let d=&book.parked[&id];
                Arc::new(Source{scene:d.scene.clone(),job:d.job(&crate::app::Cmd::RenderJob),cache:d.cache.clone()})
            });
        }
        let end=spans.last().map_or(0,Span::end);
        (self.start,self.last)=self.range_for_scene_end(end);
        self.scene.end=end;
        self.frame=self.frame.min(end);
        self.output.reel=Some(Arc::new(Reel{spans,sources}));
        self.orbit=None;
        self.follow.explicit_output=true;
        Ok(())
    }
}
