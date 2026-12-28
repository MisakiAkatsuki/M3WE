//! Heavy calculations work on immutable, animation-only input. Never install
//! results in another tab, after a revision change, or after cancellation.
use super::*;
use crate::{physics, parenting};
use std::collections::BTreeMap;
#[derive(Deserialize,Clone,Copy,PartialEq)]
#[serde(rename_all="camelCase")]
pub(super) enum Task { Camera, Physics, GpuPhysics, Cancel }
pub(super) struct Progress {
    id:u64, version:u64, kind:Task, client:bool, range:(u32,u32), aborted:Arc<AtomicBool>,
    options:physics::Options,
}
impl Drop for Progress {
    fn drop(&mut self){self.aborted.store(true,Ordering::Release);}
}
pub(super) type Jobs=BTreeMap<u64,Progress>;
pub(super) enum Product {
    Camera(Vec<crate::motion::CameraKey>,physics::Cache,usize),
    Physics(physics::Cache),
}
pub(super) struct Done{owner:u64,id:u64,result:Result<Product>}
impl Editor{
    pub(super) fn pending_task(&self)->Value{
        let d=self.d();
        let Some(p)=self.calculating.get(&d.mcp_id) else{return Value::Null};
        json!({"id":p.id.to_string(),"range":p.range,"camera":p.kind==Task::Camera})
    }
    pub(super) fn calculate(&mut self,kind:Task,client:bool)->Result<()>{
        let d=&self.tabs[self.index];
        let owner=d.mcp_id;
        if kind==Task::Cancel{
            if let Some(job)=self.calculating.remove(&owner) && job.client{
                self.access.finish_bake(owner,job.id,"cancelled",None);
            }
            return Ok(())
        }
        ensure!(!self.calculating.contains_key(&owner),"この作品は処理中です");
        ensure!(!d.has_drafts(),"未登録の変更を登録または取り消してください");
        let range=if kind==Task::Camera{
            ensure!(d.target==Target::Camera,"カメラを選択してください");
            (d.start,d.last)
        }else{d.bake_interval_checked()?};
        let version=d.version;
        let options=d.physics.clone();
        let mut camera=if kind==Task::Camera{
            Some((parenting::CameraBake::new(d)?,d.cache.clone(),d.scene.rig.camera))
        }else{None};
        let baker=if kind==Task::GpuPhysics {
            ensure!(self.live.use_springs()&&!self.live.pending&&self.owner==Some(owner),"GPU物理演算を有効にしてから固定してください");
            Some(self.gpu.as_ref().context("描画の準備中です")?.gpu_baker())
        }else{None};
        let work=(kind!=Task::Camera).then(||crate::ui::dynamics_panel::freeze_task::animation(&d.scene));
        let cancelled=Arc::new(AtomicBool::new(false));
        self.ticket+=1;
        let id=self.ticket;
        let pending=Progress{id,version,kind,client,range,aborted:cancelled.clone(),options:options.clone()};
        let tx=self.tx.clone();
        let window=self.window.clone();
        std::thread::Builder::new().name("M3WE animation bake".into()).spawn(move||{
            let mut last=Instant::now();
            let step=move|frame:u32|{
                if cancelled.load(Ordering::Acquire){return false}
                if last.elapsed()>=Duration::from_millis(100){
                    last=Instant::now();
                    let _=window.emit("bake-progress",json!({"id":id.to_string(),"frame":frame}));
                }
                true
            };
            let result=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||{
                if let Some((job,cache,rig))=camera.take(){
                    Ok(Product::Camera(job.compute(step)?,cache,rig))
                }else{
                    let scene=work.context("対象作品のデータがありません")?;
                    if let Some(baker)=baker {
                        return baker.freeze(&scene,range.0,range.1,&options,step).map(Product::Physics);
                    }
                    let mut cache=physics::Cache::default();
                    cache.freeze_progress(&scene,range.0,range.1,version,&options,step)?;
                    Ok(Product::Physics(cache))
                }
            })).unwrap_or_else(|_|Err(anyhow::anyhow!("計算を完了できませんでした")));
            let _=tx.send(Mail::Baked(Done{owner,id,result}));
        })?;
        self.calculating.insert(owner,pending);
        Ok(())
    }
    pub(super) fn receive_bake(&mut self,msg:Done){
        let Done{owner,id,result}=msg;
        if self.calculating.get(&owner).is_none_or(|job|job.id!=id){return}
        let Some(job)=self.calculating.remove(&owner) else{return};
        let Some(i)=self.tabs.iter().position(|d|d.mcp_id==owner) else{return};
        let d=&mut self.tabs[i];
        let range=if job.kind==Task::Camera{(d.start,d.last)}else{d.bake_interval()};
        let changed=d.version!=job.version||d.physics!=job.options||range!=job.range||d.has_drafts()
            ||(i==self.index&&(self.play.is_some()||self.handles.is_dragging()));
        let result=result.and_then(|product|{
            ensure!(!changed,"計算中に内容または範囲が変わったため、結果を適用しませんでした");
            match product{
                Product::Physics(cache)=>{
                    d.cache=cache;d.freeze_range=None;d.mark();
                }
                Product::Camera(keys,cache,rig)=>{
                    ensure!(d.target==Target::Camera&&d.cache==cache&&d.scene.rig.camera==rig,
                        "カメラまたは物理演算の変更があるため、計算結果を適用しませんでした");
                    parenting::apply_camera_bake(d,keys);
                }
            }
            Ok(())
        });
        if job.client{
            let error=result.as_ref().err().map(|_|if changed{"計算中に作品または範囲が変わりました"}else{"物理演算の固定に失敗しました"});
            self.access.finish_bake(owner,id,if error.is_some(){"failed"}else{"complete"},error);
        }
        if let Err(e)=result{
            if !job.client{self.messages.push(format!("{}　{e:#}",d.name))}
        }
        else if self.index==i && let Err(e)=self.display_current(){self.problem(e)}
        self.send_state();
    }
}
