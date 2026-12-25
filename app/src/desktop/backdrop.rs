use super::*;
use crate::{ui::output_tools::BackdropRequest,export::Plate};
use crate::camera_follow::{WorkBackground, WorkBackgroundMode};
use crate::export::{Job, PlateLayer};

const IMAGES:&[&str]=&["png","jpg","jpeg","bmp","tga","tif","tiff","dds"];
const MEDIA:&[&str]=&["avi","mp4","wmv","mov","m4v","mkv","png","jpg","jpeg","bmp","tga","tif","tiff","dds"];

#[derive(Deserialize)]
#[serde(tag="kind",rename_all="camelCase")]
pub(super) enum Control{
    Open{still:bool}, Clear{still:bool}, Toggle, Order, Color{rgb:[u8;3]}, Screen{mode:i32},
    StartHere, GoToStart, Reset{still:bool},
    WorkMode{mode:WorkBackgroundMode}, WorkColor{rgb:[u8;3]},
    OpenReference, ClearReference, ResetReference, ReferenceHere,
    PlaceReference{x:Option<i32>,y:Option<i32>,scale:Option<f32>,opacity:Option<f32>,
        cover:Option<bool>,flip:Option<bool>,offset:Option<i32>},
    Place{still:bool,x:i32,y:i32,scale:f32,opacity:f32,cover:bool,flip:bool,visible:bool,offset:i32}
}
fn basename(path:&Path)->String{path.file_name().unwrap_or_default().to_string_lossy().into_owned()}

struct Pending {
    tab: u64,
    path: PathBuf,
    // Only a deliberate replacement edits the scene. Reopening saved media
    // and undoing edits just populate the decoder, even when loading fails.
    before: Option<WorkBackground>,
}

#[derive(Default)]
pub(super) struct WorkPreview {
    pub(super) drop_targets: std::collections::BTreeMap<String,u64>,
    ticket: u64,
    pending: Option<Pending>,
    source: Option<(u64, PathBuf)>,
    failed: bool,
    plate: Plate,
    // Private layout for the display surface. Never assigned to Document.output.
    layout: Job,
}

impl WorkPreview {
    pub(super) fn cancel_replacement(&mut self,tab:u64) {
        if self.pending.as_ref().is_some_and(|item|item.tab==tab && item.before.is_some()){
            self.pending=None;
            self.ticket=self.ticket.wrapping_add(1);
        }
    }
    fn matches(&self, tab: u64, path: &Path) -> bool {
        self.source.as_ref().is_some_and(|(id,p)| *id == tab && p == path)
    }

    fn load(&mut self, tx: &clock::Inbox, d: &Document, path: PathBuf, replace: bool) -> Result<()> {
        let tx = tx.clone();
        let ticket = self.ticket.wrapping_add(1);
        let bg = &d.output_state.work_background;
        let frame = f64::from(d.frame) - f64::from(bg.offset);
        let pending = Pending { tab: d.mcp_id, path: path.clone(), before: replace.then(|| bg.clone()) };
        std::thread::Builder::new().name("M3WE work reference".into()).spawn(move || {
            let ready = (|| {
                ensure!(path.is_absolute() && MEDIA.contains(&crate::project::extension(&path).as_str()),
                        "画像または動画を選択してください");
                let checked = crate::project::local(&path, false)?;
                let plate = Plate::checked_replacement(&checked, false, frame)?;
                Ok((checked, plate))
            })();
            let _ = tx.send(Mail::WorkReference { ticket, ready });
        })?;
        self.pending = Some(pending);
        self.ticket = ticket;
        Ok(())
    }

