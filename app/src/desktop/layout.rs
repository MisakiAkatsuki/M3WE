//! Dock order and sizes belong to the user's workspace, never to an animation.
//! All views use the same editor, selection, decoder and renderer. A detached
//! viewer receives the one native presentation surface, never a stream of PNGs.
use super::*;
use serde::Serialize;
use std::collections::{BTreeMap,BTreeSet};
use tauri::{WebviewWindowBuilder,WebviewUrl};

#[derive(Debug,Clone,Copy,PartialEq,Eq,PartialOrd,Ord,Serialize,Deserialize)]
#[serde(rename_all="camelCase")]
pub(super) enum Panel { Scene, View, Properties, Timeline }

impl Panel {
    const ALL:[Panel;4]=[Self::Scene,Self::View,Self::Properties,Self::Timeline];
    fn label(self)->&'static str{
        match self{
            Self::Scene=>"panel-scene", Self::View=>"panel-view",
            Self::Properties=>"panel-properties", Self::Timeline=>"panel-timeline",
        }
    }
    fn title(self,english:bool,expression:bool,library:bool)->&'static str{
        let (jp,en)=match self{
            Self::Scene if expression=>("セリフ一覧","Phrases"),
            Self::Scene=>("シーン","Scene"),
            Self::View=>("ビューワー","Viewer"),
            Self::Properties if library=>("プリセット","Presets"),
            Self::Properties if expression=>("表情調整","Expression settings"),
            Self::Properties=>("プロパティ","Properties"),
            Self::Timeline=>("タイムライン","Timeline"),
        };
        if english{en}else{jp}
    }
    pub fn window(self,main:&WebviewWindow)->Option<WebviewWindow>{
        main.get_webview_window(self.label())
    }
}

#[derive(Clone,Debug,PartialEq,Deserialize,Serialize)]
#[serde(default,rename_all="camelCase")]
pub(super) struct Layout {
    order:[Panel;4],
    pub detached:BTreeSet<Panel>,
    sizes:[u32;3],
    bounds:BTreeMap<Panel,(i32,i32,u32,u32)>,
    tall_sides:bool,
    tree:Option<Node>,
}
impl Default for Layout {
    fn default()->Self{
        Self{order:Panel::ALL,detached:Default::default(),sizes:[252,276,326],
            bounds:Default::default(),tall_sides:false,tree:None}
    }
}
impl Layout {
    fn validate(&self)->Result<()>{
        if let Some(tree)=self.tree.as_ref(){
            let mut mask=0;
            ensure!(tree.slots(&mut mask)&&mask==15,"パネルの分割位置を確認してください");
        }
        ensure!(Panel::ALL.iter().all(|p|self.order.contains(p)),"同じパネルを複数の場所に配置できません");
        ensure!(self.detached.len()<4,"メインウィンドウにパネルを1つ残してください");
        ensure!(self.sizes.into_iter().all(|n|(120..=16384).contains(&n)),"パネルのサイズを確認してください");
        Ok(())
    }
    pub fn remember(&mut self,main:&WebviewWindow){
        for &p in &self.detached{
            if let Some(w)=p.window(main) && !w.is_minimized().unwrap_or(true) && !w.is_maximized().unwrap_or(true) &&
                let (Ok(pos),Ok(sz))=(w.outer_position(),w.inner_size()){
                self.bounds.insert(p,(pos.x,pos.y,sz.width,sz.height));
            }
        }
    }
}

// Slots are stable when panels are swapped. A split stores the first child's
// share in ten-thousandths so repeated save/restore never rounds it again.
#[derive(Clone,Copy,Debug,PartialEq,Deserialize,Serialize)]
#[serde(rename_all="lowercase")]
pub(super) enum Axis { X, Y }

#[derive(Clone,Debug,PartialEq,Deserialize,Serialize)]
#[serde(untagged)]
pub(super) enum Node {
    Slot(u8),
    Split(Axis,u16,Box<Node>,Box<Node>),
}
impl Node {
    fn slots(&self,mask:&mut u8)->bool{
        match self {
            Self::Slot(i) if *i<4 && *mask & (1u8<<*i)==0=>{
                *mask |= 1u8<<*i;
                true
            }
            Self::Split(_,share,a,b)=>*share>0 && *share<10000 && a.slots(mask) && b.slots(mask),
            _=>false,
        }
    }
}

#[derive(Clone,Debug,PartialEq,Deserialize,Serialize)]
pub(super) struct Named {
    name:String,
    layout:Layout,
}

