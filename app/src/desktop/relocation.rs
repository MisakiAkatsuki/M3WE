use super::*;
use crate::{project,relink,model::Model};
use super::tasks::Cancelled;

pub(super) fn open_project(path:&Path,en:bool,parent:&WebviewWindow)->Result<Document>{
    resolve_project(path,en,parent,Document::open(path))
}

fn check_optional(doc:&Document)->bool{
    let job=&doc.output;
    [&job.audio,&job.plate].into_iter().flatten().chain(job.still_plate.iter().map(|p|&p.path))
        .any(|p|project::local(p,false).is_err())
        || doc.book.as_ref().is_some_and(|b|b.parked.values().any(|d|check_optional(d)))
}

// Both preloaded files and File > Open use the same review. The original
// file is unchanged until the user explicitly saves the reopened project.
fn offer_folders(path:&Path,en:bool,parent:&WebviewWindow,choices:&mut relink::Choices,
                 result:&mut Result<Document>)->Result<()>{
    use project::repair::Inventory;
    match project::extension(path).as_str() {
        "m3we" if result.as_ref().map_or(true,|d|check_optional(d))=>{},
        "pmm" if result.as_ref().map_or(true,|d|!d.warnings.is_empty())=>{},
        _=>return Ok(()),
    }
    let Ok(list)=Inventory::read(path) else{return Ok(())};
    review_folder(path,en,parent,choices,list,false)?;
    if !choices.replacements().links.is_empty(){*result=relink::reopen(path,choices);}
    Ok(())
}

fn review_folder(path:&Path,en:bool,parent:&WebviewWindow,choices:&mut relink::Choices,
                 mut list:project::repair::Inventory,images:bool)->Result<()>{
    use rfd::{MessageButtons,MessageDialog,MessageDialogResult};
    while list.count()>0 {
        let n=list.count();
        let names=list.names();
        let title=match (en,images) {
            (true,true)=>"Locate missing textures",
            (true,false)=>"Locate missing assets",
            (false,true)=>"見つからないテクスチャを検索",
            (false,false)=>"見つからない素材を検索",
        };
        let (select,skip,cancel)=if en{("Choose folder…","Skip","Cancel")}else{("フォルダーを選ぶ…","スキップ","キャンセル")};
        let prompt=if en{format!("Missing files: {n}\n{names}\n\nSearch for these files in another folder? Files that are already linked will stay as they are.")}
            else{format!("{n} 件のファイルが見つかりません。\n{names}\n\n別のフォルダーからまとめて探しますか？ 見つかっているファイルの参照先は変わりません。")};
        match MessageDialog::new().set_parent(parent).set_title(title).set_description(prompt)
            .set_buttons(MessageButtons::YesNoCancelCustom(select.into(),skip.into(),cancel.into())).show(){
            // The native Windows message box returns button IDs even
            // when the platform does not support custom button titles.
            MessageDialogResult::Yes=>{},
            MessageDialogResult::Custom(s) if s==select=>{},
            MessageDialogResult::No=>break,
            MessageDialogResult::Custom(s) if s==skip=>break,
            _=>return Err(Cancelled.into()),
        }
        let Some(root)=rfd::FileDialog::new().set_parent(parent).set_title(title)
            .set_directory(path.parent().context("作品のフォルダーが見つかりません")?).pick_folder() else{continue};
        let plan=list.plan(&root)?;
        let found=plan.links.len();
        if found==0{
            let reason=if en{"No matching files were found, or several files had the same name. Choose a folder that still has the original subfolders."}
                else{"一致するファイルがないか、同じ名前のファイルが複数あります。移動前と同じフォルダー構成が残っている場所を選んでください。"};
            MessageDialog::new().set_parent(parent).set_title(title).set_description(reason).show();
            continue;
        }
        let examples=plan.links.iter().take(6).map(|(old,new)|{
            let relative=new.strip_prefix(&root).unwrap_or(new);
            format!("{} → {}",project::repair::label(old).unwrap_or(""),relative.display())
        }).collect::<Vec<_>>().join("\n");
        let more=if found<=6{String::new()}else if en{format!("\n… and {} more",found-6)}else{format!("\nほか {} 件",found-6)};
        let root=root.display();
        let prompt=if en{format!("Relink {found} of {n} missing files to this folder?\n{root}\n\n{examples}{more}\n\nSave the project to keep the new file locations.")}
            else{format!("{n} 件のうち {found} 件が見つかりました。参照先を次のフォルダーに変更しますか？\n{root}\n\n{examples}{more}\n\n新しい参照先は、作品を保存したときに記録されます。")};
        let apply=if en{"Relink"}else{"参照先を変更"};
        let change=if en{"Choose another folder"}else{"フォルダーを選び直す"};
        let response=MessageDialog::new().set_parent(parent).set_title(title).set_description(prompt)
            .set_buttons(MessageButtons::OkCancelCustom(apply.into(),change.into())).show();
        if response==MessageDialogResult::Ok||response==MessageDialogResult::Custom(apply.into()){
            choices.accept_folder(&mut list,plan);
        }
    }
    Ok(())
}

