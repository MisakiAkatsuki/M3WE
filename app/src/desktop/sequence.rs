//! Project-level navigation and non-destructive editing of scene instances.
use super::*;
use crate::assembly::{self, Cut, Manifest};

#[derive(Deserialize)]
#[serde(tag="kind",rename_all="camelCase")]
pub(super) enum Command {
    Open { id:u32, cut:Option<u32> },
    Add { copy:Option<u32> },
    Import,
    Rename { id:u32, name:String },
    Remove { id:u32 },
    Select { id:u32, jump:Option<bool> },
    Insert { scene:u32, before:Option<u32> },
    Move { id:u32, before:Option<u32> },
    Duplicate { id:u32 },
    Detach { id:u32 },
    Replace { id:u32, scene:u32 },
    Focus { id:u32 },
    Review { id:u32 },
    Split { id:u32, at:u32 },
    Trim { id:u32, offset:u32, length:Option<u32> },
    Thumbnail { id:u32, frame:Option<u32> },
    Dissolve { id:u32, frames:u32 },
    Effects { id:u32, stack:Arc<crate::compositing::Stack> },
    Delete { id:u32 },
}

impl Document{
    pub(super) fn project_view(&self)->Value{
        let default;
        let b=if let Some(book)=&self.book{&book.meta}else{
            default=Manifest::first(self.english_ui);
            &default
        };
        let spans=self.spans(&b.edit.cuts).unwrap_or_default();
        let scenes:Vec<_>=b.names.iter().filter_map(|(&id,name)|{
            let d=self.scene_slot(id)?;
            Some(json!({"id":id,"name":name,"end":d.scene.end,"models":d.scene.actors.iter().filter(|a|a.accessory.is_empty()).count(),
                "cameras":d.scene.rig.cameras.len(),"audio":d.output.audio.is_some(),
                "effects":d.output.compositing.layers.len()}))
        }).collect();
        let active=b.active;
        let cuts:Vec<_>=spans.iter().map(|s|json!({"id":s.cut.id,"scene":s.cut.scene,
            "thumbnail":s.thumbnail_frame(),"customThumbnail":s.cut.thumbnail.is_some(),
            "offset":s.offset,"length":s.len,"sourceLength":s.source_len,"start":s.start,"blend":s.blend,"follow":s.cut.length.is_none(),
            "effects":s.cut.effects})).collect();
        json!({"active":active,"cover":self.project_cover(),"lastScene":b.last_scene,"scenes":scenes,"name":b.sequence,
            "selected":b.edit.selected,"cuts":cuts,"end":spans.last().map_or(0,assembly::Span::end)})
    }
    fn scene_name_for(&self,id:u32)->Result<String>{
        self.book.as_ref().and_then(|b|b.meta.names.get(&id)).cloned().context("シーンが見つかりません")
    }
    pub(super) fn include_scene(&mut self,mut next:Box<Document>,label:Option<String>)->Result<u32>{
        self.ensure_book();
        let b=self.book.as_mut().unwrap();
        ensure!(b.meta.names.len()<assembly::MAX_SCENES,"{}",if self.english_ui{format!("A project can have up to {} scenes.",assembly::MAX_SCENES)}else{format!("1 つの作品に追加できるシーンは {} 件までです。",assembly::MAX_SCENES)});
        let id=b.next_id;
        ensure!(id<=assembly::LIMIT,"シーンのIDが上限に達しました");
        let base=label.unwrap_or_else(||assembly::scene_name(id,self.english_ui));
        let base=base.trim().chars().take(72).collect::<String>();
        let mut name=base.clone();
        let mut n=2;
        while b.meta.names.values().any(|v|v==&name){
            name=format!("{base} ({n})");
            n+=1;
        }
        assembly::check_name(&name)?;
        next.book=None;
        next.cover=None;
        next.output.reel=None;
        next.path=None;
        next.imported_project=None;
        b.parked.insert(id,next);
        b.meta.names.insert(id,name);
        b.next_id+=1;
        b.modified=true;
        Ok(id)
    }
    fn used_cut(&self,key:u32)->Result<(Vec<assembly::Span>,usize)>{
        let book=self.book.as_ref().context("シーケンスがありません")?;
        let spans=self.spans(&book.meta.edit.cuts)?;
        let index=spans.iter().position(|c|c.cut.id==key&&c.cut.scene==book.meta.active)
            .context("このシーンを使うカットを選んでください")?;
        Ok((spans,index))
    }
    fn detach_cut(&mut self,mut edit:assembly::EditList,i:usize)->Result<()>{
        let original=edit.cuts[i].scene;
        ensure!(edit.cuts.iter().filter(|c|c.scene==original).count()>1,"このシーンはほかのカットで使用されていません");
        let name=self.scene_name_for(original)?;
        let copy=self.scene_slot(original).context("元シーンがありません")?.duplicate_scene()?;
        let b=self.book.as_ref().unwrap();
        let (modified,next)=(b.modified,b.next_id);
        let id=self.include_scene(Box::new(copy),Some(name))?;
        // The new scene is part of the undoable cut operation.
        self.book.as_mut().unwrap().modified=modified;
        edit.cuts[i].scene=id;
        edit.selected=Some(edit.cuts[i].id);
        if let Err(err)=self.commit_cuts(edit,Some(id)){
            let b=self.book.as_mut().unwrap();
            b.meta.names.remove(&id);
            b.parked.remove(&id);
            b.next_id=next;
            return Err(err)
        }
        Ok(())
    }
    pub(super) fn edit_cut(&mut self,command:Command)->Result<()>{
        use Command::*;
        ensure!(self.is_sequence(),"シーケンスを開いてください");
        let mut edit=self.book.as_ref().unwrap().meta.edit.clone();
        let index=|list:&[Cut],id:u32|list.iter().position(|c|c.id==id).context("カットを選び直してください");
        let next_id=edit.cuts.iter().map(|c|c.id).max().unwrap_or_default().checked_add(1).context("カットが多すぎます")?;
        let v=&mut edit.cuts;
        let mut jump=false;
        match command {
            Select{id,jump:seek}=>{
                let i=index(v,id)?;
                let at=self.spans(v)?[i].start;
                self.book.as_mut().unwrap().meta.edit.selected=Some(id);
                if seek.unwrap_or(false){self.seek(at);}
                return Ok(())
            }
            Insert{scene,before}=>{
                self.scene_name_for(scene)?;
                let pos=before.map(|id|index(v,id)).transpose()?.unwrap_or(v.len());
                v.insert(pos,Cut::new(next_id,scene));
                edit.selected=Some(next_id);
                jump=true;
            }
            Move{id,before}=>{
                if before==Some(id){return Ok(())}
                let item=v.remove(index(v,id)?);
                let pos=before.map(|id|index(v,id)).transpose()?.unwrap_or(v.len());
                v.insert(pos,item);
                edit.selected=Some(id);
                jump=true;
            }
            Duplicate{id}=>{
                let i=index(v,id)?;
                let mut item=v[i].clone();
                item.id=next_id;
                v.insert(i+1,item);
                edit.selected=Some(next_id);
                jump=true;
            }
            Detach{id}=>{
                let i=index(v,id)?;
                return self.detach_cut(edit,i)
            }
            Replace{id,scene}=>{
                let i=index(v,id)?;
                if v[i].scene==scene{return Ok(())}
                let source=self.scene_slot(scene).filter(|_|scene!=0).context("差し替えるシーンがありません")?;
                ensure!(source.output.compositing.layers.len()+v[i].effects.layers.len()<=crate::compositing::MAX_LAYERS,
                    "元シーンとカットの調整レイヤーが上限を超えています");
                let current=&self.spans(v)?[i];
                let available=source.scene.end+1;
                v[i].scene=scene;
                v[i].thumbnail=None;
                v[i].offset=current.offset.min(available.saturating_sub(current.len));
                v[i].length=Some(current.len);
                v[i].hold=available<current.len;
                edit.selected=Some(id);
            }
            Split{id,at}=>{
                let i=index(v,id)?;
                let spans=self.spans(v)?;
                let span=&spans[i];
                let tail=spans.get(i+1).map_or(0,|s|s.blend);
                ensure!(at>span.start+span.blend && at<=span.end()-tail,
                    "ディゾルブを除いたカットの途中に再生位置を移してください");
                let n=at-span.start;
                let mut item=v[i].clone();
                item.id=next_id;
                item.dissolve=0;
                item.offset=span.offset+n.min(span.source_len-1);
                if let Some(frame)=item.thumbnail{
                    if frame<span.offset+n{item.thumbnail=None}else{v[i].thumbnail=None}
                }
                item.length=item.length.map(|_|span.len-n);
                v[i].offset=span.offset;
                v[i].length=Some(n);
                v.insert(i+1,item);
                edit.selected=Some(next_id);
            }
            Trim{id,offset,length}=>{
                let i=index(v,id)?;
                let end=self.scene_slot(v[i].scene).context("シーンが見つかりません")?.scene.end;
                let prior=&self.spans(v)?[i];
                let max_len=(end+1).max(if v[i].hold{prior.offset+prior.len}else{0});
                ensure!(offset<=end&&length.is_none_or(|n|n>0&&n<=max_len-offset),"元シーンの範囲内で指定してください");
                v[i].hold=length.is_some_and(|n|n>end-offset+1);
                (v[i].offset,v[i].length)=(offset,length);
                edit.selected=Some(id);
            }
            Thumbnail{id,frame}=>{
                let i=index(v,id)?;
                if let Some(f)=frame{
                    ensure!(self.spans(v)?[i].sequence_frame(f).is_some(),"カット内のフレームを指定してください");
                }
                v[i].thumbnail=frame;
                edit.selected=Some(id);
            }
            Dissolve{id,frames}=>{
                let i=index(v,id)?;
                v[i].dissolve=frames;
                ensure!(self.spans(v)?[i].blend==frames,"隣のカットに収まる長さを指定してください");
                if i!=1 || edit.selected!=Some(v[0].id) { edit.selected=Some(id); }
            }
            Effects{id,stack}=>{
                let i=index(v,id)?;
                ensure!(stack.layers.iter().all(|l|l.target==crate::compositing::SCENE&&l.text.is_none()&&l.join.is_none()),
                    "カットには全体用のエフェクトを選んでください");
                stack.validate(0)?;
                ensure!(self.scene_slot(v[i].scene).is_some_and(|d|d.output.compositing.layers.len()+stack.layers.len()<=crate::compositing::MAX_LAYERS),
                    "元シーンとカットの調整レイヤーが上限を超えています");
                v[i].effects=stack;
                edit.selected=Some(id);
            }
            Delete{id}=>{
                let i=index(v,id)?;
                v.remove(i);
                edit.selected=v.get(i).or(v.last()).map(|c|c.id);
            }
            _=>anyhow::bail!("カットの操作を選び直してください"),
        }
        if let Some(first)=v.first_mut(){first.dissolve=0;}
        let spans=self.spans(v)?;
        for (cut,span) in v.iter_mut().zip(&spans){cut.dissolve=span.blend;}
        let selected=spans.iter().find(|s|Some(s.cut.id)==edit.selected);
        self.apply_sequence_edit(edit)?;
        if jump&&let Some(c)=selected{self.seek(c.start)}
        Ok(())
    }
}