#[derive(Deserialize)]
pub(super) struct Draft {
    name:String,
    // None captures the active layout including current detached positions.
    source:Option<usize>,
}
const LIMIT:usize=20;
fn edited_list(current:&[Named],active:&Layout,items:Vec<Draft>)->Result<Vec<Named>>{
    ensure!(items.len()<=LIMIT,"保存できるレイアウトは{LIMIT}件までです");
    let mut names=BTreeSet::new();
    items.into_iter().map(|item|{
        let name=item.name.trim();
        ensure!(!name.is_empty()&&name.encode_utf16().count()<=30&&!name.chars().any(char::is_control),
            "レイアウト名は改行を含めず30文字以内で入力してください");
        ensure!(names.insert(name.to_lowercase()),"同じレイアウト名が使われています");
        let layout=match item.source{
            Some(n)=>&current.get(n).context("レイアウト一覧を開き直してください")?.layout,
            None=>active,
        };
        layout.validate()?;
        Ok(Named{name:name.to_owned(),layout:layout.clone()})
    }).collect()
}

#[derive(Deserialize)]
#[serde(tag="kind",rename_all="camelCase")]
pub(super) enum Change{
    Swap{panel:Panel,with:Panel}, Float{panel:Panel}, Return{panel:Panel},
    Focus{panel:Panel}, Sizes{sizes:[u32;3]}, Sides{tall:bool},
    Arrange{tree:Node,order:[Panel;4],dock:Option<Panel>},
    Apply{name:String},
    SaveList{expected:Vec<Named>,items:Vec<Draft>,apply:Option<usize>},
    Preset{name:String},ReturnAll, Reset, Save, Restore,
}