pub(super) fn resolve_project(path:&Path,en:bool,parent:&WebviewWindow,mut result:Result<Document>)->Result<Document>{
    let mut choices=relink::Choices::default();
    offer_folders(path,en,parent,&mut choices,&mut result)?;
    while let Err(ref e)=result{
        let Some(missing)=e.downcast_ref::<relink::Missing>() else{break};
        let ext=&missing.extension;
        let exts:&[&str]=if project::extension(path)=="m3we"&&matches!(ext.as_str(),"pmx"|"pmd"){&["pmx","pmd"]}else{&[ext]};
        let reason=if missing.legacy_model {
            if en {"This project uses a built-in model from an earlier version. Choose a PMX or PMD model to replace it?\n\nThe keys will be kept. Different bone or morph names may change the motion. Save the project under a new name to keep the original."}
            else {"この作品では旧版の内蔵モデルを使っています。代わりの PMX または PMD モデルを選びますか？\n\nキーは残りますが、ボーンやモーフの名前が異なると動きが変わることがあります。元の作品を残すには、別の名前で保存してください。"}.to_string()
        } else if en{format!("The file for “{}” is missing. Locate it now?\n\n{}",missing.name,missing.reference)}
            else{format!("「{}」のファイルが見つかりません。参照先を選び直しますか？\n\n{}",missing.name,missing.reference)};
        if !confirm(parent,&reason){return Err(Cancelled.into())}
        let title=if missing.legacy_model {if en{"Choose a replacement model"}else{"代わりのモデルを選択"}} else {missing.name.as_str()};
        let selected=rfd::FileDialog::new().set_parent(parent).set_title(title)
            .set_directory(path.parent().context("作品のフォルダーが見つかりません")?)
            .add_filter(exts.join(" / "),exts).pick_file().ok_or(Cancelled)?;
        choices.select(missing,&selected)?;
        result=relink::reopen(path,&choices);
    }
    let mut document=result?;
    let textures=project::repair::Inventory::images(path,&document);
    if textures.count()>0 {
        let mut images=relink::Choices::default();
        review_folder(path,en,parent,&mut images,textures,true)?;
        images.replacements().apply_images(path,&mut document)?;
    }
    Ok(document)
}

fn confirm(parent:&WebviewWindow,reason:&str)->bool{
    rfd::MessageDialog::new().set_parent(parent).set_title("M3WE")
        .set_description(reason).set_buttons(rfd::MessageButtons::OkCancel)
        .show()==rfd::MessageDialogResult::Ok
}

pub(super) fn open_vac(path:&Path,en:bool,parent:&WebviewWindow)->Result<crate::motion::Actor>{
    if let Some(external)=crate::vac::external(path)?{
        let title=if en{"The VAC file refers to an X file in another folder. Load this file?"}else{"この VAC ファイルは別のフォルダーにある X ファイルを参照しています。次のファイルを読み込みますか？"};
        if !confirm(parent,&format!("{title}\n\n{}",external.display())){return Err(Cancelled.into())}
        return crate::vac::load_approved(path,|p|p==external.as_path());
    }
    crate::vac::load(path)
}

#[derive(Default)]
pub(super) struct Change{
    pub(super) reading:Option<relink::Request>,pub(super) pending:Option<(u64,relink::Pending)>,token:u64
}
pub(super) struct Ready(pub relink::Request,pub Result<Model>);

