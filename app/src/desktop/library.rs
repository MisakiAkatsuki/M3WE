//! The built-in blink and the user's own catalog live outside projects.
//! A preview is borrowed by the view only. It never inserts or mutes model keys.
use super::*;
use crate::{clips::{Placement,StudioClip,Lane,audition::Lens},presets::{self,Compatibility,Registration,Kind,Item}};

#[derive(Default)]
pub(super) struct Library {
    pub(super) open:bool,
    playback:Option<(Instant,Instant,u32)>,
    pub(super) busy:bool,
    items:Vec<Item>,
    focused:Option<usize>,
    generation:u64,
    pub(super) warning:Option<String>,
}

impl Library {
    pub(super) fn loaded_presets(&self)->Result<(u64,&[Item])>{
        ensure!(!self.busy,"プリセットの読み込みが終わってから操作してください");
        Ok((self.generation,&self.items))
    }
}

#[derive(Deserialize,Clone)]
pub(super) struct Apply {
    #[serde(default)] animate:bool,
    index:usize,
    generation:u64,
    actor:usize,
    gain:f32,
    duration:u32,
    anchor:u32,
    keep:Option<Vec<usize>>,
    sample:Option<u32>,
    lens:usize,
    link:bool,
    keys:bool,
    partial:bool,
}
#[derive(Deserialize)]
#[serde(tag="kind",rename_all="camelCase")]
pub(super) enum Control {
    Open, Close, Reload, Import, Confirm, Cancel,
    Register{source:String,name:String,actor:usize,clip:Option<String>},
    Edit{index:usize,generation:u64,linked:Option<usize>,name:String,tags:String,favorite:bool,anchor:u32,gain:f32,duration:u32},
    Remove{index:usize,generation:u64},
    BlinkTarget{name:String}, Stop,
    Select{index:usize,generation:u64},
    Preview{settings:Apply},Place{settings:Apply},Revise{index:usize,generation:u64,actor:usize,clip:String,linked:usize},
    CreateBlink{length:u32,closed:u32,gain:f32,name:String},
}
pub(super) struct ResultSet {
    items:Vec<Item>,
    select:Option<usize>,
    message:Option<String>,
}
enum Job {
    Load, Bookmark(bool), Save(Item), Edit(Item,Item), Delete(Item), Import(PathBuf)
}
impl Job {
    fn run(self,root:&Path,en:bool,previous_focus:Option<Item>)->Result<ResultSet>{
        let mut highlight=previous_focus;
        let mut message=None;
        match self {
            Self::Load=>{},
            Self::Bookmark(value)=>presets::save_blink_favorite(root,value)?,
            Self::Save(item)=>{
                let names=presets::list_in(root)?.into_iter().map(|p|p.name).collect();
                let item=presets::distinguish_new_item(item,&names)?;
                let saved=presets::write_item(root,&item,0)?;
                message=Some(if en{format!("Saved the preset “{}”.",saved.name)}else{format!("プリセット「{}」を登録しました。",saved.name)});
                highlight=Some(saved);
            }
            Self::Edit(previous,next)=>{previous.write_revision(&next)?;highlight=Some(next);}
            Self::Delete(item)=>item.remove_from_library()?,
            Self::Import(path)=>{
                let result=presets::import_into(&path,root)?;
                message=Some(result.message(en));
                highlight=result.items.first().cloned();
            }
        }
        let items=presets::list_in(root)?;
        let select=highlight.and_then(|saved|items.iter().position(|item|item.same_entry(&saved)));
        Ok(ResultSet{items,select,message})
    }
}

// Keep the proposed name and the availability of "selected keys" in sync
// with capture_from. The focused row can be empty in a multi-row selection.
fn key_span(d:&Document)->Option<(u32,u32)> {
    let eligible=|t:&Target| matches!(t,Target::Bone(a,_)|Target::Face(a,_) if *a==d.actor);
    if d.timeline.group.is_empty() {
        if !eligible(&d.target){return None}
        return Some((*d.sel.first()?,*d.sel.last()?));
    }
    let mut lo=u32::MAX;
    let mut hi=0;
    for (target,keys) in d.timeline.group.iter() {
        if !eligible(target){return None}
        if let (Some(a),Some(b))=(keys.first(),keys.last()){
            lo=lo.min(*a);
            hi=hi.max(*b);
        }
    }
    (hi>=lo).then_some((lo,hi))
}

