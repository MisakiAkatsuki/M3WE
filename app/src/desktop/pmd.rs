//! A copy editor has its own undo-independent draft. Only verified PMD
//! metadata, never the mesh, crosses the worker channel.
use super::*;
use crate::ui::pmd_panel::extension::{Draft,shared};
use crate::model::{Model,Body,JointLimit};

#[derive(Deserialize)]
#[serde(tag="cmd",rename_all="camelCase")]
pub(super) enum Command {
    Open, Close, Save, UseCopy,
    English{labels:Vec<(usize,String)>}, Toon{index:usize,value:String},
    SelectToon{index:usize}, Shared{index:usize},
    Body{index:usize,value:Body}, Joint{index:usize,value:JointLimit},
    Delete{index:usize,joint:bool},
}
pub(super) enum Response {
    Ready(u64,Result<Draft>),
    Written(u64,Result<PathBuf>),
}

struct Panel {
    id:u64, actor:usize, revision:u64, source:Model, draft:Option<Draft>,
    busy:bool, written:Option<PathBuf>,
}
#[derive(Default)]
pub(super) struct Pmd {
    next:u64, panel:Option<Panel>,
}
impl Pmd {
    pub(super) fn open(&self)->bool{self.panel.is_some()}
    pub(super) fn writing(&self)->bool{self.panel.as_ref().is_some_and(|p|p.busy && p.draft.is_some())}
    pub(super) fn dirty(&self)->bool{self.panel.as_ref().is_some_and(|p|p.written.is_none()&&p.draft.as_ref().is_some_and(|d|d.changed(&p.source)))}
    pub(super) fn data(&self)->Value{
        let Some(p)=self.panel.as_ref() else{return Value::Null};
        let Some(d)=p.draft.as_ref() else{return json!({"revision":p.revision,"loading":true})};
        let m=&p.source;
        json!({"revision":p.revision,"loading":false,"busy":p.busy,"edited":d.changed(m),
            "name":m.path.file_name().unwrap_or_default().to_string_lossy(),"saved":p.written.as_ref().and_then(|p|p.file_name()).map(|n|n.to_string_lossy()),
            "bones":m.bones.iter().map(|b|(&b.name,b.pos)).collect::<Vec<_>>(),
            "english":d.english.iter().map(|l|(&l.caption,l.width,&l.text)).collect::<Vec<_>>(),
            "toons":d.toons,"uses":d.uses,"bodies":d.bodies,"joints":d.joints})
    }
}

fn model_info(m:&Model)->Model{
    Model{path:m.path.clone(),name:m.name.clone(),pmd_layout:m.pmd_layout.clone(),
        bones:m.bones.clone(),bodies:m.bodies.clone(),joints:m.joints.clone(),
        morphs:m.morphs.iter().map(|v|crate::model::Morph{name:v.name.clone(),..Default::default()}).collect(),
        groups:m.groups.iter().map(|v|crate::model::DisplayGroup{name:v.name.clone(),..Default::default()}).collect(),..Default::default()}
}

pub(super) fn available(m:&Model)->bool{Draft::available(m)}