impl Editor{
    pub(super) fn change_model(&mut self)->Result<()>{
        let d=self.d();
        ensure!(!d.has_drafts(),"登録していないポーズや表情があります。先に登録するか取り消してください");
        ensure!(self.change.pending.is_none(),"差し替えの確認画面が開いています");
        let actor=d.scene.actors.get(d.actor).context("差し替えるモデルを選択してください")?;
        let en=self.prefs.english();
        let dialog=self.picker(self.d(),"model")
            .set_title(if en{"Replace asset"}else{"モデル・アクセサリを差し替え"});
        let dialog=if actor.accessory.is_empty(){dialog.add_filter("PMX / PMD",&["pmx","pmd"])}else{dialog.add_filter("X",&["x"])};
        let Some(path)=dialog.pick_file() else{return Ok(())};
        self.picked("model",&path);
        self.begin_change(path)
    }
    pub(super) fn begin_change(&mut self,path:PathBuf)->Result<()>{
        let d=self.d();
        ensure!(self.change.pending.is_none() && self.change.reading.is_none(),"別の差し替えが進行中です");
        let actor=d.scene.actors.get(d.actor).context("差し替えるモデルを選択してください")?;
        let en=self.prefs.english();
        let query=relink::Request::capture(d,&path)?;
        let (tx,window)=(self.tx.clone(),self.window.clone());
        let token=query.clone();
        let notice=actor.accessory.is_empty();
        std::thread::Builder::new().name("M3WE replacement".into()).spawn(move||{
            let result=token.read().and_then(|m|{
                if notice{super::tasks::notice(&m,en,&window)?;}
                Ok(m)
            });
            let _=tx.send(Mail::ChangedModel(Ready(token,result)));
        })?;
        self.change.reading=Some(query);
        Ok(())
    }
    pub(super) fn change_received(&mut self,Ready(query,result):Ready){
        if !query.active(&self.change.reading){return}
        self.change.reading=None;
        match result.and_then(|model|query.prepare(self.d(),model)){
            Ok(pending)=>{
                self.change.token=self.change.token.wrapping_add(1);
                self.change.pending=Some((self.d().mcp_id,pending));
            }
            Err(err) if !err.is::<Cancelled>()=>self.problem(err),
            _=>{}
        }
        self.send_state()
    }
    pub(super) fn change_review(&self)->Value{
        let Some((id,plan))=self.change.pending.as_ref() else{return Value::Null};
        if *id!=self.d().mcp_id{return Value::Null}
        let i=&plan.impact;
        json!({"token":self.change.token,"from":i.before.file_name().unwrap_or_default().to_string_lossy(),
            "to":i.after.file_name().unwrap_or_default().to_string_lossy(),
            "missing":i.missing_images,"available":i.images.keys().collect::<Vec<_>>(),
            "assigned":i.assigned_keys,"pending":i.missing_keys,"switches":i.missing_switches,
            "released":i.released,"tracks":i.tracks.iter().map(|r|{
                let ty=match r.kind{relink::TrackType::Bone=>0,relink::TrackType::Face=>1,relink::TrackType::Ik=>2};
                (ty,&r.name,r.count,r.first,r.last)
            }).collect::<Vec<_>>()})
    }
    pub(super) fn change_finish(&mut self,token:u64,apply:bool,images:bool)->Result<()>{
        ensure!(token==self.change.token,"別の差し替えを確認中です");
        let id=self.d().mcp_id;
        ensure!(self.change.pending.as_ref().is_some_and(|p|p.0==id),"差し替え先が変わりました");
        let (_,mut plan)=self.change.pending.take().unwrap();
        if apply{
            if images {plan.keep_images()}
            if let Err(err)=plan.apply(self.dm()){self.send_state();return Err(err)}
            self.expression=false;
            self.invalidate_preview(id,false);
            self.cancel_grab();
            self.refresh_media_review(id);
        }
        Ok(())
    }
    pub(super) fn close_change(&mut self,id:u64){
        if self.change.pending.as_ref().is_some_and(|p|p.0==id){self.change.pending=None;}
    }
}
