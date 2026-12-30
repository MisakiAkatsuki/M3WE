//! Scene-local evaluation shared by the viewport, frame copy and movie writer.
//! Color buffers are premultiplied BGRA throughout, just like video plates.
use super::{Job,Surface};
use crate::{assembly::{Reel,Source,Span,locate},compositing::Stack,physics::Cache,scene};
use anyhow::{Context,Result,ensure};
use image::RgbaImage;
use std::sync::{Arc,Weak};

struct Slot {
    source:Weak<Source>,
    surface:Box<Surface>,
    simulation:Cache,
    effects:Arc<Stack>,
    size:(u32,u32),
    scale:u32,
}
#[derive(Default)]
pub(crate) struct Player {
    // A transition can only need two renderers. A reused shot shares its mesh
    // upload, including when the next cut references the same source.
    slots:Vec<Slot>,
    transparent:bool,
    registered_only:bool,
    last:Option<(Weak<Reel>,f32,u32,u32,RgbaImage)>,
    stamp:i64,
}
pub(super) fn combine(source:&Arc<Stack>,effects:&Arc<Stack>)->Arc<Stack>{
    if effects.is_empty(){return source.clone()}
    if source.is_empty(){return effects.clone()}
    let mut layers=effects.layers.clone();
    // A layer and its effects share the same ID space. Keep all source IDs
    // stable (including transition targets) and remap only the instance.
    let taken=source.layers.iter().flat_map(|l|std::iter::once(l.id).chain(l.effects.iter().map(|e|e.id)))
        .collect::<std::collections::HashSet<_>>();
    let mut available=(1..).filter(|id|!taken.contains(id));
    for layer in &mut layers{
        layer.id=available.next().unwrap();
        for effect in &mut layer.effects{effect.id=available.next().unwrap();}
        layer.join=None;
    }
    layers.extend_from_slice(&source.layers);
    Arc::new(Stack{preset:None,layers})
}
#[test]
fn scene_sequence_combine_keeps_layer_and_effect_ids_unique(){
    let stack:Arc<Stack>=serde_json::from_value(serde_json::json!({"layers":[
        {"id":2,"name":"色調","enabled":true,"start":0,"end":29,"target":-1,"mode":"normal",
          "opacity":{"value":100},"effects":[{"id":1,"kind":"blur","enabled":true,
            "params":{"radius":{"value":4},"mix":{"value":100}}}]}
    ]})).unwrap();
    let combined=combine(&stack,&stack);
    combined.validate(0).unwrap();
    assert_eq!(combined.layers.len(),2);
    assert_eq!(combined.layers[1],stack.layers[0]);
    combine(&Arc::default(),&stack).validate(0).unwrap();
}
impl Player {
    // Show the cut's own image even when its in point falls in a dissolve.
    // Reuse uploads within the visible batch, without touching the live player.
    pub(crate) fn cut_thumbnails(reel:&Reel,output:(u32,u32),ids:&[u32])->Vec<Option<String>>{
        let size=crate::project::thumbnail::fit(output,256);
        let mut player=Self{registered_only:true,..Default::default()};
        ids.iter().map(|id|{
            let span=reel.spans.iter().find(|s|s.cut.id==*id)?;
            let at=span.sequence_frame(span.thumbnail_frame())?;
            let mut pixels=player.source(reel,span,at as f32,size,1,output.1).ok()?;
            for pixel in pixels.chunks_exact_mut(4){pixel.swap(0,2);}
            crate::project::thumbnail::encode(RgbaImage::from_raw(size.0,size.1,pixels)?)
        }).collect()
    }

    pub(super) fn sample_renderers(&self) -> impl Iterator<Item=&crate::render::Renderer> {
        self.slots.iter().filter_map(|slot|slot.surface.renderer.as_ref())
    }

