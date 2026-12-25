//! An extra surface for the output frame, plus editor-only display options.
//! The window never receives video frames over IPC.
use super::*;
use serde::Serialize;
use tauri::{WebviewUrl,WebviewWindowBuilder};

#[derive(Default)]
pub(super) struct Rate {
    since: Option<Instant>,
    last: Option<u32>,
    frames: u32,
    pub fps: Option<f32>,
}
impl Rate {
    pub fn record(&mut self, time:f32, instant:Instant) {
        let start=*self.since.get_or_insert(instant);
        if self.last.replace(time.to_bits())!=Some(time.to_bits()) && instant>start {
            self.frames+=1;
        }
        let elapsed=instant.saturating_duration_since(start).as_secs_f32();
        if elapsed>=0.5 {
            self.fps=Some(self.frames as f32/elapsed);
            self.since=Some(instant);
            self.frames=0;
        }
    }
}

#[derive(Clone,Deserialize,Serialize)]
#[serde(default,rename_all="camelCase")]
pub(super) struct Options {
    pub show:Option<bool>,
    pub frame:bool,
    pub time:bool,
    pub fps:bool,
    pub counts:bool,
    pub saver:bool,
    pub anchor:[f32;2],
    pub size:usize,
}
impl Default for Options {
    fn default()->Self{
        Self{show:None,frame:false,time:false,fps:true,counts:false,saver:false,anchor:[1.,1.],size:1}
    }
}

#[derive(Deserialize,Clone,Copy)]
#[serde(rename_all="camelCase")]
pub(super) enum Toggle { Show, Frame, Time, Fps, Counts, Saver, Size, Window, Fullscreen, Escape, Close, Pin }

#[derive(Clone,Copy)]
pub(super) enum Event { Size(u32,u32), Close }

pub(super) struct Monitor {
    pub surface:Option<Display>,
    window:WebviewWindow,
    title:String,
    size:(u32,u32),
    pub full:bool,
    pub pin:bool,
    previous:bool,
}

impl Monitor {
    pub fn prepare(&mut self,gpu:&Renderer,aspect:f32,cap:u32,light:bool)->Result<Option<(&mut Display,Rect,(u32,u32))>>{
        let (cw,ch)=self.size;
        if cw<2||ch<2{return Ok(None)}
        let h=(ch as f32).min(cw as f32/aspect);
        let (w,h)=(((h*aspect).round() as u32).clamp(2,cw),(h.round() as u32).clamp(2,ch));
        let area=Rect{x:(cw-w)/2,y:(ch-h)/2,w,h,client_w:cw,client_h:ch,light,monitor:None};
        if self.surface.is_none(){self.surface=Some(Display::open(self.window.clone(),gpu,area)?);}
        Ok(self.surface.as_mut().map(|display|(display,area,crate::render::present::fit_preview(w,h,cap))))
    }
    fn fullscreen(&mut self,set:bool)->Result<()>{
        self.window.set_fullscreen(set)?;
        self.full=set;
        Ok(())
    }
    fn name(d:&Document)->String{
        format!("{}  —  {}  —  M3WE",if d.english_ui{"Camera output"}else{"出力カメラ"},d.ui_title())
    }
}

