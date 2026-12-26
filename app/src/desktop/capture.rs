//! One immutable capture of the last frame submitted for display. A reader
//! owns its staging buffer, so the editor may immediately render again.
use super::*;
use crate::{frame_clipboard,frame_png::{self,Destination},scene::{Camera,Pose},render::WireView};
use image::{ImageEncoder,RgbaImage};

pub(super) struct Shot {
    owner:u64, frame:f32, camera:Camera, visibility:Vec<Pose>, bg:[u8;3],
    // Retain only a paused frame's rig. Never retain CPU vertices or make a
    // second copy of the animation data just to move the editing handles.
    picking:Option<(u64,u64,Camera)>,
}
impl Shot {
    pub(super) fn new(owner:u64,frame:f32,camera:Camera,poses:&mut [Pose],light:bool,
                      picking:Option<(u64,u64,Camera)>)->Self{
        let visibility=poses.iter_mut().map(|p|{
            let mut saved=Pose{opacity:p.opacity,cast:p.cast,..Default::default()};
            if picking.is_some(){
                saved.joints=std::mem::take(&mut p.joints);
                saved.orientations=std::mem::take(&mut p.orientations);
                saved.x_transform=p.x_transform;
            }
            saved
        }).collect();
        Self{owner,frame,camera,visibility,picking,bg:if light{[214,217,219]}else{[45,46,49]}}
    }
    pub(super) fn pick_data(&self,d:&Document)->Option<(Camera,&[Pose])>{
        let (version,changed,view)=self.picking?;
        (self.owner==d.mcp_id && self.frame==d.frame as f32 && version==d.version
            && changed==d.changed && self.visibility.len()==d.scene.actors.len())
            .then_some((view,&self.visibility))
    }
}
#[derive(Deserialize)]
#[serde(rename_all="camelCase")]
pub(super) enum Method{
    Png,Quick,Copy,Folder,Reveal,
    #[serde(skip)]
    Reference(oneshot::Sender<Vec<u8>>,bool),
}
enum Dest{Save(Destination),Copy(u32),Reference(oneshot::Sender<Vec<u8>>,bool)}
pub(super) struct Ready{
    path:Option<PathBuf>,label:String,
}
fn rgba(mut bgra:Vec<u8>,size:(u32,u32),bg:[u8;3])->Result<RgbaImage>{
    for p in bgra.chunks_exact_mut(4){
        let rest=255-u16::from(p[3]);
        p.swap(0,2);
        for k in 0..3{p[k]=(u16::from(p[k])+(u16::from(bg[k])*rest+127)/255).min(255) as u8;}
        p[3]=255;
    }
    RgbaImage::from_raw(size.0,size.1,bgra).context("出力サイズと画像が一致しません")
}