impl Editor{
    pub(super) fn handle_pmd(&mut self,command:Command,revision:Option<u64>)->Result<()>{
        use Command::*;
        let doc=self.d();
        let id=doc.mcp_id;
        let actor=doc.actor;
        let tx=self.tx.clone();
        let en=self.prefs.english();
        if matches!(command,Open){
            ensure!(self.pmd.panel.is_none(),"PMDの編集画面がすでに開いています");
            let model=&doc.scene.actors.get(actor).context("モデルを選んでください")?.model;
            ensure!(available(model),"PMDモデルを選んでください");
            let source=model_info(model);
            let read=source.clone();
            let tag=self.pmd.next.wrapping_add(1);
            std::thread::Builder::new().name("M3WE PMD reader".into()).spawn(move||{
                let _=tx.send(Mail::Pmd(Response::Ready(tag,Draft::new(&read))));
            })?;
            self.pmd.next=tag;
            self.pmd.panel=Some(Panel{id,actor,revision:tag,source,draft:None,busy:true,written:None});
            return Ok(())
        }
        let p=self.pmd.panel.as_mut().context("PMDの編集画面を開いてください")?;
        ensure!(revision==Some(p.revision),"編集中のPMDが変わりました");
        if matches!(command,Close) && p.draft.is_none(){self.pmd.panel=None;return Ok(())}
        ensure!(!p.busy,"複製保存を完了してから操作してください");
        if matches!(command,Close){self.pmd.panel=None;return Ok(())}
        let d=p.draft.as_mut().context("PMDの読み込み中です")?;
        ensure!(p.id==id&&p.actor==actor&&self.tabs[self.index].scene.actors.get(actor).is_some_and(|a|d.matches(&a.model)),
            "編集するPMDが変わりました。編集画面を開き直してください");
        match command {
            Open|Close=>unreachable!(),
            English{labels}=>{
                let mut candidate=d.clone();
                for (i,label) in labels{candidate.set_english(i,label)?;}
                *d=candidate;
            }
            Body{index,value}=>d.set_body(&p.source,index,value)?,
            Joint{index,value}=>d.set_joint(index,value)?,
            Delete{index,joint}=>d.remove(joint,index)?,
            Toon{index,value}=>d.set_toon(index,value)?,
            Shared{index}=>{ensure!(index<10,"対象のトゥーンを選択してください");d.set_toon(index,shared(index))?;}
            SelectToon{index}=>{
                let root=d.path.parent().context("PMDフォルダーがありません")?;
                let Some(file)=rfd::FileDialog::new().set_parent(&self.window).set_directory(root)
                    .add_filter(if en{"Toon textures"}else{"トゥーン画像"},&["bmp","png","jpg","tga","dds"]).pick_file() else{return Ok(())};
                let path=crate::project::local(&file,false)?;
                let relative=path.strip_prefix(root).context("PMDと同じフォルダーか、その中にあるファイルを選んでください")?;
                d.set_toon(index,relative.to_string_lossy().into_owned())?;
            }
            Save=>{
                let work=d.snapshot(&p.source)?;
                let root=d.path.parent().context("PMDフォルダーがありません")?;
                let stem=d.path.file_stem().unwrap_or_default().to_string_lossy();
                let Some(path)=rfd::FileDialog::new().set_parent(&self.window)
                    .set_title(if en{"Save a PMD copy in the model folder"}else{"モデルと同じフォルダーに PMD のコピーを保存"})
                    .set_directory(root).set_file_name(format!("{stem}_copy.pmd"))
                    .add_filter("PMD",&["pmd"]).save_file() else{return Ok(())};
                let tag=p.revision;
                std::thread::Builder::new().name("M3WE PMD copy".into()).spawn(move||{
                    let _=tx.send(Mail::Pmd(Response::Written(tag,work.save(&path))));
                })?;
                p.busy=true;return Ok(())
            }
            UseCopy=>{
                let path=p.written.clone().context("先に複製を保存してください")?;
                self.begin_change(path)?;
                self.pmd.panel=None;
                return Ok(())
            }
        }
        self.pmd.next=self.pmd.next.wrapping_add(1);
        p.revision=self.pmd.next;p.written=None;
        Ok(())
    }
    pub(super) fn receive_pmd(&mut self,result:Response){
        let Some(p)=self.pmd.panel.as_mut() else{return};
        match result{
            Response::Ready(tag,result) if p.revision==tag=>{
                p.busy=false;
                match result{
                    Ok(d)=>p.draft=Some(d),
                    Err(e)=>{self.pmd.panel=None;self.problem(e)}
                }
            }
            Response::Written(tag,result) if p.revision==tag=>{
                p.busy=false;
                match result{
                    Ok(path)=>p.written=Some(path),
                    Err(e)=>self.problem(e),
                }
            }
            _=>return,
        }
        self.send_state()
    }
}