    pub(super) fn show(&mut self, tx: &clock::Inbox, d: &Document, frame: f32, playing: bool,
                       display: &mut Display, gpu: &Renderer) -> Result<bool> {
        let bg = &d.output_state.work_background;
        self.layout.background = bg.color;
        self.layout.use_plate = true;
        let Some(p) = bg.reference() else {
            self.clear(display);
            return Ok(true);
        };
        if !self.matches(d.mcp_id, &p.path) {
            display.clear_reference();
            if !self.pending.as_ref().is_some_and(|r| r.before.is_some() || (r.tab == d.mcp_id && r.path == p.path)) {
                self.load(tx, d, p.path.clone(), false)?;
            }
            return Ok(true);
        }
        if self.failed || p.opacity == 0. {
            display.clear_reference();
            return Ok(true);
        }
        let j = &mut self.layout;
        j.plate_base = [d.scene.width, d.scene.height];
        j.plate_offset = bg.offset;
        j.plate_x = p.x;
        j.plate_y = p.y;
        j.plate_scale = p.scale;
        j.plate_cover = p.cover;
        j.plate_flip = p.flip;
        j.plate_opacity = p.opacity;
        let Some(at) = self.plate.preview_time(j, frame, playing)? else { return Ok(false) };
        display.upload_reference(gpu, self.plate.preview_sources(j, at)?)?;
        Ok(true)
    }

    pub(super) fn clear(&mut self, display: &mut Display) {
        display.clear_reference();
        self.source = None;
        self.failed = false;
        self.plate = Plate::default();
        self.layout.plate = None;
    }

    pub(super) fn layout(&self) -> &Job { &self.layout }

    pub(super) fn fail(&mut self, d: &Document, display: &mut Display) {
        self.clear(display);
        self.source = d.output_state.work_background.reference().map(|p| (d.mcp_id,p.path.clone()));
        self.failed = true;
    }
}

impl Editor{
    pub(super) fn dropped_files(&mut self, window:&str, paths:Vec<PathBuf>)->Result<()> {
        let d=self.d();
        if self.work_preview.drop_targets.get(window)==Some(&d.mcp_id) && !d.is_sequence() && !self.expression
            && !self.composite.open(d)
            && paths.iter().any(|p| MEDIA.contains(&crate::project::extension(p).as_str())) {
            ensure!(paths.len()==1, if d.english_ui {"Drop one tracing image or video at a time."}
                else {"トレース用の画像・動画は1つずつドロップしてください。"});
            return self.work_preview.load(&self.tx,&self.tabs[self.index],paths.into_iter().next().unwrap(),true);
        }
        if self.dialog.is_some(){return Ok(())}
        self.queue_files(paths)
    }

    pub(super) fn finish_reference(&mut self, ticket: u64, ready: Result<(PathBuf,Plate)>) {
        if self.work_preview.ticket != ticket || self.shutdown { return; }
        let Some(Pending { tab, path, before }) = self.work_preview.pending.take() else { return };
        let current = self.d().mcp_id;
        let Some(i) = self.tabs.iter().position(|d| {
            if d.mcp_id != tab { return false; }
            let bg = &d.output_state.work_background;
            match &before {
                Some(expected) => expected == bg,
                None => tab == current && bg.reference().is_some_and(|p| p.path == path),
            }
        }) else {
            // An intervening edit or scene switch wins, including an undo.
            self.recompose = true;
            self.send_state();
            return;
        };
        let d = &mut self.tabs[i];
        let replace = before.is_some();
        match ready {
            Ok((checked, plate)) => {
                if replace {
                    d.edit_work_background(|b| {
                        let layer = b.layer.get_or_insert_with(|| PlateLayer { opacity: 0.65, ..Default::default() });
                        layer.path = checked.clone();
                        if !Plate::is_movie(&checked) { b.offset = 0; }
                        b.mode = WorkBackgroundMode::Reference;
                    });
                }
                if i == self.index {
                    if replace { self.starter = false; }
                    if let Some(display) = &mut self.display { display.clear_reference(); }
                    self.work_preview.source = Some((tab, if replace { checked.clone() } else { path }));
                    self.work_preview.failed = false;
                    self.work_preview.plate = plate;
                    self.work_preview.layout.plate = Some(checked);
                }
            }
            Err(e) if replace => self.messages.push(format!("{e:#}")),
            Err(_) => {
                self.work_preview.source = Some((tab,path));
                self.work_preview.failed = true;
                self.work_preview.plate = Plate::default();
                self.work_preview.layout.plate = None;
            }
        }
        if self.play.is_none() && let Err(e) = self.display_current() { self.problem(e); }
        self.send_state();
    }

