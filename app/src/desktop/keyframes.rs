use super::*;
use crate::{clips::{Action as C, ClipField,timeline::Item},sheet::Group,track::Channel,edit::Selection};

#[derive(Deserialize)]
#[serde(tag="kind",rename_all="camelCase")]
pub(super) enum Control {
    Create,Select,Toggle,Remove,Detach,Unlink,Duplicate,Jump,Confirm,Cancel,
    Position{start:u32,end:u32},Gain{amount:f32},
    Rename{name:String},
    Blend{head:u32,tail:u32,smooth:bool},
}

pub(super) fn clips(d:&Document)->Value {
    let state=&d.clip_state;
    json!({"index":state.current,"lane":state.selected_lane,
        "conflict":state.conflict.as_ref().map(|v|v.count),
        "entries":d.clips.iter().enumerate().filter(|(_,c)|c.actor==d.actor).map(|(index,c)|json!({
            "index":index,"id":c.id,"name":c.name,"actor":c.actor,"start":c.start,"end":c.end(),"gain":c.gain,
            "muted":c.muted(),"layer":c.layer.is_some(),"text":c.text,"linked":c.link.is_some(),
            "blend":c.layer.as_ref().map(|l|l.blend).unwrap_or_default(),
            "lanes":c.lanes.iter().map(|l|{
                let target=l.target(c.actor);
                json!({"target":target,"name":d.display_target(&target),"keys":(0..l.len()).filter_map(|i|l.frame(i)).collect::<Vec<_>>()})
            }).collect::<Vec<_>>()
        })).collect::<Vec<_>>()})
}
pub(super) fn clip(d:&mut Document,id:Option<String>,lane:Option<usize>,cmd:Control)->Result<String> {
    let (action,notice)=match cmd {
        Control::Create=>(C::MakeMotion,true),
        Control::Confirm=>(C::Confirm,false),
        Control::Cancel=>(C::Cancel,false),
        _=>{
            let index=d.clips.iter().position(|c|Some(&c.id)==id.as_ref()&&c.actor==d.actor)
                .context("クリップの対象が変わりました")?;
            let item=Item{index,lane:lane.unwrap_or_default()};
            if d.clip_state.current!=Some(index)||d.clip_state.selected_lane!=item.lane{
                d.pick_clip_track(item,None)?;
            }
            match cmd{
                Control::Position{start,end}=>{
                    d.retime_clip_track(item,start,end)?;
                    return Ok(String::new());
                }
                Control::Blend{head,tail,smooth}=>{
                    d.configure_blend(index,crate::clips::layers::Blend{head,tail,smooth})?;
                    return Ok(String::new());
                }
                Control::Gain{amount}=>{
                    d.clip_action_inner(C::SetClip(ClipField::Gain,amount))?;
                    (C::TrackEdit,false)
                }
                Control::Rename{name}=>{
                    let name=name.trim();
                    ensure!(!name.is_empty()&&!name.chars().any(char::is_control)&&name.chars().count()<=120,"名前は1〜120文字で指定してください");
                    d.clip_state.name=name.to_owned();
                    d.clip_state.draft.as_mut().context("クリップを選択してください")?.name=name.to_owned();
                    (C::TrackEdit,false)
                }
                Control::Select=>return Ok(String::new()),
                Control::Toggle=>(C::ToggleMotion,false),Control::Remove=>(C::RemoveClip,true),
                Control::Detach=>(C::Detach,true),Control::Unlink=>(C::Unlink,true),
                Control::Duplicate=>(C::Duplicate,false),Control::Jump=>(C::Jump,false),
                _=>unreachable!(),
            }
        }
    };
    let result=d.clip_action_inner(action)?;
    Ok(if notice{result}else{String::new()})
}
pub(super) fn layer_graph(d:&Document)->Value{
    fn encode<K:Channel>(track:&crate::clips::layers::Track<K>)->Value{
        fn key<K:Channel>(k:&K)->Value{
            json!({"f":k.frame(),"v":k.components(),"curves":k.clone().curves_mut()})
        }
        json!({"base":track.base.iter().map(key).collect::<Vec<_>>(),
            "spans":track.spans.iter().map(|s|json!({"lo":s.lo,"hi":s.hi,"base":s.editing_base,
                "keys":s.keys.iter().map(key).collect::<Vec<_>>() })).collect::<Vec<_>>()})
    }
    match (d.overlay_tracks(&d.target),&d.target){
        (Some(o),Target::Bone(_,n))=>encode(&o.bones[n]),
        (Some(o),Target::Face(_,n))=>encode(&o.faces[n]),
        _=>Value::Null
    }
}
#[derive(Deserialize)]
#[serde(untagged)]
pub(super) enum Row {
    Property(Target),
    Event(crate::sheet::control::Lane),
}
#[derive(Deserialize)]
pub(super) struct Pick {
    target:Row, frames:Selection, base:Option<bool>, #[serde(default)] remove:bool,
}
pub(super) fn pick(d:&mut Document,items:Vec<Pick>,add:bool)->Result<()>{
    let mut group=if add{d.current_keys()}else{Group::default()};
    let mut events=if add{d.event_selection()}else{Default::default()};
    let mut target=None;
    let mut focus=None;
    let mut sources=std::collections::BTreeMap::new();
    for item in &items {
        match item.target {
            Row::Event(lane) => d.check_event_row(lane)?,
            Row::Property(ref track) => {
                super::commands::check_target(d,track)?;
                if let Some(base)=item.base && !item.frames.is_empty() {
                    ensure!(*sources.entry(track).or_insert(base)==base,
                        "同じトラックのクリップと元の動きは別々に選択してください");
                }
            }
        }
    }
    for item in items{
        if item.frames.is_empty(){continue}
        match item.target {
            Row::Event(lane)=>{
                if target.is_none(){focus.get_or_insert(lane);}
                let selected=events.entry(lane).or_default();
                if item.remove{selected.retain(|frame|!item.frames.contains(frame))}
                else{selected.extend(item.frames)}
            }
            Row::Property(track)=>{
                if let Some(base)=item.base{
                    // A frame alone cannot identify both an original and its
                    // covering key. Keep previous picks only outside changed spans.
                    if let Some(previous)=group.get_mut(&track){
                        for band in d.clip_bands(&track).into_iter().filter(|b|b.editing_base!=base){
                            previous.retain(|f|*f<band.lo||*f>band.hi);
                        }
                    }
                    d.edit_motion_source(&track,base)?;
                }
                let valid=track.frames_in(&d.scene,0,d.scene.end).1;
                let mut frames=item.frames;
                frames.retain(|f|valid.binary_search(f).is_ok());
                if frames.is_empty(){continue}
                target.get_or_insert_with(||track.clone());
                let selected=group.entry(track).or_default();
                if item.remove{selected.retain(|frame|!frames.contains(frame))}
                else{selected.extend(frames)}
            }
        }
    }
    if let Some(t)=target&&t!=d.target{d.choose_scene_row(t)}
    d.set_group(group);
    d.finish_event_selection(focus,events);
    Ok(())
}
pub(super) fn move_by(d:&mut Document,delta:i32)->Result<()>{
    if delta!=0{d.nudge_selection(delta)?}
    Ok(())
}
#[derive(Deserialize)]
#[serde(tag="kind",rename_all="camelCase")]
pub(super) enum Change {
    Set{curve:[u8;4]}, Adjust{value:[Option<u8>;4]}, Reverse,
    Paste{source:[Option<[u8;4]>;6],fallback:[u8;4]}
}
fn valid(c:[u8;4])->bool{c.into_iter().all(|v|v<=127)}
pub(super) fn ease(d:&mut Document,change:Change,axes:Vec<usize>)->Result<()>{
    d.check_curve_axis()?;
    let mut mask=0u8;
    for axis in axes{
        mask|=1<<d.target.curve_lane(axis).context("補間を調整できる軸を選択してください")?;
    }
    ensure!(mask!=0,"補間の軸を選択してください");
    ensure!(d.target.curve_segment(&d.scene,d.frame,&d.sel).is_some(),"補間する区間には2つ以上のキーが必要です");
    match change{
        Change::Set{curve}=>{
            ensure!(valid(curve),"制御点の座標は0〜127で指定してください");
            d.transform_curves(mask,|_,_|curve);
        }
        Change::Adjust{value}=>{
            ensure!(value.iter().flatten().all(|v|*v<=127),"制御点の座標は0〜127で指定してください");
            d.transform_curves(mask,|_,mut curve|{
                for (slot,v) in curve.iter_mut().zip(value){if let Some(v)=v{*slot=v;}}
                curve
            });
        }
        Change::Reverse=>d.transform_curves(mask,|_,c|[c[2],c[3],c[0],c[1]].map(|v|127u8.saturating_sub(v))),
        Change::Paste{source,fallback}=>{
            ensure!(valid(fallback)&&source.iter().flatten().copied().all(valid),"貼り付ける曲線が不正です");
            d.transform_curves(mask,|lane,_|source[lane].unwrap_or(fallback));
        }
    }
    Ok(())
}
pub(super) fn save_curve(prefs:&mut stage::Prefs,name:String,curve:Option<[u8;4]>,expected:Option<[u8;4]>)->Result<()>{
    let name=name.trim();
    ensure!(!name.is_empty()&&name.chars().count()<=48&&!name.chars().any(char::is_control),"名前は1〜48文字で指定してください");
    let mut next=prefs.clone();
    ensure!(next.curves.get(name).copied()==expected,"プリセットが更新されています。選び直してください");
    if let Some(curve)=curve{
        ensure!(valid(curve),"制御点の座標は0〜127で指定してください");
        next.curves.insert(name.to_owned(),curve);
    }else{
        next.curves.remove(name).context("補間プリセットが見つかりません")?;
    }
    next.save()?;
    *prefs=next;
    Ok(())
}