impl Editor {
    fn panel_title(&self,p:Panel)->String{
        let english=self.prefs.english();
        let title=if p==Panel::Scene && self.d().is_sequence(){
            if english{"Project"}else{"プロジェクト"}
        }else{p.title(english,self.expression,self.library.open)};
        format!("{}  —  {}  —  M3WE",title,self.d().ui_title())
    }
    fn position_panel(w:&WebviewWindow,p:Panel,layout:&Layout){
        if let Some(&(x,y,width,height))=layout.bounds.get(&p)
            && let Ok(monitors)=w.available_monitors()
            && let Some(m)=monitors.iter().find(|m|{
                let pt=m.position();
                x>=pt.x-16 && y>=pt.y-16 && x<pt.x.saturating_add(m.size().width as i32-124)
                    && y<pt.y.saturating_add(m.size().height as i32-54)
            }){
            let _=w.set_size(tauri::PhysicalSize::new(width.min(m.size().width),height.min(m.size().height)));
            let _=w.set_position(tauri::PhysicalPosition::new(x,y));
        }
    }
    fn open_panel(&self,p:Panel,layout:&Layout)->Result<()>{
        if p.window(&self.window).is_some(){return Ok(())}
        let (width,height,minw,minh)=match p{
            Panel::View=>(1080.,680.,480.,300.),
            Panel::Timeline=>(1120.,440.,540.,225.),
            Panel::Properties=>(370.,770.,250.,310.),
            Panel::Scene=>(340.,690.,220.,280.),
        };
        let w=WebviewWindowBuilder::new(self.window.app_handle(),p.label(),WebviewUrl::App("index.html".into()))
            .title(self.panel_title(p)).transparent(p==Panel::View)
            .inner_size(width,height).min_inner_size(minw,minh).resizable(true)
            .center().visible(false).build()?;
        let tx=self.tx.clone();
        w.on_window_event(move|e|match e{
            tauri::WindowEvent::CloseRequested{api,..}=>{
                if tx.send(Mail::Dock(p)).is_ok(){api.prevent_close();}
            }
            tauri::WindowEvent::DragDrop(tauri::DragDropEvent::Drop{paths,..})=>{
                let _=tx.send(Mail::Files{paths:paths.clone(),drop_window:Some(p.label())});
            }
            tauri::WindowEvent::Destroyed=>{let _=tx.send(Mail::Activity(p.label().to_string(),false));}
            _=>{}
        });
        Self::position_panel(&w,p,layout);
        if let Err(e)=w.show(){let _=w.destroy();return Err(e.into())}
        Ok(())
    }
    pub(super) fn restore_panels(&mut self){
        if self.prefs.layout.validate().is_err(){self.prefs.layout=Layout::default();}
        for p in self.prefs.layout.detached.clone(){
            if let Err(e)=self.open_panel(p,&self.prefs.layout){
                self.prefs.layout.detached.remove(&p);
                let msg=if self.prefs.english(){"The panel could not open in a separate window. It is back in the main window."}else{"パネルを別のウィンドウで開けなかったため、メインウィンドウに戻しました。"};
                self.messages.push(format!("{msg}\n{e}"));
            }
        }
    }
    pub(super) fn panel_titles(&mut self){
        if self.prefs.layout.detached.is_empty(){self.panel_names.clear();return}
        for &p in &self.prefs.layout.detached{
            let title=self.panel_title(p);
            if self.panel_names.get(&p)!=Some(&title) && let Some(w)=p.window(&self.window) &&
                w.set_title(&title).is_ok(){
                self.panel_names.insert(p,title);
            }
        }
    }
    pub(super) fn edit_layout(&mut self,op:Change)->Result<()>{
        use Change::*;
        self.prefs.layout.remember(&self.window);
        let mut next=self.prefs.layout.clone();
        let mut library=None;
        let mut quick=None;
        let mut restore_bounds=false;
        match op{
            Swap{panel,with}=>{
                let pos=|p|next.order.iter().position(|&v|v==p).context("パネルの配置が不正です");
                let (a,b)=(pos(panel)?,pos(with)?);
                next.order.swap(a,b);
                next.detached.remove(&panel);
                next.detached.remove(&with);
            }
            Float{panel}=>{next.detached.insert(panel);}
            Return{panel}=>{next.detached.remove(&panel);}
            Focus{panel}=>{
                let w=panel.window(&self.window).context("パネルはメイン画面にあります")?;
                w.unminimize()?;w.set_focus()?;
                return Ok(())
            }
            ReturnAll=>next.detached.clear(),
            Sizes{sizes}=>next.sizes=sizes,
            Sides{tall}=>{next.tall_sides=tall;next.tree=None;}
            Arrange{tree,order,dock}=>{
                ensure!(order==next.order,"配置が変わりました。もう一度操作してください");
                next.tree=Some(tree);
                if let Some(panel)=dock{next.detached.remove(&panel);}
            }
            Reset=>next=Layout::default(),
            Preset{name}=>{
                next=Layout::default();
                match name.as_str(){
                    "animation"=>{next.tall_sides=true;next.sizes[2]=445;}
                    "pose"=>{
                        use Node::{Slot,Split};
                        let columns=Split(Axis::Y,1650,Box::new(Slot(0)),Box::new(Slot(1)));
                        let left=Split(Axis::X,7600,Box::new(columns),Box::new(Slot(3)));
                        next.tree=Some(Split(Axis::X,8300,Box::new(left),Box::new(Slot(2))));
                    }
                    _=>anyhow::bail!("レイアウトを選択してください"),
                }
            }
            Save=>quick=Some(next.clone()),
            Restore=>{
                next=self.prefs.saved_layout.clone().context("保存された配置がありません")?;
                restore_bounds=true;
            }
            Apply{name}=>{
                next=self.prefs.named_layouts.iter().find(|r|r.name==name)
                    .context("保存された配置がありません")?.layout.clone();
                restore_bounds=true;
            }
            SaveList{expected,items,apply}=>{
                ensure!(expected==self.prefs.named_layouts,"レイアウト一覧が変更されました。開き直してください");
                let list=edited_list(&expected,&next,items)?;
                if let Some(i)=apply{
                    next=list.get(i).context("適用するレイアウトを選んでください")?.layout.clone();
                    restore_bounds=true;
                }
                library=Some(list);
            }
        }
        next.validate()?;
        let before=self.prefs.layout.clone();
        let mut added=vec![];
        for &p in next.detached.difference(&before.detached){
            if let Err(e)=self.open_panel(p,&next){
                for p in added {if let Some(w)=Panel::window(p,&self.window){let _=w.destroy();}}
                return Err(e)
            }
            added.push(p);
        }
        let persisted=library.is_some()||quick.is_some();
        if persisted{
            let mut prefs=self.prefs.clone();
            if let Some(list)=library{prefs.named_layouts=list;}
            if quick.is_some(){prefs.saved_layout=quick;}
            prefs.layout=next.clone();
            if let Err(e)=prefs.save(){
                for p in added {if let Some(w)=Panel::window(p,&self.window){let _=w.destroy();}}
                return Err(e.context("レイアウトを保存できませんでした"));
            }
            self.prefs.named_layouts=prefs.named_layouts;
            self.prefs.saved_layout=prefs.saved_layout;
        }
        if restore_bounds{
            for &p in next.detached.intersection(&before.detached){
                if let Some(w)=p.window(&self.window){
                    let _=w.unminimize();
                    let _=w.unmaximize();
                    Self::position_panel(&w,p,&next);
                }
            }
        }
        if before.detached.contains(&Panel::View)!=next.detached.contains(&Panel::View){
            self.cancel_grab();
            self.display=None;
            self.rect=Rect::default();
        }
        for &p in before.detached.difference(&next.detached){
            if let Some(w)=p.window(&self.window){w.destroy()?;}
            self.work_preview.drop_targets.remove(p.label());
            self.panel_names.remove(&p);
        }
        self.prefs.layout=next;
        if !persisted && let Err(e)=self.prefs.save(){
            let msg=if self.prefs.english(){"Could not save the panel layout for the next time you open M3WE."}else{"次回の起動時に使うパネルの配置を保存できませんでした。"};
            self.messages.push(format!("{msg}\n{e}"));
        }
        Ok(())
    }
}