impl Editor{
    pub(super) fn sequence_edit(&mut self,cmd:Command)->Result<()>{
        use Command::*;
        let old=self.d().mcp_id;
        let switching=matches!(cmd,Open{..}|Review{..});
        let mut review=None;
        let keep_composite=switching&&self.composite.open(self.d());
        let from_expression=self.expression;
        let from_sequence=self.d().is_sequence();
        ensure!(!self.saving.contains_key(&old)&&self.loading.is_empty()&&self.change.reading.is_none()
            &&self.change.pending.is_none()&&!self.calculating.contains_key(&old)&&!self.models.open(),
            "読み込み、保存、計算が終わってから操作してください");
        ensure!(self.d().transfer.queue.is_empty(),"モーションの読み込みを確定するか、取り消してください");
        if matches!(cmd,Import){
            if let Some(path)=self.picker(self.d(),"open")
                .set_title(if self.d().english_ui{"Import a scene"}else{"シーンを取り込む"})
                .add_filter("M3WE / PMM",&["m3we","pmm"]).pick_file(){
                self.picked("open",&path);
                self.import_scene_file(path)?;
            }
            return Ok(())
        }
        if matches!(cmd,Open{..}|Add{..}|Review{..}){
            ensure!(!self.d().has_drafts()&&self.d().draft_count()==0,
                "未登録の変更をキーに登録するか、取り消してから切り替えてください");
            self.leave_shelf();
        }
        let d=self.dm();
        d.ensure_book();
        match cmd{
            Focus{id}=>{
                let (spans,i)=d.used_cut(id)?;
                if spans[i].sequence_frame(d.frame).is_none(){
                    ensure!(!d.has_drafts()&&d.draft_count()==0,"未登録の変更をキーに登録するか、取り消してから使用箇所を移動してください");
                    d.seek(spans[i].offset)
                }
                d.book.as_mut().unwrap().meta.edit.selected=Some(id);
            }
            Review{id}=>{
                let (spans,i)=d.used_cut(id)?;
                review=Some((spans[i].cut.scene,assembly::context_range(&spans,i)));
                d.switch_slot(0)?;
                d.book.as_mut().unwrap().meta.edit.selected=Some(id);
            }
            Open{id,cut}=>{
                let mut frame=None;
                if let Some(key)=cut{
                    let meta=&d.book.as_ref().unwrap().meta;
                    let spans=d.spans(&meta.edit.cuts)?;
                    let span=spans.iter().find(|s|s.cut.id==key).context("カットを選び直してください")?;
                    ensure!(id==0||id==span.cut.scene,"元シーンが変わりました");
                    let frame_in_sequence=if meta.active==span.cut.scene {
                        span.sequence_frame(d.frame).unwrap_or(span.start)
                    }else{span.start};
                    let in_cut=d.is_sequence() && (span.start..=span.end()).contains(&d.frame);
                    frame=Some(if id==0{frame_in_sequence}else if in_cut{
                        span.offset+(d.frame-span.start).min(span.source_len-1)
                    }else{span.offset});
                    d.book.as_mut().unwrap().meta.edit.selected=Some(key);
                }
                d.switch_slot(id)?;
                if let Some(f)=frame{d.seek(f);}
            }
            Add{copy}=>{
                let (next,label)=if let Some(id)=copy {
                    let label=d.scene_name_for(id)?;
                    let from=d.scene_slot(id).context("複製するシーンを選んでください")?;
                    let numbered=[true,false].into_iter().any(|en|label==assembly::scene_name(id,en));
                    (Box::new(from.duplicate_scene()?),(!numbered).then_some(label))
                }else{
                    let mut scene=Box::new(Document::new_blank());
                    scene.scene.width=d.scene.width;scene.scene.height=d.scene.height;
                    scene.preview_hz=d.preview_hz;
                    (scene,None)
                };
                let id=d.include_scene(next,label)?;
                d.switch_slot(id)?;
            }
            Rename{id,name}=>{
                let name=name.trim().to_string();
                assembly::check_name(&name)?;
                let b=d.book.as_mut().unwrap();
                ensure!(id==0||!b.meta.names.iter().any(|(&k,v)|k!=id&&v==&name),"同じ名前のシーンがあります");
                let field=if id==0{&mut b.meta.sequence}else{b.meta.names.get_mut(&id).context("シーンが見つかりません")?};
                if *field!=name{*field=name;b.modified=true;}
            }
            Remove{id}=>d.remove_source(id)?,
            _=>d.edit_cut(cmd)?,
        }
        self.starter=false;
        self.scene_updated(old);
        if switching && old!=self.d().mcp_id {
            if self.d().is_sequence(){
                self.expression_return=from_expression.then_some(old);
            }else if from_sequence {
                self.expression=self.expression_return.take()==Some(self.d().mcp_id) && !keep_composite;
            }
            if keep_composite {self.composite=composite::Session::for_document(self.d());}
        }
        if let Some((source,range))=review{
            self.review_source=Some((self.d().mcp_id,source));
            if let Err(e)=self.display_current().and_then(|_|self.start_preview(Some(range))){
                self.return_to_source()?;
                return Err(e)
            }
        }
        Ok(())
    }
    pub(super) fn return_to_source(&mut self)->Result<()>{
        if let Some((sequence,source))=self.review_source.take()
            && self.d().mcp_id==sequence && self.d().is_sequence(){
            self.dm().switch_slot(source)?;
            self.scene_updated(sequence);
            self.expression=self.expression_return.take()==Some(self.d().mcp_id);
        }
        Ok(())
    }
    pub(super) fn scene_updated(&mut self,old:u64){
        if old!=self.d().mcp_id{
            self.expression=false;
            self.composite=Default::default();
            self.selection_source=None;
            self.sequence_player=Default::default();
            self.shot=None;
            if let Some(path)=self.toon.clone(){self.dm().output.shared_toon=Some(path);}
        }
        if old!=self.d().mcp_id||self.d().is_sequence(){self.refresh_audio();}
    }
}

