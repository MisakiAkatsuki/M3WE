use super::*;
use crate::{ui::output_tools::BackdropRequest,export::Plate};

#[derive(Deserialize)]
#[serde(tag="kind",rename_all="camelCase")]
pub(super) enum Control{
    Open{still:bool}, Clear{still:bool}, Toggle, Order, Color{rgb:[u8;3]}, Screen{mode:i32},
    StartHere, GoToStart, Reset{still:bool},
    Place{still:bool,x:i32,y:i32,scale:f32,opacity:f32,cover:bool,flip:bool,visible:bool,offset:i32}
}
fn basename(path:&Path)->String{path.file_name().unwrap_or_default().to_string_lossy().into_owned()}

impl Editor{
    pub(super) fn backdrop_snapshot(&self)->Value{
        let j=&self.d().output;
        let primary=j.plate.as_deref().map(|p|json!({
            "name":basename(p),"visible":j.plate_visible,"x":j.plate_x,"y":j.plate_y,
            "scale":j.plate_scale,"cover":j.plate_cover,"flip":j.plate_flip,"opacity":j.plate_opacity,
            "movie":Plate::is_movie(p)
        }));
        let still=j.still_plate.as_ref().map(|p|json!({
            "name":basename(&p.path),"visible":p.visible,"x":p.x,"y":p.y,"scale":p.scale,
            "cover":p.cover,"flip":p.flip,"opacity":p.opacity,"movie":false
        }));
        json!({"primary":primary,"still":still,"top":j.still_on_top,"active":j.use_plate,"offset":j.plate_offset,
            "color":j.background,"screen":j.style.screen_mode,
            "basis":[self.d().backdrop_basis(false),self.d().backdrop_basis(true)]})
    }

    pub(super) fn open_background(&mut self,path:PathBuf,still:bool)->Result<()>{
        self.background_for(self.index,path,still)
    }
    pub(super) fn background_for(&mut self,i:usize,path:PathBuf,still:bool)->Result<()>{
        let d=&self.tabs[i];
        let tab=d.mcp_id;
        let job=BackdropRequest::new(d,path,still);
        let tx=self.tx.clone();
        std::thread::Builder::new().name("M3WE plate".into()).spawn(move||{
            let _=tx.send(Mail::Background{tab,ready:job.read()});
        })?;
        Ok(())
    }
    pub(super) fn control_background(&mut self,c:Control)->Result<()>{
        use Control::*;
        match c{
            Open{still}=>{
                let mut dialog=self.picker(self.d(),"background");
                if !still{dialog=dialog.add_filter("Media",&["avi","mp4","wmv","mov","m4v","mkv","png","jpg","jpeg","bmp","tga","tif","tiff","dds"]);}
                if let Some(path)=dialog.add_filter("Image",&["png","jpg","jpeg","bmp","tga","tif","tiff","dds"]).pick_file(){
                    self.picked("background",&path);
                    self.open_background(path,still)?;
                }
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