    pub(super) fn backdrop_snapshot(&self)->Value{
        let d = self.d();
        let j = &d.output;
        let bg = &d.output_state.work_background;
        let layer = bg.layer.as_ref().map(|p|json!({
            "name":basename(&p.path),"visible":true,"x":p.x,"y":p.y,"scale":p.scale,
            "cover":p.cover,"flip":p.flip,"opacity":p.opacity,"movie":Plate::is_movie(&p.path),
            "missing":self.work_preview.failed && self.work_preview.matches(d.mcp_id, &p.path)
        }));
        let work = json!({"mode":bg.mode,"color":bg.color,"layer":layer,"offset":bg.offset,
            "basis":[d.scene.width,d.scene.height],
            "loading":self.work_preview.pending.as_ref().is_some_and(|r|r.tab==d.mcp_id)});
        let primary=j.plate.as_deref().map(|p|json!({
            "name":basename(p),"visible":j.plate_visible,"x":j.plate_x,"y":j.plate_y,
            "scale":j.plate_scale,"cover":j.plate_cover,"flip":j.plate_flip,"opacity":j.plate_opacity,
            "movie":Plate::is_movie(p)
        }));
        let still=j.still_plate.as_ref().map(|p|json!({
            "name":basename(&p.path),"visible":p.visible,"x":p.x,"y":p.y,"scale":p.scale,
            "cover":p.cover,"flip":p.flip,"opacity":p.opacity,"movie":false
        }));
        json!({"loading":self.dialog.as_ref().is_some_and(|p|p.pending),"primary":primary,"still":still,"top":j.still_on_top,"active":j.use_plate,"offset":j.plate_offset,
            "color":j.background,"screen":j.style.screen_mode,"work":work,
            "basis":[self.d().backdrop_basis(false),self.d().backdrop_basis(true)]})
    }