// Match the displayed gradients to the same curve and quaternion evaluator
// that playback uses. Work is bounded by viewport width and visible keys.
// Keep the base channel and each overlay separate, including coincident keys.
#[derive(Deserialize)]
#[serde(rename_all="camelCase")]
pub(super) enum Compare { Store,Previous,Visibility,Clear }

pub(super) fn reference(d:&mut Document,kind:Compare)->Result<()> {
    use Compare::*;
    match kind {
        Clear=>{
            d.timeline.reference=None;
            d.timeline.reference_caption.clear();
        }
        Visibility=>d.timeline.hide_reference=!d.timeline.hide_reference,
        Store|Previous=>{
            let before=matches!(kind,Previous);
            let keys=if before {
                let note=if d.english_ui{"Select a track that changed in the last edit."}else{"直前に編集したトラックを選択してください。"};
                let edit=d.undo.last().and_then(|e|e.tracks()).context(note)?;
                let (_,keys)=edit.channels.iter().find(|(t,_)|*t==d.target).context(note)?;
                use crate::track::Keys;
                let changed=match (&d.target,keys) {
                    (Target::Bone(i,n),Keys::Bone(v))=>d.scene.actors.get(*i).and_then(|a|a.motion.bones.get(n))!=Some(v),
                    (Target::Face(i,n),Keys::Face(v))=>d.scene.actors.get(*i).and_then(|a|a.motion.faces.get(n))!=Some(v),
                    (Target::Camera,Keys::Camera(v))=>v!=&d.scene.camera,
                    (Target::Light,Keys::Light(v))=>v!=&d.scene.lights,
                    (Target::Wind,Keys::Wind(v))=>v!=&d.scene.wind,
                    (Target::Accessory(i),Keys::Accessory(v))=>d.scene.actors.get(*i).is_some_and(|a|&a.accessory!=v),
                    _=>false,
                };
                ensure!(changed,note);
                keys.clone()
            }else{d.keys()};
            d.timeline.reference_caption=format!("{}  {}",d.display_target(&d.target),d.display_axis(&d.target,d.axis));
            d.timeline.reference=Some(crate::sheet::Reference{
                holds:crate::graph::BoneHolds::capture_track(d,before.then_some(&keys)),
                source:d.target.clone(),axis:d.axis,keys
            });
            d.timeline.hide_reference=false;
        }
    }
    d.timeline.reference_id=d.timeline.reference_id.wrapping_add(1);
    Ok(())
}