#[cfg(test)]
mod tests {
    use super::{Command::*,Document,Result};

    #[test]
    fn duplicate_undo_and_redo_restore_cut_and_playhead()->Result<()>{
        let mut doc=Document::new_blank();
        doc.scene.end=300;
        doc.switch_slot(0)?;
        assert_eq!(doc.frame,0);
        doc.edit_cut(Duplicate{id:1})?;
        assert_eq!((doc.frame,doc.scene.end),(301,601));
        for redo in [false,true,false]{
            doc.history(redo);
            let expected=if redo{(301,601,2)}else{(0,300,1)};
            assert_eq!((doc.frame,doc.scene.end,doc.project_view()["cuts"].as_array().unwrap().len()),expected);
            if redo {assert_eq!(doc.project_view()["selected"],2);}
        }
        Ok(())
    }

    #[test]
    fn source_occurrences_replacement_and_independent_history()->Result<()>{
        let mut doc=Document::new_blank();
        doc.scene.end=99;
        let mut short=Document::new_blank();
        short.scene.end=11;
        let replace=doc.include_scene(Box::new(short),None)?;
        doc.switch_slot(0)?;
        doc.edit_cut(Trim{id:1,offset:10,length:Some(51)})?;
        doc.edit_cut(Duplicate{id:1})?;
        doc.edit_cut(Dissolve{id:2,frames:8})?;
        doc.edit_cut(Duplicate{id:2})?;
        let effects=std::sync::Arc::new(serde_json::from_value(serde_json::json!({"layers":[{
            "id":1,"name":"Color","enabled":true,"start":0,"end":50,"target":-1,
            "mode":"normal","opacity":{"value":90},"effects":[{"id":2,"kind":"lut","lut":"concert","enabled":true,"params":{"mix":{"value":80}}}]
        }]}))?);
        doc.edit_cut(Effects{id:2,stack:effects})?;
        let before=doc.output.reel.clone().unwrap();
        assert_eq!(before.spans[1].sequence_frame(23),Some(56));
        assert_eq!(before.spans[1].sequence_frame(61),None);
        assert_eq!(super::assembly::context_range(&before.spans,1),(13,123));
        doc.edit_cut(Detach{id:2})?;
        let copy=doc.output.reel.as_ref().unwrap().spans[1].cut.scene;
        assert_ne!(copy,1);
        assert_ne!(doc.scene_slot(1).unwrap().mcp_id,doc.scene_slot(copy).unwrap().mcp_id);
        assert_eq!(doc.output.reel.as_ref().unwrap().spans[2].cut.scene,1);
        doc.history(false);
        assert!(doc.scene_slot(copy).is_none());
        assert_eq!(doc.output.reel.as_ref().unwrap().spans[1].cut.scene,1);
        doc.history(true);
        assert!(doc.scene_slot(copy).is_some());
        doc.edit_cut(Replace{id:2,scene:replace})?;
        let spans=&doc.output.reel.as_ref().unwrap().spans;
        for (current,prior) in spans.iter().zip(&before.spans){
            assert_eq!((current.start,current.blend,current.len),(prior.start,prior.blend,prior.len));
            assert_eq!(current.cut.effects,prior.cut.effects);
        }
        assert_eq!(spans[1].source_time(90.),11.);
        assert_eq!(spans[1].source_len,12);
        assert_eq!(spans[1].cut.scene,replace);
        doc.history(false);
        assert_eq!(doc.output.reel.as_ref().unwrap().spans[1].cut.scene,copy);
        doc.history(true);
        let file=std::env::temp_dir().join(format!("M3WE-cut-{}.m3we",crate::project::guid()?));
        doc.save(file.clone())?;
        let saved=Document::open(&file);
        let _=std::fs::remove_file(&file);
        let mut reopened=saved?;
        let after=&reopened.output.reel.as_ref().unwrap().spans[1];
        assert_eq!((after.start,after.len,after.source_len,after.blend),(43,51,12,8));
        assert_eq!(after.cut.effects,before.spans[1].cut.effects);
        reopened.switch_slot(1)?;
        let (_,i)=reopened.used_cut(3)?;
        assert_eq!(i,2);
        assert!(reopened.used_cut(2).is_err());
        Ok(())
    }

