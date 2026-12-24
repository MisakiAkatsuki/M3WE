//! Shared view-space samples used by the work view. Never add guides to output pixels.
use super::{Paths,Target,Duration,Document,Vec2,PointDrag,select_point,project,protected,layered,scene};
use serde_json::{json,Value};
use anyhow::{Result,Context,ensure};

impl Paths{
    pub(crate) fn configure(&mut self,radius:u32,ghost:u32,tip:bool,numbers:bool){
        self.radius=radius.min(60);
        self.ghost=ghost.min(10);
        self.tip=tip;
        self.numbers=numbers;
        if radius==0&&ghost==0{self.reset()}
    }
    pub(crate) fn view_lines(&mut self,d:&Document,view:scene::Camera,size:Vec2,editing:bool)->(Value,bool){
        if self.radius==0&&self.ghost==0 || d.hidden_in_work_view(d.actor){return (Value::Null,false)}
        let Some(actor)=d.scene.actors.get(d.actor).filter(|a|a.accessory.is_empty()&&!a.model.bones.is_empty())
            else{return (Value::Null,false)};
        let model=&actor.model;
        let bone=if let Target::Bone(slot,name)=&d.target&&*slot==d.actor{
            model.bones.iter().position(|b|b.name==*name)
        }else{None};
        let Some(complete)=self.prepare(d,bone,false,editing,Duration::from_millis(4)) else{return (Value::Null,false)};
        let screen=|world|project(view,world,size.x,size.y).filter(|p|p.is_finite()&&p.abs().max_element()<1_000_000.);
        let mut ghosts=vec![];
        for g in &self.neighbors{
            let projected=g.rig.iter().map(|j|screen(j.p)).collect::<Vec<_>>();
            let sparse=g.rig.len()>160;
            for (i,b) in model.bones.iter().enumerate(){
                let Some(a)=b.parent.and_then(|p|projected.get(p)).copied().flatten() else{continue};
                let Some(b)=projected.get(i).copied().flatten() else{continue};
                if a.max(b).min_element()<0. || !a.min(b).cmple(size).all()
                    ||a.distance_squared(b)<if sparse{64.}else{1.}{continue}
                ghosts.push((a.to_array(),b.to_array(),g.frame<d.frame,self.show_ghost_joint(sparse,i)));
            }
        }
        let mut points=vec![];
        if complete{
            for (&frame,sample) in &self.samples{
                if let Some(pos)=screen(sample.at){points.push((frame,pos.to_array(),sample.key,d.sel.contains(&frame)));}
            }
        }
        (json!({"past":d.frame,"points":points,"ghosts":ghosts,"numbers":self.numbers,
               "protected":protected(d)||layered(d)}),!complete&&!editing)
    }
    pub(crate) fn apply_point(&self,d:&mut Document,view:scene::Camera,height:f32,frame:u32,delta:Vec2)->Result<()>{
        ensure!(delta.is_finite()&&delta.abs().max_element()<100_000.,"移動量を確認してください");
        let sample=self.samples.get(&frame).filter(|s|s.key).context("軌跡のキーを選び直してください")?;
        ensure!(self.owner==Some((d.mcp_id,d.version,d.actor)) && d.target.has_key(&d.scene,frame),
                "軌跡を更新しました。操作をやり直してください");
        if delta.length_squared()<9.{
            select_point(d,frame);
        }else{
            ensure!(!protected(d)&&!layered(d),"未登録の編集を確定し、修正レイヤーを無効にしてから移動してください");
            let mut drag=PointDrag::begin(d,frame,sample.at,Vec2::ZERO,view,height)
                .context("このボーンは位置が固定されています。移動できるボーンを選択してください")?;
            select_point(d,frame);
            drag.update(delta);
            drag.finish(d);
        }
        Ok(())
    }
}
