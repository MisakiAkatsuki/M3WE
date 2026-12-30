//! A dialogue command changes a single published layer (or one mapping batch).
//! Window-local selection, scrubbing and drag previews never become project edits.
use super::*;
use serde_json::{Value,json};

#[derive(Deserialize)]
#[serde(tag="kind",rename_all="camelCase")]
pub(crate) enum Control {
    Reading {text:String,start:u32,end:u32},
    Score {part:usize,start:i64,song:bool},
    Range {start:u32,end:u32},
    Enable {active:bool},
    Remove,
    Even,
    Space {frames:u32},
    Insert {at:usize,pause:bool,ripple:bool},
    RemovePause {note:usize,ripple:bool},
    Boundary {first:usize,last:usize,delta:i32,near:bool,ripple:bool},
    Gain {gain:f32},
    Duration {note:usize,frames:u32,ripple:bool},
    Tap {frames:Vec<u32>},
    Level {note:usize,level:f32},
    Vowel {note:usize,vowel:Option<usize>},
    Lock {note:usize},
    Release {note:usize,point:Option<u8>},
    Ease {note:usize,side:usize,curve:u8,all:bool},
    Join {note:usize,value:Option<u8>},
    Overlap {note:usize,name:String,extra:[u32;2]},
    Blend {clear:bool},
    Star {index:usize},
    Assign {mode:String,scope:String,note:usize,vowel:usize,source:String,target:mouth::Blend,manual:bool},
}

pub(crate) fn data(d:&Document)->Value {
    let profile=d.lyrics.mouths.get(&d.actor);
    let tracks=d.lyrics.regions.iter().enumerate().filter(|(_,r)|r.actor==d.actor).map(|(slot,r)| {
        let layer=Layer::compile(r);
        let parts=r.mouth_rows();
        let mut samples=Vec::new();
        for (name,_) in &parts {
            samples.extend(layer.plot(name, |f|f*12.,r.end as f32*12.).iter().map(|(x,_)|x/12.));
        }
        samples.extend(r.notes.iter().flat_map(|n|[n.lo as f32,n.hi as f32]));
        samples.sort_unstable_by(f32::total_cmp);
        samples.dedup();
        let envelope=samples.into_iter().map(|f|(f,layer.opening(f,r.gain))).collect::<Vec<_>>();
        let notes=r.notes.iter().enumerate().map(|(i,n)|json!({
            "text":n.text,"lo":n.lo,"hi":n.hi,"vowel":n.vowel,"parts":r.sound_parts(n),
            "level":n.level,"lock":n.lock,"pause":n.is_pause(),"close":n.close,"ease":n.ease,
            "join":n.join,"junction":if n.join==Join::Legacy {(layer.opening(n.lo as f32,r.gain)*100.).round() as u8}else{r.junction_percent(i)},"editable":r.editable_join(i),"peak":r.peak_frame(i)
        })).collect::<Vec<_>>();
        json!({"slot":slot,"active":r.layer!=Some(false),"start":r.start,"end":r.end,"text":r.text,
            "gain":r.gain,"mapping":r.mapping,"blends":r.blends,"notes":notes,"parts":parts,"envelope":envelope})
    }).collect::<Vec<_>>();
    let scores=d.lyrics.score.iter().filter_map(|s|{
        let (origin,end)=ScoreOrigin::Song.note_range(s,0)?;
        Some(json!({"name":s.name,"count":s.notes.len(),"origin":origin,"end":end,"talk":s.talk}))
    }).collect::<Vec<_>>();
    let names=d.new_lyric_mapping().unwrap_or_default();
    json!({"tracks":tracks,"defaults":names,"blends":d.mouth_blends(None,&names),
        "scores":scores,"scoreVersion":d.lyrics.score_version,
        "scoreFile":d.lyrics.score_path.as_ref().and_then(|p|p.file_name()).map(|n|n.to_string_lossy()),
        "stars":profile.map(|p|&p.favorites)})
}