impl Editor {
    fn update_registered(&mut self,item:Item,next:Item,expected:usize)->Result<()>{
        ensure!(!self.library.busy,"プリセットの更新中です");
        let d=self.dm();
        ensure!(item.linked_placements(d).count()==expected,"リンク数が変わりました。更新先を確認してください");
        ensure!(!d.has_clip_draft(),"編集中のクリップを反映するか、元に戻してから更新してください");
        let source=next.source_clip().context("プリセットの登録元が見つかりません")?;
        let link=item.link_id().context("リンク元を選んでください")?;
        // The same transaction as replacing the source from a selected clip.
        // Keep each placement's timing and gain, and persist only after validation.
        if let Err(n)=d.revise_linked(link,source,false,||item.write_revision(&next))?{
            anyhow::bail!("{n} 個のキーに重なるため、更新を中止しました")
        }
        self.queue_catalog(Job::Load)
    }
    fn queue_catalog(&mut self,job:Job)->Result<()>{
        ensure!(!self.library.busy,"プリセットの更新中です");
        let dir=stage::Prefs::path()?.with_file_name("presets");
        let tx=self.tx.clone();
        let en=self.prefs.english();
        let focus=self.library.focused.and_then(|i|self.library.items.get(i)).cloned();
        std::thread::Builder::new().name("M3WE library".into()).spawn(move||{
            let _=tx.send(Mail::Catalog(job.run(&dir,en,focus)));
        })?;
        self.library.busy=true;
        Ok(())
    }
    pub(super) fn catalog_result(&mut self,result:Result<ResultSet>){
        let lib=&mut self.library;
        lib.busy=false;
        match result {
            Ok(next)=>{
                lib.generation=lib.generation.wrapping_add(1);
                lib.focused=next.select.filter(|&n|n<next.items.len()).or((!next.items.is_empty()).then_some(0));
                lib.items=next.items;
                if let Some(message)=next.message{self.messages.push(message);}
            }
            Err(e)=>self.messages.push(format!("{e:#}")),
        }
        self.send_state();
    }
    fn library_item(&self,index:usize,generation:u64)->Result<Item>{
        let lib=&self.library;
        ensure!(!lib.busy&&lib.open&&generation==lib.generation,"一覧から選択し直してください");
        lib.items.get(index).cloned().context("プリセットを選択してください")
    }
    pub(super) fn library_data(&self)->Value{
        let lib=&self.library;
        if !lib.open{return Value::Null}
        let d=self.d();
        let compatibility=Compatibility::new(d);
        let items=lib.items.iter().enumerate().map(|(i,item)|{
            let fit=compatibility.fit(item);
            let (lo,_,anchor)=item.span();
            json!({"index":i,"name":item.name,"summary":item.summary,"model":item.model(),"favorite":item.favorite(),
                "kind":item.kind(),"tags":item.tags(),"duration":item.duration(),"anchor":anchor.saturating_sub(lo),
                "gain":item.original_gain(),"match":fit.matched(),"missing":fit.unmatched,"count":fit.total,
                "editable":item.can_update(),"source":item.link_id(),"blink":item.source_clip().is_some_and(presets::is_blink),
                "face":item.in_category(Some(Kind::Face),false)})
        }).collect::<Vec<_>>();
        let lanes=lib.focused.and_then(|i|lib.items.get(i)).and_then(|item|item.clip_for(d,1.,1.,true).ok())
            .map(|c|c.lanes.iter().enumerate().map(|(i,lane)|{
                let row=presets::PlotRow::from_lane(lane,c.gain);
                json!({"id":i,"name":row.name,"face":row.axis.is_none(),"count":row.count,
                    "points":row.samples.iter().map(|&(f,v)|(f,row.fraction(v))).collect::<Vec<_>>()})
            }).collect::<Vec<_>>());
        let linked=lib.focused.and_then(|i|lib.items.get(i)).map_or(0,|p|p.linked_placements(d).count());
        json!({"linked":linked,"keySpan":key_span(d),"items":items, "generation":lib.generation,"selected":lib.focused,
            "pending":lib.busy,"lanes":lanes,"warning":lib.warning,
            "blink":compatibility.blink_target(),"eyes":compatibility.eyes().map(|(_,n)|n).collect::<Vec<_>>(),
            "playing":lib.playback.is_some(),
            "preview":d.clip_state.audition.library.as_ref().and(d.clip_state.preview)})
    }
    // Retiming can round key times. Sample the same resolved, stretched lane as
    // the audition, keeping the project playhead and the preset selection intact.
    pub(super) fn preset_trace(&self,index:usize,generation:u64,actor:usize,lane:usize,duration:u32,gain:f32)->Result<Value>{
        let d=self.d();
        if d.actor!=actor || self.library.focused!=Some(index){return Ok(Value::Null)}
        let mut item=self.library_item(index,generation)?;
        ensure!(duration<=1_000_000 && (0.0..=10.).contains(&gain),"長さと強さを確認してください");
        if duration!=item.duration(){
            ensure!(item.duration()>0&&duration>0,"長さは1 F以上で指定してください");
            item.trial_duration=Some(duration);
        }
        let clip=item.clip_for(d,1.,1.,true)?;
        let lane=clip.lanes.get(lane).context("トラックを選択してください")?;
        let row=presets::PlotRow::from_lane(lane,gain);
        let sample=|at:u32|match lane{
            Lane::Face{keys,..}=>(crate::scene::face(keys,at as f32)*gain).clamp(0.,1.),
            Lane::Bone{keys,..}=>{
                let (pos,rot)=crate::scene::bone(keys,at as f32);
                let axis=row.axis.unwrap_or(0);
                if axis<3{pos[axis]*gain}else{
                    let q=glam::Quat::IDENTITY.slerp(rot,gain).normalize();
                    crate::scene::angles(q)[axis-3].to_degrees()
                }
            }
        };
        // Include short peaks, even in a long motion. For ordinary presets we
        // keep every frame so dragging on the chart yields an exact readout.
        let count=duration.min(1024);
        let mut times=(0..=count).map(|i|i*duration/count.max(1)).collect::<Vec<_>>();
        if count<duration{
            times.extend(row.samples.iter().map(|p|p.0));
            times.sort_unstable();
            times.dedup();
        }
        let points=times.into_iter().map(|f|(f,sample(f))).collect::<Vec<_>>();
        Ok(json!({"axis":row.axis,"name":row.name,"points":points}))
    }
    pub(super) fn preset_wait(&self)->Option<Duration>{
        self.library.playback.map(|(_,when,_)|when.saturating_duration_since(Instant::now()))
    }
    pub(super) fn tick_preset(&mut self)->Result<()>{
        if let Some((start,_,length))=self.library.playback{
            let frame=((start.elapsed().as_secs_f64()*30.) as u32).min(length);
            self.dm().clip_state.preview=Some(frame);
            self.library.playback=(frame<length).then(||(start,start+Duration::from_secs_f64((frame+1) as f64/30.),length));
            self.display_current()?;
            let _=self.window.emit("library-clock",frame);
            if frame==length{self.send_state();}
        }
        Ok(())
    }
    pub(super) fn end_library_preview(&mut self){
        self.library.playback=None;
        let state=&mut self.dm().clip_state;
        if state.audition.library.is_some(){
            state.preview=None;
            state.audition=Default::default();
        }
    }