impl Editor{
    /// A preview is read back only on a permitted MCP request. The worker owns
    /// the GPU readback and encodes the capped image outside the playback loop.
    pub(super) fn read_for_client(&mut self)->Result<impl FnOnce()->Result<Value> + Send + 'static + use<>>{
        use base64::{Engine,engine::general_purpose::STANDARD};
        let read=self.read_preview(None)?;
        Ok(move||{
            let img=read()?;
            let (width,height)=img.dimensions();
            let mut bytes=Vec::new();
            image::codecs::png::PngEncoder::new(&mut bytes).write_image(&img,width,height,image::ExtendedColorType::Rgba8)?;
            Ok(json!({"data":STANDARD.encode(&bytes),"width":width,"height":height}))
        })
    }
    pub(super) fn read_preview(&mut self,thumbnail:Option<u32>)->Result<impl FnOnce()->Result<RgbaImage> + Send + 'static + use<>>{
        let d=self.d();
        // The live preview may include a pose omitted from this save.
        ensure!(thumbnail.is_none()||!d.has_drafts(),"未登録の変更を含む画像はサムネイルに使えません。");
        let s=self.shot.as_ref().filter(|s|preview_current(d.mcp_id,d.frame,s.owner,s.frame,self.owner,self.recompose))
            .context("表示を更新しています。描画後にもう一度取得してください")?;
        let (w,h)=d.output.size(&d.scene);
        let k=1f32.min(1280./w.max(1) as f32).min(720./h.max(1) as f32);
        let size=(((w as f32*k).round() as u32).max(1),((h as f32*k).round() as u32).max(1));
        let size=thumbnail.map_or(size,|side|crate::project::thumbnail::fit((w,h),side));
        let job=d.output.clone();
        let time=s.frame;
        let bg=s.bg;
        let mut plate=(job.use_plate && !job.compositing.active(time)).then(||self.plate.snapshot(&job,time));
        let assembly=d.is_sequence().then(||d.scene.clone());
        let read=if assembly.is_none(){Some(self.gpu.as_mut().context("プレビューの準備をお待ちください")?
            .submit_capture(&s.visibility,&s.camera,size,WireView::default(),None)?)}else{None};
        Ok(move||{
            let mut pixels=if let Some(scene)=assembly{
                crate::export::sequence_render::capture(&scene,&job,time,size)?
            }else{read.unwrap().pixels()?};
            let (width,height)=size;
            if let Some(p)=&mut plate{p.compose(&job,time,width,height,[width as f32,height as f32],&mut pixels)?;}
            rgba(pixels,size,bg)
        })
    }
    pub(super) fn capture_frame(&mut self,method:Method)->Result<()>{
        if matches!(method,Method::Reveal){
            let path=self.last_png.clone().context("この起動中に保存したPNGはありません")?;
            let reply=crate::locations::reveal_png(path);
            let window=self.window.clone();
            let english=self.prefs.english();
            tauri::async_runtime::spawn(async move{
                if let Ok(Err(e))=reply.await{let _=window.emit("problem",feedback::display(format!("{e:#}"),english));}
            });
            return Ok(())
        }
        let d=self.d();
        let s=self.shot.as_ref().filter(|s|s.owner==d.mcp_id&&self.owner==Some(s.owner))
            .context("表示の準備が終わるまでお待ちください")?;
        let color=self.prefs.display_color;
        if matches!(method,Method::Reference(_,true)){
            ensure!(preview_current(d.mcp_id,d.frame,s.owner,s.frame,self.owner,self.recompose),
                "表示を更新しています。描画後にもう一度取得してください");
        }
        let size=d.output.size(&d.scene);
        ensure!(!d.output.style.requires_dxr() || self.gpu.as_ref().is_some_and(|r|r.supports_dxr()),
            "この作品の影や反射を画像に含めるには、DirectX 12 に切り替えるか「書き出し」から画像を保存してください");
        ensure!(crate::export::valid_output_size(size.0.into(),size.1.into()),"出力サイズを確認してください");
        ensure!(self.capturing<3,"画像の保存が終わるまでお待ちください");
        let en=d.english_ui;
        let title=d.name.clone();
        let time=s.frame;
        let frame=time.floor() as u32;
        let bg=s.bg;
        let mut dialog=rfd::FileDialog::new().set_parent(&self.window);
        if let Some(dir)=self.prefs.png_dir.as_deref().filter(|dir|dir.is_dir()){dialog=dialog.set_directory(dir);}
        let dest=match method{
            Method::Reveal=>unreachable!(),
            Method::Reference(tx,measure)=>Dest::Reference(tx,measure),
            Method::Folder=>{
                if let Some(path)=dialog.pick_folder(){
                    self.prefs.png_dir=Some(path);
                    self.prefs.save()?;
                }
                return Ok(())
            }
            Method::Copy=>Dest::Copy(frame_clipboard::sequence()),
            Method::Quick=>{
                let dir=self.prefs.png_dir.as_ref().filter(|p|p.is_dir()).cloned()
                    .or_else(||d.path.as_deref().and_then(Path::parent).map(Path::to_owned))
                    .or_else(||self.window.path().picture_dir().ok().filter(|p|p.is_dir()))
                    .context("PNGの保存先を選んでください")?;
                Dest::Save(Destination::Quick(dir))
            }
            Method::Png=>{
                let name=frame_png::suggested_name(self.prefs.png_dir.as_deref(),&title,frame);
                let Some(mut path)=dialog.set_file_name(name).add_filter("PNG",&["png"]).save_file()else{return Ok(())};
                if path.extension().is_none(){path.set_extension("png");}
                ensure!(crate::project::extension(&path)=="png","PNGのファイル名を確認してください");
                Dest::Save(Destination::Named(crate::project::local(&path,true)?))
            }
        };
        let job=d.output.clone();
        let mut plate=(job.use_plate && !job.compositing.active(time)).then(||self.plate.snapshot(&job,time));
        let assembly=d.is_sequence().then(||d.scene.clone());
        let read=if assembly.is_none(){Some(self.gpu.as_mut().context("描画装置を利用できません")?.submit_capture(
            &s.visibility,&s.camera,size,WireView::default(),None)?)}else{None};
        let tx=self.tx.clone();
        std::thread::Builder::new().name("M3WE frame".into()).spawn(move||{
            let result=(||{
                let mut pixels=if let Some(scene)=assembly{
                    crate::export::sequence_render::capture(&scene,&job,time,size)?
                }else{read.unwrap().pixels()?};
                let (width,height)=size;
                if let Some(p)=&mut plate{p.compose(&job,time,width,height,[width as f32,height as f32],&mut pixels)?;}
                let img=rgba(pixels,size,bg)?;
                if let Dest::Reference(tx,measure)=dest {
                    let _=tx.send(super::color_check::packet(img,frame,color,measure)?);
                    return Ok(Ready{label:String::new(),path:None})
                }
                let mut bytes=Vec::new();
                image::codecs::png::PngEncoder::new(&mut bytes).write_image(&img,width,height,image::ExtendedColorType::Rgba8)?;
                let (label,path)=match dest{
                    Dest::Reference(..)=>unreachable!(),
                    Dest::Copy(sequence)=>{
                        frame_clipboard::write(&img,&bytes,sequence)?;
                        (if en{"Copied the frame to the clipboard."}else{"画像をクリップボードにコピーしました。"},None)
                    }
                    Dest::Save(target)=>(if en{"Saved the PNG image."}else{"PNG 画像を保存しました。"},Some(target.write(&title,frame,&bytes)?)),
                };
                Ok(Ready{label:format!("{label}　{frame} F　{width} × {height}"),path})
            })();
            let _=tx.send(Mail::Captured(result));
        })?;
        self.capturing+=1;
        Ok(())
    }
    pub(super) fn finish_capture(&mut self,result:Result<Ready>){
        self.capturing=self.capturing.saturating_sub(1);
        match result{
            Err(e)=>self.messages.push(format!("{e:#}")),
            Ok(done)=>{
                let mut notice=done.label;
                if let Some(path)=done.path{
                    self.last_png=Some(path.clone());
                    self.prefs.png_dir=path.parent().map(Path::to_owned);
                    if let Err(e)=self.prefs.save(){self.messages.push(format!("{e:#}"));}
                    notice.push_str(&format!("\n{}",path.display()));
                }
                if !notice.is_empty(){self.messages.push(notice);}
            }
        }
        self.send_state();
    }
}

// The GPU view may live in a detached panel. Its last texture is safe to use
// only when both the captured frame and the active display belong to this tab.
fn preview_current(project:u64,frame:u32,source:u64,at:f32,display:Option<u64>,pending:bool)->bool {
    !pending && display==Some(project) && source==project && at.floor() as u32==frame
}

#[cfg(test)]
mod tests {
    use super::preview_current;
    #[test]
    fn preview_belongs_to_current_project_and_displayed_frame() {
        assert!(preview_current(7,11,7,11.5,Some(7),false));
        assert!(!preview_current(7,11,8,11.,Some(7),false));
        assert!(!preview_current(7,11,7,11.,Some(8),false));
        assert!(!preview_current(7,11,7,10.,Some(7),false));
        assert!(!preview_current(7,11,7,11.,None,false));
        assert!(!preview_current(7,11,7,11.,Some(7),true));
    }
}