pub(crate) fn edit(d:&mut Document,slot:Option<usize>,op:Control,defaults:[u8;2])->Result<()> {
    use Control::*;
    let actor=d.scene.actors.get(d.actor).context("口パクを付けるモデルを選んでください")?;
    ensure!(!actor.model.morphs.is_empty(),"このモデルにはモーフがありません");
    let prior=slot.map(|i|d.lyrics.regions.get(i).filter(|r|r.actor==d.actor)
        .context("編集するセリフを選び直してください")).transpose()?;
    let next=match op {
        Reading{text,start,end}=>{
            let text=text.trim().to_owned();
            let mut notes=arranged_notes(defaults,&text,start,end,prior,false,&mut 0)?;
            if prior.is_none(){
                for n in &mut notes{n.join=super::Join::Auto;}
            }
            let mapping=if let Some(r)=prior{r.mapping.clone()}else{d.mapping_for_new_notes(&notes)?};
            let blends=d.mouth_blends(prior,&mapping);
            Region{actor:d.actor,layer:Some(prior.is_none_or(|r|r.layer!=Some(false))),score_timing:prior.is_some_and(|r|r.score_timing),
                notes,start,end,text,gain:prior.map_or(0.85,|r|r.gain),mapping,blends}
        }
        Score{part,start,song}=>{
            ensure!(slot.is_none()&&(-1_000_000..=1_000_000).contains(&start),"譜面の配置位置を確認してください");
            let source=d.lyrics.score.get(part).context("歌唱トラックを選んでください")?;
            let speech=source.talk.is_some();
            let mut notes=place_score(source,start,if song{ScoreOrigin::Song}else{ScoreOrigin::FirstNote})?;
            for n in &mut notes{n.ease=defaults;if speech{n.join=super::Join::Auto;}}
            let mapping=if speech { d.mapping_for_new_notes(&notes)? } else { d.score_mapping(&notes)? };
            let blends=d.mouth_blends(None,&mapping);
            Region{actor:d.actor,layer:Some(true),score_timing:!speech,start:notes[0].lo,end:notes.last().unwrap().hi,
                text:notes.iter().map(|n|n.text.as_str()).collect(),notes,gain:0.85,mapping,blends}
        }
        Remove=>{d.set_phrase_layer(slot,None)?;return Ok(())}
        Star{index}=>return d.star_mouth(index),
        Assign{mode,scope,note,vowel,source,target,manual}=>{
            ensure!(vowel<5,"母音を選び直してください");
            let mode=match mode.as_str(){
                "sound"=>mouth::Mode::Sound,"vowel"=>mouth::Mode::Vowel,"replace"=>mouth::Mode::Replace,
                _=>anyhow::bail!("割り当ての種類を確認してください")
            };
            let mut form=mouth::Form::open(d,slot,mode);
            form.scope=match scope.as_str(){
                "current" if slot.is_some()=>mouth::Scope::Current,
                "all" if mode!=mouth::Mode::Sound=>mouth::Scope::All,
                "future" if mode==mouth::Mode::Vowel=>mouth::Scope::Future,
                _=>anyhow::bail!("表情を適用する範囲を確認してください")
            };
            form.sound=note;
            form.vowel=vowel;
            form.target=target;
            form.source=source;
            form.include=manual;
            d.apply_mouth_form(&form)?;
            return Ok(())
        }
        op=>{
            let mut r=prior.context("編集するセリフを選んでください")?.clone();
            match op {
                Enable{active}=>r.layer=Some(active),
                Range{start,end}=>r=r.fit_phrase((start,end))?,
                Even=>spread(&mut r.notes,r.start,r.end)?,
                Space{frames}=>{
                    ensure!((1..=1_000_000).contains(&frames),"音の間隔は1 F以上で指定してください");
                    let mut cursor=r.start;
                    let mut old=r.start;
                    for n in &mut r.notes{
                        let next=cursor+(n.lo-old);
                        cursor=next+if n.lock{n.hi-n.lo}else{frames};
                        ensure!(cursor<=1_000_000,"セリフの終了位置を確認してください");
                        old=n.hi;
                        n.lo=next;
                        n.hi=cursor;
                    }
                    r.end=cursor+(r.end-old);
                }
                Tap{frames}=>{
                    ensure!(frames.len()<r.notes.len(),"音の数を確認してください");
                    for (i,f) in frames.into_iter().enumerate(){
                        ensure!(f>=r.start&&f<r.end,"区間内でタップしてください");
                        r.tap_next(i,f)?;
                    }
                }
                Gain{gain}=>{ensure!((0.0..=1.0).contains(&gain),"全体の開きは0～100%です");r.gain=gain;}
                Level{note,level}=>{
                    ensure!((0.0..=1.0).contains(&level),"開きは0～100%です");
                    editable(&mut r,note)?.level=level;
                }
                Lock{note}=>{let n=r.notes.get_mut(note).context("音を選んでください")?;n.lock=!n.lock;}
                Vowel{note,vowel}=>{
                    if let Some(v)=vowel{ensure!(v<5&&!r.mapping[v].is_empty(),"この母音にモーフを割り当ててください");}
                    let n=editable(&mut r,note)?;
                    if !n.is_open()&&let Some(v)=vowel{n.level=OPEN[v];}
                    n.vowel=vowel;n.shape=None;n.parts.clear();n.overlap.clear();
                }
                Release{note,point}=>{
                    ensure!(point.is_none_or(|v|v<=100),"閉じ始めは0～100%です");
                    editable(&mut r,note)?.close=point;
                }
                Ease{note,side,curve,all}=>{
                    ensure!(side < 2 && curve <= 3,"補間を選び直してください");
                    // A bulk change to the attack must preserve each release, or vice versa.
                    if all {
                        for n in &mut r.notes {
                            if !n.lock { n.ease[side]=curve; }
                        }
                    } else {
                        editable(&mut r,note)?.ease[side]=curve;
                    }
                }
                Join{note,value}=>{
                    ensure!(note<r.notes.len()&&r.editable_join(note)&&value.is_none_or(|v|v<=100),"隣り合う音の境目を選んでください");
                    editable(&mut r,note)?.join=value.map_or(super::Join::Auto,super::Join::Fixed);
                }
                Duration{note,frames,ripple}=>{
                    let n=editable(&mut r,note)?;
                    if ripple&&n.is_pause(){
                        ensure!((1..=1_000_000).contains(&frames),"間の長さを確認してください");
                        let delta=frames as i32-(n.hi-n.lo) as i32;
                        r.stretch_pause(note,delta);
                    }else{r.set_sound_duration(note,frames)?;}
                }
                Insert{at,pause,ripple}=>insert(&mut r,at,pause,ripple,defaults)?,
                RemovePause{note,ripple}=>{
                    let n=editable(&mut r,note)?;
                    ensure!(n.is_pause()&&r.notes.len()>1,"削除する間を選んでください");
                    r.text=r.without_pause(note)?;
                    let n=r.notes.remove(note);
                    if ripple{r.shift_tail(note,-((n.hi-n.lo) as i32));}
                    else{fit_revision(&mut r.notes,r.start,r.end,note,note)?;}
                }
                Boundary{first,last,delta,near,ripple}=>r.move_edges(first,last,delta,near,ripple)?,
                Overlap{note,name,extra}=>{
                    let shape=r.mouth_rows().into_iter().find(|(key,_)|*key==name)
                        .and_then(|(_,lane)|lane.into_iter().find(|s|s.note==note)).context("モーフの区間を選んでください")?;
                    let n=editable(&mut r,note)?;
                    let pair=std::array::from_fn(|i|extra[i].min(shape.limits[i]));
                    if pair==[0,0]{n.overlap.remove(&name);}else{n.overlap.insert(name,pair);}
                }
                Blend{clear}=>{
                    for (key,row) in r.mouth_rows(){for s in row{
                        let n=&mut r.notes[s.note];
                        if !n.lock{
                            if clear{n.overlap.remove(&key);}
                            else if s.limits!=[0,0]{n.overlap.entry(key.clone()).or_insert(s.limits.map(|v|v.min(2)));}
                        }
                    }}
                }
                _=>unreachable!()
            }
            r
        }
    };
    d.set_phrase_layer(slot,Some(next))?;
    Ok(())
}