    fn prepare_pick(&self,p:&Apply)->Result<StudioClip>{
        let d=self.d();
        ensure!(p.actor==d.actor,"対象のモデルを確認してください");
        let mut item=self.library_item(p.index,p.generation)?;
        ensure!(p.duration<=1_000_000&&p.anchor<=p.duration&&p.gain.is_finite()&&(0.0..=10.).contains(&p.gain),"長さ、基準位置、強さを確認してください");
        if item.duration()!=p.duration{
            ensure!(item.duration()>0&&p.duration>0,"長さは1 F以上で指定してください");
            item.trial_duration=Some(p.duration);
        }
        let compat=Compatibility::new(d);
        let clip_lanes=compat.fit(&item);
        ensure!(p.partial||clip_lanes.unmatched.is_empty(),"対象のモーフ・ボーンが不足しています。対応するトラックだけを選択してください");
        let mut clip=item.clip_for(d,1.,1.,p.partial)?;
        if let Some(indices)=&p.keep{
            ensure!(p.partial,"一部だけの適用を有効にしてください");
            let mut keep=vec![false;clip.lanes.len()];
            for &i in indices{*keep.get_mut(i).context("対象のトラックを確認してください")?=true;}
            let mut it=keep.into_iter();
            clip.lanes.retain(|_|it.next()==Some(true));
            ensure!(!clip.lanes.is_empty(),"適用するトラックを選んでください");
            clip.lyrics=None;
        }
        clip.anchor=p.anchor;
        clip.set_gain(p.gain);
        clip.validate()?;
        Ok(clip)
    }
    fn place_preset(&mut self,p:Apply,preview:bool)->Result<()>{
        let mut clip=self.prepare_pick(&p)?;
        ensure!(!self.d().has_drafts()&&!self.d().shelf_preview_active(),"未登録の変更を登録するか取り消してください");
        if preview{
            let lens=match p.lens{0=>Lens::Face,1=>Lens::Body,_=>Lens::Scene};
            let requested=p.sample.unwrap_or(clip.anchor).min(clip.duration);
            let first=if p.animate&&requested==clip.duration{0}else{requested};
            self.library.playback=(p.animate&&clip.duration>0).then(||{
                let now=Instant::now();
                let start=now-Duration::from_secs_f64(f64::from(first)/30.);
                (start,now+Duration::from_secs_f64(1./30.),clip.duration)
            });
            let state=&mut self.dm().clip_state;
            state.preview=Some(first);
            state.audition.library=Some((p.index,clip));
            state.audition.lens=lens;
            return Ok(())
        }
        ensure!(!p.link||!p.partial,"部分適用ではプリセットへのリンクを外してください");
        let placement=if p.keys{Placement::Keys}else if p.link{Placement::Linked}else{Placement::Independent};
        if !p.keys&&!clip.envelope&&clip.lyrics.is_none(){clip.layer=Some(Default::default());}
        self.end_library_preview();
        let d=self.dm();
        ensure!(d.clip_state.conflict.is_none(),"前のクリップの配置を確認してください");
        if let Some(conflicts)=d.place_library_clip(clip,placement,false)?{
            self.library.warning=Some(if self.prefs.english(){format!("Replace {conflicts} existing keys?")}else{format!("同じ位置にある {conflicts} 個のキーを置き換えますか？")});
        }else{
            self.library.warning=None;
            self.library.open=false;
        }
        Ok(())
    }
    pub(super) fn library_command(&mut self,op:Control)->Result<()> {
        use Control::*;
        if self.library.warning.is_some(){
            ensure!(matches!(op,Confirm|Cancel|Close),"配置を確認してください");
        }
        match op {
            Open=>{
                self.leave_shelf();
                self.library.open=true;
                if !self.library.busy&&self.library.items.is_empty(){self.queue_catalog(Job::Load)?;}
            }
            Close|Cancel|Confirm=>{
                if self.library.warning.take().is_some(){
                    self.dm().clip_action_inner(if matches!(op,Confirm){crate::clips::Action::Confirm}else{crate::clips::Action::Cancel})?;
                }
                self.end_library_preview();
                self.library.open=matches!(op,Cancel);
            }
            Stop=>self.end_library_preview(),
            Reload=>{self.end_library_preview();self.queue_catalog(Job::Load)?;}
            Select{index,generation}=>{
                self.library_item(index,generation)?;
                self.end_library_preview();
                self.library.focused=Some(index);
            }
            Import=>{
                if let Some(path)=self.picker(self.d(),"preset")
                    .add_filter("M3WE / VMD / VPD",&["m3preset","vmd","vpd","json"]).pick_file(){
                    self.picked("preset",&path);
                    self.end_library_preview();
                    self.queue_catalog(Job::Import(path))?;
                }
            }
            BlinkTarget{name}=>{self.end_library_preview();self.dm().assign_blink_target(&name)?;}
            Register{source,name,actor,clip}=>{
                ensure!(self.d().actor==actor,"登録するモデルが変わりました。対象を確認してください");
                self.end_library_preview();
                let d=self.d();
                let item=match source.as_str(){
                    "pose"=>Registration::from_pose(d)?,
                    "clip"=>{
                        let chosen=Registration::selected_clip(d).context("登録するクリップを選択してください")?;
                        ensure!(Some(&chosen.id)==clip.as_ref(),"登録するクリップが変わりました。選択し直してください");
                        Registration::from_selected_clip(d)?
                    },
                    "selection"=>Registration::from_selection(d)?,
                    "expression"=>Registration::Model(Kind::Face),
                    "eyes"=>Registration::Model(Kind::Eyes),
                    "current"=>Registration::Model(Kind::Pose),
                    _=>anyhow::bail!("登録する内容を選んでください")
                }.finish(d,&name)?;
                self.queue_catalog(Job::Save(item))?;
            }
            Preview{settings}=>self.place_preset(settings,true)?,
            Place{settings}=>self.place_preset(settings,false)?,
            Edit{index,generation,linked,name,tags,favorite,anchor,gain,duration}=>{
                let item=self.library_item(index,generation)?;
                self.end_library_preview();
                if item.source_clip().is_some_and(presets::is_blink){
                    self.queue_catalog(Job::Bookmark(favorite))?;
                }else{
                    let next=item.properties(&name,&tags,favorite,anchor,gain,duration)?;
                    if item.source_clip()!=next.source_clip(){
                        let count=item.linked_placements(self.d()).count();
                        ensure!(linked==Some(count),"リンク数が変わりました。更新先を確認してください");
                        if count>0{
                            self.update_registered(item,next,count)?;
                        }else{
                            self.queue_catalog(Job::Edit(item,next))?;
                        }
                    }else{
                        self.queue_catalog(Job::Edit(item,next))?;
                    }
                }
            }
            Remove{index,generation}=>{
                let item=self.library_item(index,generation)?;
                self.end_library_preview();
                self.queue_catalog(Job::Delete(item))?;
            }
            Revise{index,generation,actor,clip:id,linked}=>{
                let item=self.library_item(index,generation)?;
                self.end_library_preview();
                let d=self.dm();
                let clip=Registration::selected_clip(d)
                    .filter(|c|c.id==id&&actor==d.actor).context("更新元のクリップが変わりました。選択し直してください")?.clone();
                let next=item.revision(d,clip)?;
                self.update_registered(item,next,linked)?;
            }
            CreateBlink{length,closed,gain,name}=>{
                let d=self.d();
                let compatibility=Compatibility::new(d);
                let morph=compatibility.blink_target().context("まばたきのモーフを選択してください")?;
                let name=name.trim();
                ensure!(!name.is_empty()&&name.len()<4096&&!name.chars().any(char::is_control),"名前を確認してください");
                ensure!((2..=10000).contains(&length)&&closed>=1&&closed<length&&(0.0..=1.).contains(&gain),"まばたきの長さと強さを確認してください");
                let mut clip=presets::blink()?.clip_for(d,1.,1.,false)?;
                clip.id=crate::clips::id();
                clip.name=name.into();
                clip.anchor=closed;
                clip.duration=length;
                clip.start=0;
                let mut points=vec![(0,0.),(closed,gain)];
                if closed+1<length{points.push((closed+1,gain));}
                points.push((length,0.));
                clip.lanes=vec![Lane::Face{name:morph.into(),keys:points.into_iter().map(|(frame,value)|crate::motion::FaceKey{frame,value}).collect()}];
                self.queue_catalog(Job::Save(presets::from_clip(clip,d.scene.actors[d.actor].model.name.clone(),"目 まばたき".into(),false)?))?;
            }
        }
        Ok(())
    }
}