    // Retain at most the sources visible in the current frame. Keep the
    // upload stamp monotonic so the viewport cannot mistake a new image for
    // the previous one after eviction.
    pub(crate) fn trim_preview(&mut self, reel:Option<&Arc<Reel>>, frame:f32) {
        let Some(reel) = reel else {
            self.last = None;
            self.slots.clear();
            return;
        };
        if self.last.as_ref().is_some_and(|(p, f, ..)| p.as_ptr() != Arc::as_ptr(reel) || *f != frame) {
            self.last = None;
        }
        let Some((i, weight)) = locate(&reel.spans, frame) else {
            self.slots.clear();
            return;
        };
        let first = if i > 0 && weight < 1. { i - 1 } else { i };
        let size = self.last.as_ref().map(|(.., image)|image.dimensions());
        self.slots.retain(|slot| size.is_none_or(|current| current == slot.size)
            && reel.spans[first..=i].iter().any(|span| {
                reel.sources.get(&span.cut.scene).is_some_and(|s| slot.source.as_ptr() == Arc::as_ptr(s))
            }));
    }
    fn source(&mut self,reel:&Reel,span:&Span,frame:f32,size:(u32,u32),scale:u32,output_height:u32)->Result<Vec<u8>>{
        let source=reel.sources.get(&span.cut.scene).context("シーケンスの参照先がありません")?;
        let s=&source.scene;
        let job=&source.job;
        let effects=&span.cut.effects;
        let key=Arc::downgrade(source);
        let found=self.slots.iter().position(|slot|slot.source.ptr_eq(&key) && slot.size==size && slot.scale==scale
            && (slot.surface.renderer.is_some()||effects.is_empty()));
        let slot=if let Some(i)=found{
            self.slots.remove(i)
        }else{
            if self.slots.len()==2{self.slots.remove(0);}
            let mut j=job.clone();
            (j.width,j.height)=size;
            j.scale=scale;
            j.format=super::Format::Png;
            j.compositing=combine(&job.compositing,effects);
            j.reel=None;
            j.transparent=self.transparent;
            if self.transparent { j.use_plate=false; }
            let surface=Box::new(Surface::new(s,&j)?);
            Slot{source:key,surface,simulation:source.cache.clone(),effects:effects.clone(),size,scale}
        };
        self.slots.push(slot);
        let slot=self.slots.last_mut().unwrap();
        if !Arc::ptr_eq(&slot.effects,effects){
            if let Some(r)=&mut slot.surface.renderer{
                let stack=combine(&job.compositing,effects);
                stack.validate(s.actors.len())?;
                r.post.stack=stack;
            }
            slot.effects=effects.clone();
        }
        if let Some(r)=&mut slot.surface.renderer {
            r.post.output_height=output_height as f32;
        }
        let time=span.source_time(frame);
        let pose=if self.registered_only {
            let paused=crate::physics::Options{mode:crate::physics::Mode::Off,..Default::default()};
            slot.simulation.pose(s,time,job.version,&paused,false,false)
        } else {
            slot.simulation.pose(s,time,job.version,&job.physics,false,true)
        };
        let camera=scene::view_with_pose(s,time,&pose);
        slot.surface.prepare_shot(s,&pose,time);
        slot.surface.render(&pose,&camera,None,true,time)
    }
    pub(crate) fn image(&mut self,reel:&Arc<Reel>,frame:f32,size:(u32,u32),scale:u32,output_height:u32)->Result<(i64,&RgbaImage)>{
        let key=Arc::downgrade(reel);
        if !self.last.as_ref().is_some_and(|(p,f,k,h,image)|p.ptr_eq(&key)&&*f==frame&&*k==scale&&*h==output_height&&image.dimensions()==size){
            ensure!(super::valid_output_size(size.0 as u64*scale as u64,size.1 as u64*scale as u64),
                "シーケンスの描画サイズを確認してください");
            let bytes=if let Some((i,weight))=locate(&reel.spans,frame){
                let mut pixels=self.source(reel,&reel.spans[i],frame,size,scale,output_height)?;
                if i>0 && weight<1.{
                    let prior=self.source(reel,&reel.spans[i-1],frame,size,scale,output_height)?;
                    let w=(weight*256.).round() as u16;
                    for (to,from) in pixels.iter_mut().zip(prior){
                        *to=((u16::from(*to)*w+u16::from(from)*(256-w)+128)>>8) as u8;
                    }
                }
                pixels
            }else{
                [0,0,0,if self.transparent {0} else {255}].repeat(size.0 as usize*size.1 as usize)
            };
            let pixels=RgbaImage::from_raw(size.0,size.1,bytes).context("シーケンスの画素数が一致しません")?;
            self.stamp=self.stamp.wrapping_add(1);
            self.last=Some((key,frame,scale,output_height,pixels));
        }
        Ok((self.stamp,&self.last.as_ref().unwrap().4))
    }
}