    #[test]
    fn cut_thumbnail_tracks_source_frames_and_history()->Result<()>{
        let mut d=Document::new_blank();
        d.scene.end=80;
        d.switch_slot(0)?;
        let frame=|d:&Document,i:usize|d.output.reel.as_ref().unwrap().spans[i].thumbnail_frame();
        d.edit_cut(Trim{id:1,offset:8,length:Some(50)})?;
        assert_eq!(frame(&d,0),8);
        assert!(d.edit_cut(Thumbnail{id:1,frame:Some(58)}).is_err());
        d.seek(5);
        d.edit_cut(Thumbnail{id:1,frame:Some(40)})?;
        assert_eq!((frame(&d,0),d.frame),(40,5));
        d.history(false);
        assert_eq!(frame(&d,0),8);
        d.history(true);
        d.edit_cut(Split{id:1,at:20})?;
        assert_eq!((frame(&d,0),frame(&d,1)),(8,40));
        d.edit_cut(Duplicate{id:2})?;
        d.edit_cut(Thumbnail{id:2,frame:None})?;
        assert_eq!((frame(&d,1),frame(&d,2)),(28,40));
        d.edit_cut(Move{id:3,before:Some(1)})?;
        d.edit_cut(Trim{id:3,offset:28,length:Some(6)})?;
        assert_eq!(frame(&d,0),33);
        d.history(false);
        assert_eq!(frame(&d,0),40);
        Ok(())
    }

