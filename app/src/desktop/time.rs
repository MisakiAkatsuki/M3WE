use super::*;
use crate::sheet::PasteKind;

#[derive(Deserialize)]
#[serde(tag="kind",rename_all="camelCase")]
pub(super) enum Event {
    Bookmark{name:String},
    Recall{index:usize,repeat:bool},Forget{index:usize},
    Marker{source:Option<u32>,frame:u32,name:Option<String>},
    Edge{start:bool},SelectionRange,
    Skip{frame:u32},Align{frame:u32},Nudge{by:i32},Reverse,Fit,Duplicate,
    Stretch{start:u32,end:u32},
    Columns{at:u32,count:u32,insert:bool,primary:Option<bool>,confirm:bool},
    Mode{cursor:Option<bool>,follow:Option<bool>},
    Audition{part:String},
    Paste{method:PasteKind,at:u32,preview:bool,replace:bool},
}

impl Editor {
    pub(super) fn start_preview(&mut self,span:Option<(u32,u32)>)->Result<()>{
        if span.is_none(){self.review_source=None}
        let d=self.d();
        ensure!(!d.has_drafts(),"未登録の編集があります。キーを登録するか、変更を取り消してください");
        if let Some((a,b))=span{ensure!(a<=b&&b<=d.scene.end,"再生範囲が作品の長さを超えています");}
        if self.owner!=Some(d.mcp_id)||self.shot.is_none(){
            ensure!(self.residency.failure.is_none(),"プレビューを再開してください");
            self.residency.play=Some((d.mcp_id,span));
            return Ok(())
        }
        let origin=d.frame;
        let (start,_)=d.playback_positions(span.map(|p|p.0));
        // The monitor-synced loop submits immediately. At tick zero the
        // camera and authored pose are already on screen. Keep the initial
        // draw for a seek, a view change or a fixed-rate preview.
        let resume_zero=start==0 && origin==0 && span.is_none()
            && crate::edit::fixed_preview_rate(d.preview_hz).is_none()
            && !self.recompose && !self.expression && !self.starter && !d.fit_work_pending
            && d.using_output(false)==d.using_output(true) && d.finder_camera().is_none()
            && !d.ground_preview_open() && !d.output.use_plate
            && d.clip_state.preview.is_none() && !d.clip_state.shelf.open
            && !self.live.preparing_springs && self.live.spring_status!="next"
            && self.shot.as_ref().is_some_and(|s|s.pick_data(d).is_some());
        self.dm().seek(start);
        self.take_prepared_playback();
        let from=start as f32;
        self.rate=Default::default();
        if !resume_zero {self.draw(from,true)?;}
        let epoch=Instant::now();
        let delay=crate::edit::fixed_preview_rate(self.d().preview_hz)
            .map_or(Duration::ZERO,|hz|Duration::from_secs_f64(1./hz as f64));
        self.play=Some(Play{origin,resume_zero,until:span.map(|p|p.1),epoch,from,next:epoch+delay,
            next_ui:epoch,visibility_check:epoch,minimized:false});
        self.sync_audio();
        Ok(())
    }
    pub(super) fn stop_preview(&mut self)->Result<()>{
        self.residency.play=None;
        if let Some(play)=self.play.take(){
            if play.until.is_some()||!self.d().pmm_view.move_cursor{
                self.dm().seek(play.origin);
            }
        }
        self.return_to_source()?;
        self.sync_audio();
        self.display_current()?;
        Ok(())
    }
    pub(super) fn timeline_command(&mut self,event:Event)->Result<Option<Value>>{
        use Event::*;
        if matches!(event,Mode{..}) {
            let Mode{cursor,follow}=event else{unreachable!()};
            let d=self.dm();
            if let Some(v)=cursor{d.pmm_view.play_from_cursor=v}
            if let Some(v)=follow{d.pmm_view.move_cursor=v}
            d.mark_project_change();
            return Ok(Some(self.snapshot()))
        }
        let d=&mut self.tabs[self.index];
        match event {
            Bookmark{name}=>{d.save_work_range(&name)?;}
            Recall{index,repeat}=>d.recall_work_range(index,repeat)?,
            Forget{index}=>d.remove_work_range(index)?,
            Marker{source,frame,name}=>{
                if let Some(f)=source{
                    ensure!(d.markers.contains_key(&f),"元のマーカーがありません");
                }else{ensure!(!d.markers.contains_key(&frame),"このフレームにはすでにマーカーがあります");}
                d.set_marker(source.unwrap_or(frame),frame,name)?;
            }
            Skip{frame}=>{
                ensure!(!d.has_drafts(),"キーを登録するか変更を取り消してください");
                d.ruler_seek(frame);
            }
            Edge{start}=>{
                let (a,b)=d.range_with_edge(start,d.frame);
                d.set_range(a,b)
            }
            SelectionRange=>{
                let (a,b)=d.selected_playback_span(0,"")?;
                d.set_range(a,b);
            }
            Audition{part}=>{
                let span=match part.as_str(){
                    "curves"=>d.selected_curve_span().context("補間するキーを選択してください")?,
                    "interval"=>d.inspector_playback_span().context("補間する区間を選択してください")?,
                    "selected"=>d.selection_audition_span(0,"")?,
                    "range"=>(d.start,d.last),
                    _=>anyhow::bail!("再生範囲を選び直してください"),
                };
                self.start_preview(Some(span))?;
                return Ok(Some(json!({"tick":self.tick()})))
            }
            Paste{method,at,preview,replace}=>{
                let clip=self.clipboard.as_ref().context("先にキーをコピーしてください")?;
                let desc=clip.studio_paste(d,at,method,preview,replace)?;
                if preview{return Ok(Some(json!({"text":desc})))}
            }
            Columns{at,count,insert,primary,confirm}=>{
                ensure!(at<=d.scene.end&&count>0&&count<=1_000_000,"対象のフレームと長さを確認してください");
                let impact=d.column_impact(at,count,insert,primary)?;
                if !confirm{return Ok(Some(json!({"tracks":impact.tracks,"removed":impact.removed})))}
                d.edit_columns_for(at,count,insert,primary)?;
            }
            Align{frame}=>{
                let (a,_)=d.sheet_limits().context("キーを選択してください")?;
                ensure!(frame<=1_000_000,"移動先は0〜1000000 Fで指定してください");
                d.move_keys_by(frame,frame as i32-a as i32)?;
            }
            Nudge{by}=>d.nudge_selection(by)?,
            Fit=>d.fit_keys_to_playback()?,
            Duplicate=>d.duplicate_selection()?,
            Reverse=>{
                let (a,b)=d.sheet_limits().filter(|(a,b)|a<b).context("異なる時刻のキーを選択してください")?;
                d.remap_group(|f|Some(a+b-f))?;
            }
            Stretch{start,end}=>{
                let (a,b)=d.sheet_limits().filter(|(a,b)|a<b).context("異なる時刻のキーを選択してください")?;
                ensure!(start<end&&end<=1_000_000,"伸縮後の開始と終了を確認してください");
                let len=u64::from(b-a);
                d.remap_group(|f|Some(start+((u64::from(f.checked_sub(a)?)*u64::from(end-start)+len/2)/len)as u32))?;
            }
            Mode{..}=>unreachable!(),
        }
        Ok(None)
    }
}
