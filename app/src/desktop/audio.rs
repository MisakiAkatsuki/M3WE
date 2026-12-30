use super::*;
use crate::sound::{Player,Prepared};

#[derive(Default)]
pub(super) struct Audio {
    mix:Option<(u64,Vec<crate::export::AudioEdit>)>,
    pub(super) player:Player,
    owners:std::collections::BTreeMap<u64,u64>,
    mute:bool,
    audition:bool,
    revision:u64,
}
impl Audio {
    // A stale completion must not evict the replacement decode for that tab.
    fn accept(&mut self, id:u64, ticket:u64)->bool {
        if self.owners.get(&id)!=Some(&ticket){return false}
        self.owners.remove(&id);
        true
    }
}

#[derive(Deserialize)]
#[serde(tag="kind",rename_all="camelCase")]
pub(super) enum Control {
    Open, Clear, Mute, Audition, Volume{gain:f32}, Offset{frames:i32}, Range,
}

impl Editor{
    pub(super) fn place_voicevox(&mut self,take:crate::lip::voicevox::Take,start:u32)->Result<()> {
        use rfd::{MessageButtons as Buttons,MessageDialog,MessageDialogResult as Reply};
        let d=self.d();
        let en=d.english_ui;
        let id=d.mcp_id;
        ensure!(!self.audio.owners.contains_key(&id),if en {"Wait for the audio to load."}
            else {"音声の読み込みが終わるまでお待ちください。"});
        ensure!(!d.has_drafts() && d.draft_count()==0, if en {"Record or discard your pending changes first."}
            else {"未登録の変更を登録するか破棄してください。"});
        let replace=take.wav().is_some_and(|wav| d.output.audio.as_deref().is_some_and(|current|
            current!=wav || d.output.offset!=start as i32));
        let caption=std::fs::symlink_metadata(&take.txt).is_ok();
        let mut subtitle=false;
        if replace || caption {
            let mut prompt=match (take.wav().is_some(),en) {
                (true,true)=>format!("Insert audio and lip sync at frame {start}."),
                (true,false)=>format!("{start} F から音声と口パクを配置します。"),
                (false,true)=>format!("Insert lip sync at frame {start}."),
                (false,false)=>format!("{start} F から口パクを配置します。"),
            };
            if replace {
                prompt.push_str(if en {"\nThis will replace the scene audio."}
                    else {"\nこのシーンの音声を差し替えます。"});
            }
            let (yes,no,cancel)=if en {("With subtitle","Without subtitle","Cancel")}
                else {("字幕あり","字幕なし","キャンセル")};
            let buttons=if caption {
                prompt.push_str(if en {"\n\nAdd the matching TXT as a subtitle?"}
                    else {"\n\n同名のTXTから字幕も追加しますか？"});
                Buttons::YesNoCancelCustom(yes.into(),no.into(),cancel.into())
            }else{Buttons::OkCancel};
            match MessageDialog::new().set_parent(&self.window).set_title("VOICEVOX")
                .set_description(prompt).set_buttons(buttons).show(){
                Reply::Yes if caption=>subtitle=true,
                Reply::Custom(s) if s==yes=>subtitle=true,
                Reply::No if caption=>{},
                Reply::Custom(s) if s==no=>{},
                Reply::Ok if !caption=>{},
                _=>return Err(super::tasks::Cancelled.into()),
            }
        }
        let ease=self.prefs.mouth_ease;
        let (slot,track)=take.place(self.dm(),start,subtitle,ease)?;
        self.play=None;
        self.residency.play=None;
        self.dm().seek(start);
        if let Some(track)=track {
            self.audio.player.install(track);
            self.audio.revision+=1;
            self.refresh_media_review(id);
        }
        self.sync_audio();
        self.starter=false;
        self.show_expression(true);
        let _=self.window.emit("voicevox-placed",(id.to_string(),self.d().actor,slot));
        self.display_current()
    }
    pub(super) fn audio_snapshot(&self)->Value{
        let d=self.d();
        let p=&self.audio.player;
        let active=p.path.is_some()&&p.path.as_deref()==d.output.playback_audio();
        let assembled=d.output.scene_sound();
        let name=if assembled{Some(if d.english_ui{"Scene audio".to_owned()}else{"シーンの音声".to_owned()})}
            else{d.output.audio.as_deref().and_then(Path::file_name).map(|n|n.to_string_lossy().into_owned())};
        json!({"name":name,"assembled":assembled,
            "gain":p.volume,"offset":d.output.offset,"muted":self.audio.mute,
            "audition":self.audio.audition,"loading":self.audio.owners.contains_key(&d.mcp_id),
            "revision":self.audio.revision,"ready":active,"range":p.scene_range(d).map(|r|[r.first,r.last]),
            "rangeLabel":p.scene_range(d).map(|r|r.label(d.english_ui)),
            "duration":if active{p.samples.len() as f64/(p.hz.max(1) as f64)}else{0.},
            "hz":if active{p.hz}else{0},"format":if active{p.encoding.as_ref()}else{""}})
    }
    pub(super) fn refresh_audio(&mut self){
        let id=self.d().mcp_id;
        if self.d().output.scene_sound(){
            let edits=crate::export::AudioEdit::list(self.d().output.reel.as_ref().unwrap());
            if self.audio.mix.as_ref().is_some_and(|(owner,list)|*owner==id&&*list==edits){return}
            self.audio.mix=Some((id,edits.clone()));
            self.audio.player.clear_track();
            self.audio.revision+=1;
            self.ticket+=1;
            let ticket=self.ticket;
            let tx=self.tx.clone();
            match std::thread::Builder::new().name("M3WE scene audio".into()).spawn(move||{
                let result=Prepared::sequence(edits);
                let _=tx.send(Mail::Audio{id,ticket,path:PathBuf::new(),assign:false,result});
            }){
                Ok(_)=>{self.audio.owners.insert(id,ticket);}
                Err(e)=>{self.audio.mix=None;self.messages.push(e.to_string());}
            }
            return
        }
        if let Some((owner,_))=self.audio.mix.take(){self.audio.owners.remove(&owner);}
        let path=self.d().output.audio.clone();
        if self.audio.player.path==path{return}
        self.audio.player.clear_track();
        self.audio.revision+=1;
        if !self.audio.owners.contains_key(&self.d().mcp_id)&&let Some(path)=path
            && let Err(e)=self.prepare_audio(path,false){self.messages.push(format!("{e:#}"));}
    }
    fn prepare_audio(&mut self,path:PathBuf,assign:bool)->Result<()> {
        self.prepare_for(self.d().mcp_id,path,assign)
    }
    pub(super) fn prepare_for(&mut self,id:u64,path:PathBuf,assign:bool)->Result<()> {
        let path=crate::project::local(&path,false)?;
        self.ticket+=1;
        let ticket=self.ticket;
        let tx=self.tx.clone();
        std::thread::Builder::new().name("M3WE audio".into()).spawn(move||{
            let result=Prepared::open(&path);
            let _=tx.send(Mail::Audio{id,ticket,path,assign,result});
        })?;
        self.audio.owners.insert(id,ticket);
        Ok(())
    }
    pub(super) fn audio_ready(&mut self,id:u64,ticket:u64,path:PathBuf,assign:bool,result:Result<Prepared>){
        if !self.audio.accept(id,ticket){return}
        let active=self.d().mcp_id==id;
        let Some(d)=self.tabs.iter_mut().find(|d|d.mcp_id==id) else{return};
        match result{
            Ok(track)=>{
                if assign{
                    d.change_audio(Some(path));
                    self.audio.mix=None;
                }
                if active{
                    self.audio.player.install(track);
                    if assign{self.starter=false;}
                    self.audio.revision+=1;
                    self.sync_audio();
                }
                if assign{self.refresh_media_review(id);}
            }
            Err(e)=>self.messages.push(format!("{}  {e:#}",d.name)),
        }
        self.send_state();
    }
    pub(super) fn sync_audio(&mut self){
        let playing=self.play.as_ref().map(|p|(p.epoch,p.from as f64));
        let d=&self.tabs[self.index];
        let a=&mut self.audio;
        if let Err(e)=a.player.sync_native(d,playing,self.play.as_ref().and_then(|p|p.until),a.audition,a.mute){
            a.mute=true;
            let _=a.player.sync_native(d,None,None,false,true);
            let message=if d.english_ui{"Audio playback failed. The sound has been muted."}else{"音声を再生できなかったため、ミュートに切り替えました。"};
            let _=self.window.emit("problem",format!("{message}\n{e:#}"));
        }
    }
    pub(super) fn control_audio(&mut self,control:Control)->Result<()>{
        match control{
            Control::Open=>{
                self.play=None;
                self.residency.play=None;
                self.sync_audio();
                if let Some(path)=self.picker(self.d(),"audio")
                    .add_filter(if self.prefs.english(){"Audio files"}else{"音声ファイル"},&["wav","mp3","flac","m4a","aac","wma","ogg","opus"])
                    .pick_file(){self.picked("audio",&path);self.prepare_audio(path,true)?;}
            }
            Control::Mute=>self.audio.mute=!self.audio.mute,
            Control::Audition=>self.audio.audition=!self.audio.audition,
            Control::Volume{gain}=>{
                ensure!(gain.is_finite(),"音量を確認してください");
                self.audio.player.volume=gain.clamp(0.,1.);
            }
            Control::Offset{frames}=>{
                ensure!((-1_000_000..=1_000_000).contains(&frames),"音声の開始位置を確認してください");
                if frames!=self.d().output.offset{
                    self.dm().set_audio_offset(frames);
                }
            }
            Control::Clear=>{
                let id=self.d().mcp_id;
                self.audio.owners.remove(&id);
                self.audio.player.clear_track();
                let d=self.dm();
                d.change_audio(None);
                self.refresh_audio();
            }
            Control::Range=>{
                let r=self.audio.player.scene_range(self.d()).context("作品に音声を読み込んでください")?;
                self.dm().apply_wave_range(r);
            }
        }
        self.sync_audio();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::Audio;
    #[test]
    fn switching_tracks_or_tabs_keeps_only_the_latest_requested_audio() {
        let mut audio=Audio::default();
        audio.owners.insert(11,1);
        audio.owners.insert(12,2);
        audio.owners.insert(11,3);
        assert!(!audio.accept(11,1));
        assert!(audio.accept(12,2));
        assert!(audio.accept(11,3));
        assert!(!audio.accept(11,3));
        audio.owners.insert(11,4);
        audio.owners.remove(&11);
        assert!(!audio.accept(11,4));
    }
}