pub(super) fn samples(d:&Document,left:f32,right:f32,width:usize,axes:Vec<usize>,speed:bool)->Result<Value>{
    ensure!(left.is_finite()&&right.is_finite()&&left>=0.&&right>left&&right<=1_000_001.,"表示範囲を確認してください");
    ensure!((1..=3).contains(&axes.len())&&axes.iter().all(|&a|a<d.target.labels().len()),"表示する軸を確認してください");
    let cells=width.clamp(64,4096);
    let mut data=Vec::new();
    let mut line=|lo:f32,hi:f32,keys:&[u32],sample:&dyn Fn(f32)->[f32;8]|{
        let start=left.max(lo);
        let end=right.min(hi);
        let mut values=Vec::new();
        if end>=start {
            let count=(((end-start)/(right-left)*cells as f32).ceil() as usize).max(1);
            let mut times:Vec<_>=(0..=count).map(|i|start+(end-start)*i as f32/count as f32).collect();
            for f in keys.iter().map(|&f|f as f32).filter(|&f|f>=start&&f<=end) {
                times.push(f);
                let dt=crate::track::graph_speed_radius(f);
                if f-dt>start{times.push(f-dt)}
                if f+dt<end{times.push(f+dt)}
            }
            times.sort_unstable_by(f32::total_cmp);
            times.dedup();
            values.reserve(times.len());
            for f in times{
                let v=sample(f);
                let mut point=[f,0.,0.,0.];
                for (n,&axis) in axes.iter().enumerate(){point[n+1]=v[axis];}
                values.push(point);
            }
        }
        data.push(values);
    };
    fn overlay<K:Channel>(track:&crate::clips::layers::Track<K>,speed:bool,bone:bool,end:f32,
        line:&mut dyn FnMut(f32,f32,&[u32],&dyn Fn(f32)->[f32;8])){
        let mut draw=|keys:&[K],lo,hi|{
            let frames:Vec<_>=keys.iter().map(Channel::frame).collect();
            line(lo,hi,&frames,&|f|crate::track::graph_components(keys,f,speed,bone,end));
        };
        draw(&track.base,0.,end.max(1.));
        for span in &track.spans{draw(&span.keys,span.lo as f32,span.hi as f32);}
    }
    match (d.overlay_tracks(&d.target),&d.target){
        (Some(o),Target::Bone(_,n))=>overlay(&o.bones[n],speed,true,d.scene.end as f32,&mut line),
        (Some(o),Target::Face(_,n))=>overlay(&o.faces[n],speed,false,d.scene.end as f32,&mut line),
        _=>{
            let frames=d.target.frames_in(&d.scene,0,d.scene.end).1;
            line(left,right,&frames,&|f|d.target.graph_values(&d.scene,f,speed));
        }
    }
    if let Some(r)=d.timeline.current_reference(d) {
        line(left,right,&r.keys.frames(),&|f|[r.sample(f,speed,d.scene.end);8]);
    }
    Ok(json!(data))
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::sheet::control::{Lane,RecordTarget};

    #[test]
    fn scene_tracks_record_select_and_move_as_one_edit() -> Result<()> {
        let mut d=Document::new(crate::scene::blank(),None);
        d.choose(Target::Camera);
        d.seek(12);
        d.set_armed_row(Some(RecordTarget::Light))?;
        d.set_armed_row(Some(RecordTarget::Shadow))?;
        d.set_armed_row(Some(RecordTarget::Gravity))?;
        d.studio_record()?;
        assert_eq!(d.time_field_count(),4);
        let rows=serde_json::from_value(json!([
            {"target":"Camera","frames":[12]}, {"target":"Shadow","frames":[12]},
            {"target":"Gravity","frames":[12]}
        ]))?;
        pick(&mut d,rows,false)?;
        assert_eq!(d.time_field_count(),3);
        move_by(&mut d,4)?;
        assert!(Target::Light.has_key(&d.scene,12));
        assert!(Target::Camera.has_key(&d.scene,16));
        assert_eq!(d.event_selection()[&Lane::Shadow],Selection::from([16]));
        assert_eq!(d.event_selection()[&Lane::Gravity],Selection::from([16]));
        d.history(false);
        assert!(Target::Camera.has_key(&d.scene,12));
        assert_eq!(d.event_selection()[&Lane::Shadow],Selection::from([12]));
        assert_eq!(d.event_selection()[&Lane::Gravity],Selection::from([12]));
        d.history(false);
        assert!(!Target::Camera.has_key(&d.scene,12));
        assert!(!Target::Light.has_key(&d.scene,12));
        assert!(!d.scene.shadows.iter().any(|key|key.frame==12));
        assert!(!d.physics.gravity.iter().any(|key|key.frame==12));
        Ok(())
    }
}