    pub(super) fn open_background(&mut self,path:PathBuf,still:bool)->Result<()>{
        self.background_for(self.index,path,still)
    }
    pub(super) fn background_for(&mut self,i:usize,path:PathBuf,still:bool)->Result<()>{
        let d=&self.tabs[i];
        let tab=d.mcp_id;
        let job=BackdropRequest::new(d,path,still);
        let session=self.dialog.as_ref().filter(|p|p.tool==dialog::Tool::Background);
        ensure!(session.is_none_or(|p|!p.pending),"背景の読み込み中です");
        let session=session.map(|p|p.id.clone());
        let tx=self.tx.clone();
        std::thread::Builder::new().name("M3WE plate".into()).spawn(move||{
            let _=tx.send(Mail::Background{tab,session,ready:job.read()});
        })?;
        if let Some(p)=self.dialog.as_mut().filter(|p|p.tool==dialog::Tool::Background){p.pending=true;}
        Ok(())
    }
    pub(super) fn control_background(&mut self,c:Control)->Result<()>{
        use Control::*;
        match c{
            Open{still}=>{
                let mut dialog=self.picker(self.d(),"background");
                if !still{dialog=dialog.add_filter("Media",MEDIA);}
                if let Some(path)=dialog.add_filter("Image",IMAGES).pick_file(){
                    self.picked("background",&path);
                    self.open_background(path,still)?;
                }
            }
            WorkMode{mode}=>{
                ensure!(mode!=WorkBackgroundMode::Reference||self.d().output_state.work_background.layer.is_some(),"画像または動画を選択してください");
                self.dm().edit_work_background(|b| b.mode=mode);
            }
            WorkColor{rgb}=>self.dm().edit_work_background(|b| b.color=rgb),
            OpenReference=>{
                let title=if self.d().english_ui{"Work view only — choose an image or video"}else{"操作ビュー用の画像・動画を選択"};
                if let Some(path)=self.picker(self.d(),"reference").set_title(title).add_filter("Media",MEDIA).pick_file(){
                    self.picked("reference",&path);
                    self.work_preview.load(&self.tx,&self.tabs[self.index],path,true)?;
                }
            }
            ClearReference=>self.dm().edit_work_background(|b|{
                b.layer=None;b.offset=0;
                if b.mode==WorkBackgroundMode::Reference{b.mode=WorkBackgroundMode::Output;}
            }),
            ResetReference=>self.dm().edit_work_background(|b|{
                if let Some(p)=&mut b.layer{p.x=0;p.y=0;p.scale=1.;}
            }),
            ReferenceHere=>{
                let at=self.d().frame.min(1_000_000) as i32;
                self.dm().edit_work_background(|b|b.offset=at);
            }
            PlaceReference{x,y,scale,opacity,cover,flip,offset}=>{
                ensure!(scale.is_none_or(|v|(0.01..=100.).contains(&v))
                    &&opacity.is_none_or(|v|(0.0..=1.).contains(&v)),"背景の大きさと不透明度を確認してください");
                ensure!([x,y,offset].iter().flatten().all(|v|(-1000000..=1000000).contains(v)),"位置が範囲外です");
                self.dm().edit_work_background(|b|{
                    if let Some(p)=&mut b.layer{
                        p.x=x.unwrap_or(p.x);
                        p.y=y.unwrap_or(p.y);
                        p.scale=scale.unwrap_or(p.scale);
                        p.opacity=opacity.unwrap_or(p.opacity);
                        p.cover=cover.unwrap_or(p.cover);
                        p.flip=flip.unwrap_or(p.flip);
                        b.offset=offset.unwrap_or(b.offset);
                    }
                });
            }
            Clear{still}=>self.dm().edit_backdrop(|j|{
                if still{j.still_plate=None;j.still_on_top=false}else{j.plate=None;j.plate_offset=0;}
            }),
            Toggle=>self.dm().edit_backdrop(|j|j.use_plate^=true),
            Order=>self.dm().edit_backdrop(|j|j.still_on_top^=true),
            Color{rgb}=>self.dm().set_background_color(rgb),
            Screen{mode}=>{ensure!((0..=3).contains(&mode),"スクリーンの設定が不正です");self.dm().set_screen_mode(mode);}
            StartHere=>self.dm().start_backdrop_movie_here(),
            GoToStart=>{
                let start=self.d().movie_start_frame().context("動画の開始位置が作品の範囲外です")?;
                self.dm().discard_pose();
                self.dm().seek(start);
            }
            Reset{still}=>self.dm().edit_backdrop(|j|{
                if still {
                    if let Some(p)=&mut j.still_plate {p.x=0;p.y=0;p.scale=1.;}
                } else {j.plate_x=0;j.plate_y=0;j.plate_scale=1.;}
            }),
            Place{still,x,y,scale,opacity,cover,flip,visible,offset}=>{
                ensure!((0.01..=100.).contains(&scale)&&(0.0..=1.).contains(&opacity),"背景の大きさと不透明度を確認してください");
                ensure!([x,y,offset].iter().all(|v|(-1000000..=1000000).contains(v)),"位置が範囲外です");
                self.dm().edit_backdrop(|j|{
                    if still{
                        if let Some(p)=&mut j.still_plate{
                            p.x=x;p.y=y;p.scale=scale;p.opacity=opacity;p.cover=cover;p.flip=flip;p.visible=visible;
                        }
                    }else{
                        j.plate_x=x;j.plate_y=y;j.plate_scale=scale;j.plate_opacity=opacity;
                        j.plate_cover=cover;j.plate_flip=flip;j.plate_visible=visible;j.plate_offset=offset;
                    }
                });
            }
        }
        Ok(())
    }
}