    #[test]
    fn scene_sequence_roundtrip_and_edit_history() -> Result<()> {
        let mut doc=Document::new_blank();
        assert_eq!(doc.project_view()["scenes"][0]["cameras"],1);
        doc.scene.end=67;
        doc.last=67;
        let second=doc.include_scene(Box::new(Document::new_blank()),Some("カット B".into()))?;
        doc.switch_slot(0)?;
        doc.edit_cut(Trim{id:1,offset:9,length:Some(30)})?;
        doc.edit_cut(Thumbnail{id:1,frame:Some(24)})?;
        doc.edit_cut(Insert{scene:second,before:None})?;
        doc.edit_cut(Trim{id:2,offset:20,length:Some(45)})?;
        doc.edit_cut(Select{id:1,jump:None})?;
        doc.edit_cut(Dissolve{id:2,frames:6})?;
        assert_eq!(doc.project_view()["selected"],1);
        assert_eq!(doc.project_view()["cuts"][1]["blend"],6);
        assert_eq!(doc.scene.end,68);
        doc.seek(35);
        doc.jump(false);
        assert_eq!(doc.frame,24);
        assert!(doc.remove_source(second).is_err());
        doc.edit_cut(Split{id:2,at:40})?;
        let reel=doc.output.reel.clone().unwrap();
        assert_eq!(reel.spans[2].source_time(40.),36.);
        doc.edit_cut(Move{id:3,before:Some(1)})?;
        assert_eq!(doc.output.reel.as_ref().unwrap().spans[0].cut.id,3);
        doc.history(false);
        assert_eq!(doc.output.reel.as_ref().unwrap().spans[0].cut.id,1);
        doc.edit_cut(Delete{id:3})?;
        assert_eq!(doc.scene.end,39);
        // Editing during an export must not modify that export's inputs.
        assert_eq!(reel.spans.last().unwrap().end(),68);
        doc.history(false);
        assert_eq!(doc.scene.end,68);
        doc.history(true);
        assert_eq!(doc.scene.end,39);
        doc.history(false);
        assert_eq!(doc.scene_slot(1).unwrap().scene.end,67);
        let folder=std::env::temp_dir().join(format!("M3WE-sequence-{}",crate::project::guid()?));
        std::fs::create_dir(&folder)?;
        let file=folder.join("複数シーン.m3we");
        let result=(||->Result<()> {
            doc.save(file.clone())?;
            assert!(!doc.dirty());
            let mut loaded=Document::open(&file)?;
            assert!(loaded.is_sequence());
            assert_eq!(loaded.scene.end,68);
            assert_eq!(loaded.scene_name_for(second)?,"カット B");
            assert_eq!(loaded.output.reel.as_ref().unwrap().spans[1].blend,6);
            assert_eq!(loaded.project_view()["cuts"][0]["thumbnail"],24);
            loaded.switch_slot(second)?;
            loaded.seek(33);
            assert!(!loaded.dirty());
            loaded.save(file.clone())?;
            let mut source=Document::open(&file)?;
            assert_eq!(source.book.as_ref().unwrap().meta.active,second);
            assert_eq!(source.frame,33);
            source.switch_slot(0)?;
            assert_eq!(source.scene.end,68);
            assert_eq!(source.output.reel.as_ref().unwrap().spans.len(),3);
            assert_eq!(source.project_view()["cuts"][0]["thumbnail"],24);
            Ok(())
        })();
        let _=std::fs::remove_file(file);
        let _=std::fs::remove_dir(folder);
        result
    }
}