#[cfg(test)]
#[test]
#[ignore = "requires a GPU adapter"]
fn trimming_preview_keeps_dissolve_and_fresh_upload_stamp() -> Result<()> {
    use crate::assembly::{Cut, arrange};
    let mut cuts = [Cut::new(1, 1), Cut::new(2, 2)];
    cuts[1].dissolve = 4;
    let reel = Arc::new(Reel {
        spans: arrange(&cuts, |_| Some(9))?,
        sources: [1, 2].into_iter().map(|id| (id, Arc::new(Source {
            scene: crate::test_scene::scene(),
            job: Job::default(),
            cache: Cache::default(),
        }))).collect(),
    });
    let mut preview = Player::default();
    let size = (320, 180);
    let (first, rgba) = preview.image(&reel, 7., size, 1, 1080)?;
    let expected = rgba.clone();
    preview.trim_preview(Some(&reel), 7.);
    assert_eq!(preview.slots.len(), 2);
    assert_eq!(preview.image(&reel, 7., size, 1, 1080)?.0, first);
    preview.image(&reel, 12., size, 1, 1080)?;
    preview.trim_preview(Some(&reel), 12.);
    assert_eq!(preview.slots.len(), 1);
    preview.trim_preview(None, 12.);
    assert!(preview.slots.is_empty() && preview.last.is_none());
    let (next, rgba) = preview.image(&reel, 7., size, 1, 1080)?;
    assert_ne!(next, first);
    assert_eq!(*rgba, expected);
    Ok(())
}

pub(crate) fn configure(job:&mut Job){
    job.use_plate=true;
    job.plate=None;
    job.still_plate=None;
    job.plate_visible=true;
    job.plate_base=[0,0];
    job.plate_x=0;job.plate_y=0;
    job.plate_opacity=1.;
    job.plate_scale=1.;
    job.plate_cover=false;
    job.plate_flip=false;
    job.background=[0,0,0];
}
pub(super) struct Pass{
    pub job:Job,
    pub player:Player,
}
impl Pass{
    pub fn new(j:&Job)->Option<Box<Self>>{
        j.reel.as_ref()?;
        let mut job=j.clone();
        configure(&mut job);
        let player=Player{transparent:j.transparent_reel(),..Default::default()};
        Some(Box::new(Self{job,player}))
    }
}
pub(crate) fn capture(scene:&crate::motion::Scene,job:&Job,frame:f32,size:(u32,u32))->Result<Vec<u8>>{
    capture_frame(scene,job,frame,size,false)
}
pub(crate) fn thumbnail(scene:&crate::motion::Scene,job:&Job,frame:f32,size:(u32,u32))->Result<Vec<u8>>{
    capture_frame(scene,job,frame,size,true)
}
fn capture_frame(scene:&crate::motion::Scene,job:&Job,frame:f32,size:(u32,u32),registered_only:bool)->Result<Vec<u8>>{
    let mut output=job.clone();
    (output.width,output.height)=size;
    output.scale=1;
    let mut surface=Surface::new(scene,&output)?;
    if let Some(pass)=&mut surface.assembly {pass.player.registered_only=registered_only;}
    surface.render(&[],&scene::view_with_pose(scene,frame,&[]),None,true,frame)
}