// Each model owns a scratch list in the document. Only Preset writes to disk.
#[derive(Deserialize)]
#[serde(tag="kind",rename_all="camelCase")]
pub(super) enum Scratch {
    Open, Close, Stop, Preset, Tween, Store { name:String },
    Scope { selected:bool }, Weight { value:u16 }, Pick { index:usize,name:String },
    Step { by:i32 }, Remove, Restore, Apply,
}

impl Editor {
    pub(super) fn leave_shelf(&mut self){
        let shelf=&mut self.dm().clip_state.shelf;
        shelf.cancel_preview();
        shelf.open=false;
    }

    pub(super) fn scratch_data(&self)->Value{
        let d=self.d();
        if !d.clip_state.shelf.open {return Value::Null}
        let bank=d.shelf_slots();
        let entries=bank.into_iter().flat_map(|b|&b.items)
            .map(|v|json!([v.name,v.frame,v.bones.len()])).collect::<Vec<_>>();
        let saved=bank.and_then(|b|b.items.get(b.selected));
        let names=saved.into_iter().flat_map(|p|p.bones.keys()).collect::<Vec<_>>();
        json!({
            "entries":entries,"at":d.frame,"names":names,
            "index":bank.map_or(0,|b|b.selected),"selection":d.shelf_selection().len(),
            "deleted":bank.and_then(|b|b.last_deleted()).map(|(pose,_)|&pose.name),
            "subset":bank.is_some_and(|b|b.selected_only),"count":d.shelf_target_count(),
            "weight":d.shelf_weight(),"tween":d.tweening(),"preview":d.shelf_preview_active(),
            "writing":self.library.busy,
        })
    }