impl Editor {
    fn create_monitor(&mut self,fullscreen:bool)->Result<()> {
        let title=Monitor::name(self.d());
        let window=WebviewWindowBuilder::new(self.window.app_handle(),"output",WebviewUrl::App("index.html".into()))
            .title(&title).transparent(true).inner_size(848.,477.).min_inner_size(280.,158.)
            .resizable(true).center().visible(false).build()?;
        let tx=self.tx.clone();
        window.on_window_event(move|e|match e{
            tauri::WindowEvent::Resized(s)=>{let _=tx.send(Mail::Screen(Event::Size(s.width,s.height)));}
            tauri::WindowEvent::CloseRequested{api,..}=>{
                if tx.send(Mail::Screen(Event::Close)).is_ok(){api.prevent_close();}
            }
            _=>{}
        });
        let open=||->Result<(u32,u32)>{
            if fullscreen{window.set_fullscreen(true)?;}
            window.show()?;
            let size=window.inner_size()?;
            Ok((size.width,size.height))
        };
        let size=match open(){Ok(size)=>size,Err(e)=>{let _=window.destroy();return Err(e)}};
        self.monitor=Some(Monitor{window,title,size,surface:None,full:fullscreen,pin:false,previous:!fullscreen});
        Ok(())
    }
    pub(super) fn monitor_title(&mut self) {
        if let Some(m)=&mut self.monitor {
            let title=Monitor::name(&self.tabs[self.index]);
            if m.title!=title && m.window.set_title(&title).is_ok(){m.title=title;}
        }
    }
    pub(super) fn close_monitor(&mut self)->Result<()> {
        if let Some(mut m)=self.monitor.take(){
            m.surface=None;
            m.window.destroy()?;
        }
        Ok(())
    }
    pub(super) fn screen_event(&mut self,event:Event){
        let Some(m)=&mut self.monitor else{return};
        match event {
            Event::Size(w,h)=>{
                if m.size!=(w,h) {m.size=(w,h);self.recompose=true;}
            }
            Event::Close=>{
                if let Err(e)=self.close_monitor(){self.problem(e);}
                self.recompose=true;
                self.send_state();
            }
        }
    }
    pub(super) fn display_options(&mut self,item:Toggle,at:Option<[f32;2]>)->Result<()> {
        use Toggle::*;
        let o=&mut self.prefs.overlay;
        match item {
            Show=>{
                let enabled=!o.show.unwrap_or(self.tabs[self.index].pmm_view.info);
                o.show=Some(enabled);
                if enabled&&!(o.frame||o.time||o.fps||o.counts){o.frame=true;o.time=true;}
            }
            Size=>{
                if let Some(point)=at{
                    ensure!(point.iter().all(|v|v.is_finite()),"小窓の位置が不正です");
                    o.anchor=point.map(|v|v.clamp(0.,1.));
                }else{o.size=(o.size.min(2)+1)%3;}
            }
            Frame|Time|Fps|Counts=>{
                let flag=match item{Frame=>&mut o.frame,Time=>&mut o.time,Fps=>&mut o.fps,_=>&mut o.counts};
                *flag=!*flag;
                if *flag{o.show=Some(true);}
                else if !(o.frame||o.time||o.fps||o.counts){o.show=Some(false);}
            }
            Saver=>o.saver=!o.saver,
            Pin=>{
                if let Some(m)=&mut self.monitor{
                    m.window.set_always_on_top(!m.pin)?;
                    m.pin=!m.pin;
                }
                return Ok(())
            }
            Window|Fullscreen|Escape|Close=>{
                if let Some(m)=&mut self.monitor{
                    if item.is_full() && !m.full{
                        m.previous=true;
                        m.fullscreen(true)?;
                    }else if !matches!(item,Close)&&m.full && (m.previous||matches!(item,Window)){
                        m.fullscreen(false)?;
                    }else{self.close_monitor()?;}
                }else if matches!(item,Window|Fullscreen){
                    self.create_monitor(item.is_full())?;
                }
                self.recompose=true;
                return Ok(())
            }
        }
        self.prefs.save()
    }
    pub(super) fn throttle(&self)->bool{
        if !self.prefs.overlay.saver || self.bench.is_some() || self.exporting.is_some() ||
            self.monitor.is_some() || self.prefs.layout.detached.contains(&layout::Panel::View){return false}
        let d=self.d();
        if d.physics.runs(true,false) && d.scene.actors.iter().any(|a|!a.model.bodies.is_empty()){return false}
        #[cfg(windows)] {
            use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow,GetWindowThreadProcessId};
            let mut pid=0;
            unsafe {
                let hwnd=GetForegroundWindow();
                if !hwnd.0.is_null(){GetWindowThreadProcessId(hwnd,Some(&mut pid));}
            }
            pid!=std::process::id()
        }
        #[cfg(not(windows))] { !self.window.is_focused().unwrap_or(true) }
    }
}
impl Toggle {
    fn is_full(self)->bool{matches!(self,Self::Fullscreen)}
}
