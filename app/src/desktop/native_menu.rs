//! Use the platform menu attached to the top-level window. The webview sends a
//! description when command availability changes, never during frame ticks.
use serde::Deserialize;
use std::sync::Mutex;
use tauri::{WebviewWindow,Emitter};
use tauri::menu::{Menu,MenuItem,CheckMenuItem,Submenu,PredefinedMenuItem};

#[derive(Deserialize,Clone,PartialEq)]
pub(super) struct Group {
    title:String,
    rows:Vec<Row>,
}
#[derive(Deserialize,Clone,PartialEq)]
#[serde(untagged)]
enum Row {
    Heading(String),
    Command { text:String, enabled:bool, checked:Option<bool>, #[serde(default)] application:bool },
}
enum Entry {
    Action(MenuItem<tauri::Wry>),
    Check(CheckMenuItem<tauri::Wry>),
}
struct Installed {
    groups:Vec<Group>,
    items:Vec<(usize,usize,Entry)>,
}
#[derive(Default)]
pub(super) struct Bar(Mutex<Option<Installed>>);

fn same_shape(a:&[Group],b:&[Group])->bool{
    a.len()==b.len() && a.iter().zip(b).all(|(old,new)|{
        old.title==new.title && old.rows.len()==new.rows.len() &&
            old.rows.iter().zip(&new.rows).all(|(a,b)|match(a,b){
                (Row::Heading(left),Row::Heading(right))=>left==right,
                (Row::Command{checked:l,application:x,..},Row::Command{checked:r,application:y,..})=>x==y && l.is_some()==r.is_some(),
                _=>false,
            })
    })
}

// AppKit dispatches text commands through the first responder after the
// webview has had a chance to handle timeline and scene shortcuts.
#[cfg(target_os = "macos")]
fn text_commands(window: &WebviewWindow, edit: &Submenu<tauri::Wry>, japanese: bool) -> tauri::Result<()> {
    let section = Submenu::new(window, if japanese { "テキスト編集" } else { "Text Editing" }, true)?;
    let title = |label: &'static str| japanese.then_some(label);
    section.append(&PredefinedMenuItem::undo(window, title("取り消す"))?)?;
    section.append(&PredefinedMenuItem::redo(window, title("やり直す"))?)?;
    section.append(&PredefinedMenuItem::separator(window)?)?;
    section.append(&PredefinedMenuItem::cut(window, title("カット"))?)?;
    section.append(&PredefinedMenuItem::copy(window, title("コピー"))?)?;
    section.append(&PredefinedMenuItem::paste(window, title("ペースト"))?)?;
    section.append(&PredefinedMenuItem::select_all(window, title("すべてを選択"))?)?;
    edit.append(&PredefinedMenuItem::separator(window)?)?;
    edit.append(&section)
}

impl Installed {
    fn install(window:&WebviewWindow,groups:Vec<Group>)->tauri::Result<Self>{
        super::startup::mark("menu-start");
        let menu=Menu::new(window)?;
        let mut items=vec![];
        #[cfg(target_os = "macos")]
        {
            // The first submenu is always the macOS application menu. Do not
            // let macOS rename the editor's File menu or swallow its actions.
            let app = Submenu::new(window, "M3WE", true)?;
            let japanese = groups[0].title.contains("ファイル");
            let about = tauri::menu::AboutMetadata {
                version: Some(super::updates::version_label(env!("CARGO_PKG_VERSION"))),
                // An omitted build number makes AppKit append CFBundleVersion.
                short_version: Some(String::new()),
                ..Default::default()
            };
            app.append(&PredefinedMenuItem::about(window, None, Some(about))?)?;
            app.append(&PredefinedMenuItem::separator(window)?)?;
            for (g,group) in groups.iter().enumerate(){
                for (i,row) in group.rows.iter().enumerate(){
                    if let Row::Command{text,enabled,application:true,..}=row{
                        let v=MenuItem::with_id(window,format!("m3we-{g}-{i}"),text,*enabled,Some("Cmd+Comma"))?;
                        app.append(&v)?;
                        items.push((g,i,Entry::Action(v)));
                        app.append(&PredefinedMenuItem::separator(window)?)?;
                    }
                }
            }
            app.append(&PredefinedMenuItem::services(window, None)?)?;
            app.append(&PredefinedMenuItem::separator(window)?)?;
            app.append(&PredefinedMenuItem::hide(window, None)?)?;
            app.append(&PredefinedMenuItem::hide_others(window, None)?)?;
            app.append(&PredefinedMenuItem::show_all(window, None)?)?;
            app.append(&PredefinedMenuItem::separator(window)?)?;
            app.append(&MenuItem::with_id(window, "quit-editor",
                if japanese { "M3WE を終了" } else { "Quit M3WE" }, true, Some("Cmd+Q"))?)?;
            menu.append(&app)?;
        }
        for (g,group) in groups.iter().enumerate(){
            // A sequence omits scene-only groups. Keep the original indices for
            // command dispatch and Windows access keys across scope changes.
            if group.rows.is_empty(){continue}
            let top=Submenu::new(window,&group.title,true)?;
            let mut child=None;
            for (i,row) in group.rows.iter().enumerate(){
                match row{
                    Row::Heading(s) if s.is_empty()=>{
                        child=None;
                        top.append(&PredefinedMenuItem::separator(window)?)?;
                    }
                    Row::Heading(s)=>{
                        let section=Submenu::new(window,s,true)?;
                        top.append(&section)?;
                        child=Some(section);
                    }
                    #[cfg(target_os = "macos")]
                    Row::Command{application:true,..}=>continue,
                    Row::Command{text,enabled,checked,..}=>{
                        let parent=child.as_ref().unwrap_or(&top);
                        let id=format!("m3we-{g}-{i}");
                        // Windows displays a tab-delimited shortcut on the right.
                        // Keep dispatch inside the editor so IME and text entry
                        // do not pass through a second global accelerator table.
                        let entry=if let Some(checked)=checked{
                            let v=CheckMenuItem::with_id(window,id,text,*enabled,*checked,None::<&str>)?;
                            parent.append(&v)?;
                            Entry::Check(v)
                        }else{
                            let v=MenuItem::with_id(window,id,text,*enabled,None::<&str>)?;
                            parent.append(&v)?;
                            Entry::Action(v)
                        };
                        items.push((g,i,entry))
                    }
                }
            }
            #[cfg(target_os = "macos")]
            if matches!(group.title.as_str(), "編集" | "Edit") {
                text_commands(window, &top, group.title == "編集")?;
            }
            menu.append(&top)?;
        }
        #[cfg(target_os = "macos")]
        {
            use tauri::Manager;
            window.app_handle().set_menu(menu)?;
        }
        #[cfg(windows)]
        {
        // SetMenu consumes non-client space. Preserve the restored client size
        // once so a normal window does not shrink on every launch.
        let first=window.menu().is_none();
        let size=window.inner_size()?;
        window.set_menu(menu)?;
        if first&&!window.is_maximized()? && !window.is_minimized()? && !window.is_fullscreen()? && size.width>0 && size.height>0{
            window.set_size(size)?;
        }
        }
        super::startup::mark("menu-ready");
        Ok(Self{groups,items})
    }
    fn update(&mut self,groups:Vec<Group>,recheck:bool)->tauri::Result<()>{
        for (g,i,item) in &self.items{
            let prev=&self.groups[*g].rows[*i];
            let next=&groups[*g].rows[*i];
            if prev==next && !recheck{continue}
            let Row::Command{text,enabled,checked,..}=next else{continue};
            let Row::Command{text:old,enabled:prior,checked:was,..}=prev else{continue};
            match item{
                Entry::Action(v)=>{
                    if text!=old{v.set_text(text)?;}
                    if enabled!=prior{v.set_enabled(*enabled)?;}
                }
                Entry::Check(v)=>{
                    if text!=old{v.set_text(text)?;}
                    if enabled!=prior{v.set_enabled(*enabled)?;}
                    if let Some(on)=checked{
                        if checked!=was || (recheck && v.is_checked()?!=*on){v.set_checked(*on)?;}
                    }
                }
            }
        }
        self.groups=groups;
        Ok(())
    }
}

#[tauri::command]
pub(super) fn sync_menu(window:WebviewWindow,state:tauri::State<'_,Bar>,groups:Vec<Group>,recheck:bool)->Result<(),String>{
    if window.label()!="main" || groups.is_empty() || groups.len()>24 ||
       groups.iter().any(|g|g.title.is_empty()||g.rows.len()>120){
        return Err("メニューの項目を確認してください".into())
    }
    super::startup::mark("menu-sync");
    let mut bar=state.0.lock().map_err(|_|"メニューを更新できません")?;
    if let Some(current)=bar.as_mut().filter(|b|same_shape(&b.groups,&groups)){
        current.update(groups,recheck).map_err(|e|e.to_string())?;
    }else{
        *bar=Some(Installed::install(&window,groups).map_err(|e|e.to_string())?);
    }
    super::startup::mark("menu-ready");
    Ok(())
}

pub(super) fn listen(window:&WebviewWindow){
    #[cfg(target_os = "macos")]
    {
        use tauri::Manager;
        window.app_handle().on_menu_event(|app, event| {
            let id: &str = event.id().as_ref();
            if let Some(main) = app.get_webview_window("main") {
                if id == "quit-editor" { let _ = main.close(); }
                else if id.starts_with("m3we-") { let _ = main.emit("menu-action", id); }
            }
        });
    }
    #[cfg(windows)]
    window.on_menu_event(|window,event|{
        let id:&str=event.id().as_ref();
        if window.label()=="main" && id.starts_with("m3we-"){
            let _=window.emit("menu-action",id);
        }
    });
}