    pub(super) fn scratch(&mut self,actor:usize,at:u32,version:String,current:Option<String>,op:Scratch)->Result<()>{
        use crate::clips::{Action::Shelf,pose_shelf::Command as Cmd};
        use Scratch::*;
        if matches!(op,Close) {self.leave_shelf();return Ok(())}
        let d=self.d();
        ensure!(d.actor==actor && d.scene.actors.get(actor).is_some_and(|a|a.accessory.is_empty()),
            "ポーズを編集するモデルを選んでください");
        if matches!(op,Open){
            ensure!(!self.expression,"キー一覧でボーンを選んでください");
            self.library.open=false;
            if !self.d().clip_state.shelf.open {self.dm().clip_action_inner(Shelf(Cmd::Toggle))?;}
            return Ok(())
        }
        ensure!(d.clip_state.shelf.open,"一時ポーズを開いてください");
        if matches!(op,Stop) {self.dm().clip_state.shelf.cancel_preview();return Ok(())}
        let bank=d.shelf_slots();
        let active=bank.and_then(|s|s.items.get(s.selected)).map(|v|v.name.as_str());
        ensure!(d.frame==at && d.version.to_string()==version && active==current.as_deref(),
            "時刻か選択内容が変わりました。ポーズを確認してください");
        if matches!(op,Preset){return self.queue_catalog(Job::Save(d.shelf_preset()?))}
        let cmd=match op{
            Store{name}=>{
                ensure!(name.chars().count()<=120 && !name.chars().any(char::is_control),"ポーズ名を120文字以内で入力してください");
                self.dm().clip_state.shelf.name=name;
                Cmd::Store
            }
            Scope{selected}=>Cmd::Scope(selected),
            Pick{index,name}=>{
                ensure!(bank.and_then(|s|s.items.get(index)).is_some_and(|p|p.name==name),
                    "ポーズが変わりました。一覧から選び直してください");
                Cmd::Select(index)
            }
            Step{by}=>Cmd::Step(by.signum()),
            Weight{value}=>Cmd::Weight(value),
            Remove=>Cmd::Remove,
            Restore=>Cmd::Restore,
            Apply=>Cmd::Commit,
            Tween=>Cmd::Tween(true),
            Close|Open|Stop|Preset=>unreachable!()
        };
        let count=self.d().shelf_target_count();
        let msg=self.dm().clip_action_inner(Shelf(cmd))?;
        if !msg.is_empty(){
            self.messages.push(if self.prefs.english(){match cmd{
                Cmd::Store=>"Stored a temporary pose for this model.".into(),
                Cmd::Commit if self.d().draft.manual=>format!("Applied the pose to {count} {}. Record the keys to keep the changes.",if count==1{"bone"}else{"bones"}),
                Cmd::Commit=>format!("Recorded keys for {count} {} at frame {at}.",if count==1{"bone"}else{"bones"}),
                _=>msg
            }}else{msg});
        }
        Ok(())
    }
}