fn editable(r:&mut Region,i:usize)->Result<&mut Note>{
    let n=r.notes.get_mut(i).context("調整する音を選んでください")?;
    ensure!(!n.lock,"音の固定を解除してください");
    Ok(n)
}

fn insert(r:&mut Region,at:usize,pause:bool,ripple:bool,ease:[u8;2])->Result<()>{
    let current=r.notes.get(at).context("挿入位置を選んでください")?;
    let tokens=express::tokenize(&r.text)?;
    let message="読みの区切りを確認してください";
    ensure!(tokens.len()<100_000&&tokens.iter().map(|(s,_)|express::sound_key(s))
        .eq(r.notes.iter().map(|n|express::sound_key(&n.text))),message);
    let spans=express::reading_spans(&r.text,&tokens).context(message)?;
    let pos=spans.get(at).context(message)?.start;
    let kana=if pause{'、'}else{'あ'};
    let length=current.hi-current.lo;
    let lo=if at==0{r.start}else{current.lo};
    let n=Note{lo,hi:lo+length,text:kana.to_string(),shape:None,vowel:(!pause).then_some(0),parts:vec![],
        close:None,join:Join::Auto,overlap:Default::default(),ease,level:if pause{0.}else{OPEN[0]},lock:false};
    r.text.insert(pos,kana);
    r.notes.insert(at,n);
    if pause&&ripple{r.shift_tail(at+1,length as i32);}
    else{fit_revision(&mut r.notes,r.start,r.end,at,at+1)?;}
    Ok(())
}
