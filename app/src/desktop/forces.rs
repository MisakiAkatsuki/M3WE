use super::*;
use crate::ui::{dynamics_panel as bodies,direction::Kind};

#[derive(Deserialize)]
#[serde(tag="cmd",rename_all="camelCase")]
pub(super) enum Command {
    Options{seed:Option<i32>,hz:Option<u32>,floor:Option<bool>,during:Option<bool>},
    Restart, Reset, Range{start:u32,end:u32}, Thaw{range:(u32,u32)},
    Exclude{wind:bool,actor:Option<usize>},
    Direction{kind:String,vector:[f32;3]},
    Gravity{power:Option<f32>,noise:Option<bool>,amount:Option<f32>}, GravityReset,
    Wind{strength:Option<f32>,variation:Option<f32>,spread:Option<f32>},
    Key{wind:bool,remove:bool}, Gust, Seek{wind:bool,next:bool},
    Guides{mode:u8,links:bool},
    Bodies{index:Option<usize>}, BodyKey{enabled:bool}, NextBody{next:bool},
    SelectEnabled, Convert{scope:u8,method:u8}, Trace,
}

pub(super) fn data(d:&Document, mode:u8, links:bool)->Value{
    let o=&d.physics;
    let g=d.panel_gravity();
    let w=d.wind_at(d.frame);
    let models=d.scene.actors.iter().enumerate().filter(|(_,a)|a.accessory.is_empty()).map(|(i,a)|{
        let guid=a.model.actor_guid.as_ref();
        (i,guid.is_some_and(|id|o.forces.gravity_excluded.contains(id)),
          guid.is_some_and(|id|o.forces.wind_excluded.contains(id)),guid.is_some())
    }).collect::<Vec<_>>();
    let tracks=bodies::simulated(d).into_iter().map(|(id,t)|{
        let (here,off)=bodies::state_at(d,&t);
        (id,d.display_target(&t),bodies::marked(d,&t),here,off)
    }).collect::<Vec<_>>();
    json!({"seed":o.seed,"hz":o.hz,"floor":o.floor,"during":o.play_with_physics_keys,
        "frozen":d.cache.frozen(),"gpuFrozen":d.cache.gpu_frozen(),
        "physicsKeys":d.scene.actors.iter().any(|a|!a.motion.physics_off.is_empty()),
        "range":d.bake_interval(),"models":models,
        "gravity":{"vector":g.direction.to_array(),"power":g.acceleration,"noise":g.noise,"amount":g.noise_strength,
            "frames":o.gravity.iter().map(|k|k.frame).collect::<Vec<_>>()},
        "wind":{"vector":w.direction.to_array(),"power":w.strength,"variation":o.forces.variation,"spread":o.forces.spread,
            "frames":d.scene.wind.iter().map(|k|k.frame).collect::<Vec<_>>()},
        "bodies":tracks,"mode":mode,"links":links,"trace":d.tracing_visible_actor()})
}
pub(super) fn guide_paths(d:&Document,view:crate::scene::Camera,poses:&[crate::scene::Pose],
    size:glam::Vec2,mode:u8,links:bool)->[String;4]{
    use std::fmt::Write;
    let mut paths:[String;4]=Default::default();
    if mode==0{return paths}
    let at=|p|crate::ui::view_tools::project(view,p,size.x,size.y).filter(|p|p.is_finite());
    bodies::guides(d,mode,links,|i|{
        let pose=poses.get(i)?;
        Some((pose.joints.as_slice(),pose.orientations.as_slice()))
    },|slot,a,b|{
        if let (Some(a),Some(b))=(at(a),at(b)) && a.max(b).min_element()>=0. && a.min(b).cmple(size).all(){
            let _=write!(paths[slot],"M{:.1} {:.1}L{:.1} {:.1}",a.x,a.y,b.x,b.y);
        }
    });
    paths
}
impl Editor{
    pub(super) fn dynamics(&mut self,command:Command,version:String)->Result<()>{
        use Command::*;
        let d=&mut self.tabs[self.index];
        ensure!(d.version.to_string()==version,"対象の状態が変わりました。もう一度選択してください");
        match command{
            Options{seed,hz,floor,during}=>{
                ensure!(hz.is_none_or(|n|matches!(n,30|60|120)),"計算頻度を選び直してください");
                d.edit_physics(|o|{
                    if let Some(n)=hz{o.hz=n;}
                    if let Some(n)=seed{o.seed=n;}
                    if let Some(v)=floor{o.floor=v;}
                    if let Some(v)=during{o.play_with_physics_keys=v;}
                })
            }
            Restart=>{
                d.cache.reset_bodies(d.frame,d.version);
                if let Some(gpu)=self.gpu.as_mut(){gpu.reset_chains();}
            }
            Reset=>d.reset_physics(),
            Range{start,end}=>{
                ensure!(start<=end&&end<=d.scene.end,"作品の長さに収まる開始と終了を指定してください");
                d.freeze_range=Some((start,end));
            }
            Thaw{range}=>{
                ensure!(d.cache.frozen()==Some(range),"固定されている範囲が変わりました");
                d.cache.thaw();d.freeze_range=None;d.mark();
            }
            Exclude{wind,actor}=>d.exclude_force(if wind{Kind::Wind}else{Kind::Gravity},actor)?,
            Direction{kind,vector}=>{
                let v=glam::Vec3::from_array(vector);
                ensure!(v.is_finite()&&v.abs().max_element()<=1000.,"XYZは−1000〜1000の間で入力してください");
                let source=match kind.as_str(){"wind"=>Kind::Wind,"gravity"=>Kind::Gravity,
                    "light" if d.target==Target::Light=>Kind::Light,_=>anyhow::bail!("方向を指定する対象を選んでください")};
                d.set_world_direction(source,v);
            }
            Gravity{power,noise,amount}=>d.edit_panel_gravity(|g|{
                if let Some(value)=power{g.acceleration=value.clamp(0.,1000.);}
                if let Some(on)=noise{g.noise=on;}
                if let Some(value)=amount{g.noise_strength=value.clamp(0.,1000.);}
            }),
            GravityReset=>d.reset_gravity(),
            Wind{strength,variation,spread}=>{
                if let Some(value)=strength{d.edit_wind(false,|w|w.strength=value.clamp(0.,100.));}
                if spread.is_some()||variation.is_some(){
                    d.edit_physics(|o|{
                        if let Some(value)=variation{o.forces.variation=value.clamp(0.,100.);}
                        if let Some(value)=spread{o.forces.spread=value.clamp(0.,90.);}
                    })
                }
            }
            Key{wind,remove}=>match (wind,remove){
                (true,true) if Target::Wind.has_key(&d.scene,d.frame)=>d.wind_edit([],Some(d.frame)),
                (true,true)=>anyhow::bail!("現在位置に風のキーがありません"),
                (true,false)=>d.edit_wind(true,|_|{}),
                (false,true)=>d.gravity_key(false),
                (false,false)=>d.record_panel_gravity(),
            },
            Gust=>d.wind_gust()?,
            Seek{wind,next}=>{
                ensure!(!d.has_drafts(),"未登録のポーズを登録または取り消してください");
                let frame=if wind{
                    if next{d.scene.wind.iter().find(|k|k.frame>d.frame)}else{d.scene.wind.iter().rev().find(|k|k.frame<d.frame)}.map(|k|k.frame)
                }else{d.adjacent_gravity_frame(next)}.context("この方向にキーがありません")?;
                d.ruler_seek(frame);
            }
            Guides{mode,links}=>{
                if mode>0{d.follow.edit=false;d.restore_work_camera(None);}
                self.handles.body_mode=mode.min(2);
                self.handles.show_links=links;
            }
            Bodies{index}=>{
                let mut list=bodies::simulated(d).into_iter().filter(|(i,_)|index.is_none_or(|n|*i==n)).map(|(_,t)|t);
                let first=list.next().context("物理演算の対象ボーンがありません")?;
                d.follow.edit=false;d.restore_work_camera(None);
                d.choose_scene_row(first.clone());
                d.timeline.selected_rows=std::iter::once(first).chain(list).collect();
            }
            BodyKey{enabled}=>{bodies::register(d,enabled)?;}
            NextBody{next}=>{
                ensure!(!d.has_drafts(),"未登録のポーズを登録または取り消してください");
                d.ruler_seek(d.physics_change(if next{1}else{-1}).context("この方向に切り替えキーがありません")?);
            }
            SelectEnabled=>{
                let count=bodies::select_enabled(d)?;
                self.messages.push(if d.english_ui{format!("Selected {count} {} with physics enabled.",if count==1{"key"}else{"keys"})}else{format!("物理演算がオンのキーを {count} 個選択しました。")});
            }
            Convert{scope,method}=>{
                ensure!(scope<3&&method<3,"対象のキーと操作を選び直してください");
                let count=bodies::plan(d,&bodies::simulated(d),scope,method).apply(d)?;
                self.messages.push(if d.english_ui{format!("Updated the physics settings for {count} {}.",if count==1{"key"}else{"keys"})}else{format!("{count} 個のキーで物理演算の設定を変更しました。")});
            }
            Trace=>{ensure!(d.record_traced()?,"トレースするボーンを選んでください");}
        }
        Ok(())
    }
}
