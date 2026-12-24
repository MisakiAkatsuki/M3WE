//! GPU secondary motion. Live display and range bakes share the same kernel,
//! clock and model constraints. Only the bake reads solved bones back.
use super::*;
use crate::{edit::Document,model::Body,motion::Scene,physics};
use crate::physics::rigid_gpu::Impulse;
#[path="chain_bake.rs"]
mod bake;

const CAP:usize=128;
const NO_PARENT:u32=u32::MAX;
#[repr(C)]
#[derive(Clone,Copy,Pod,Zeroable)]
struct Link {
    head:[f32;4],   // w = collision thickness
    tip:[f32;4],    // w = velocity damping
    indices:[u32;4],// bone, preceding link, group, collision mask
    material:[f32;4],
    tether:[u32;4], // transform of the animated body attached at the pivot
}
#[repr(C)]
#[derive(Clone,Copy,Pod,Zeroable)]
struct Obstacle { centre:[f32;4], segment:[f32;4], indices:[u32;4] }
#[repr(C)]
#[derive(Clone,Copy,Pod,Zeroable)]
struct Params {
    dt:f32, first_impulse:u32, period:u32, impulse_frames:u32,
    counts:[u32;4], flags:[u32;4], forces:[[f32;4];16], offsets:[u32;4],
}

fn dynamic(def:&Body)->bool {
    matches!(def.mode,1|2) && def.bone.is_some() && def.mass>0. && def.mass.is_finite()
}
fn radius(def:&Body)->f32 {
    let v=if def.shape==1{def.size.min_element()}else{def.size.x};
    v.abs().clamp(0.005,10.)
}
fn group(def:&Body)->u32{1u32.checked_shl(def.group as u32).unwrap_or(0)}
// Project the model's joint ranges onto the bend axes of this link. Twist
// around the link cannot move its endpoint. A missing joint uses a modest
// fall-back cone. This is a preview approximation of a 6-DOF constraint.
fn joint_frame(m:&Model, body:usize, bone:usize, direction:Vec3)->(f32,usize){
    let parent=m.bones[bone].parent;
    let joint=m.joints.iter().filter_map(|j|{
        let other=if j.a==body{j.b}else if j.b==body{j.a}else{return None};
        let mate=m.bodies.get(other)?;
        if mate.bone==Some(bone)||mate.bone.is_some_and(|id|m.bones.get(id)
            .is_some_and(|b|b.parent==Some(bone))){return None}
        let score=if mate.bone==parent{0}else if mate.mode==0{1}else{return None};
        Some((score,j,mate))
    }).min_by_key(|&(score,_,_)|score);
    let Some((_,j,mate))=joint else{return (0.38,bone)};
    // A freely translated body can be tied to an animated leg by the
    // joint, even if its bone is parented to an intermediate helper.
    // A rotation-only body keeps the source animation's head position.
    let anchor=if m.bodies[body].mode==1 && mate.mode==0
        && j.position.distance_squared(m.bones[bone].pos)<1e-4{
        mate.bone.filter(|&id|id<m.bones.len()).unwrap_or(bone)
    }else{bone};
    let q=crate::scene::rotate(j.rotation);
    let local=q.inverse()*direction;
    let extent=j.angle_min.abs().max(j.angle_max.abs());
    let bend=(Vec3::ONE-local*local).max(Vec3::ZERO);
    let theta=(extent*extent).dot(bend).sqrt();
    let limit=if theta.is_finite(){theta.min(0.46)}else{0.38};
    (limit,anchor)
}
fn topology(m:&Model)->Result<(Vec<Link>,Vec<Obstacle>)>{
    // Deduplicate rigid bodies sharing a bone. A palette entry must have
    // exactly one writer, even on models that use composite colliders.
    let mut map=vec![None;m.bones.len()];
    let mut links=Vec::new();
    for (body_id,body) in m.bodies.iter().enumerate().filter(|(_,def)|dynamic(def)){
        let Some(bone)=body.bone.filter(|&id|id<m.bones.len()&&map[id].is_none()) else{continue};
        ensure!(links.len()<CAP,"簡易計算では1モデルあたり物理ボーン128本まで対応します");
        let head=m.bones[bone].pos;
        let axis=body.position-head;
        let child=m.bones.iter().enumerate().filter(|(_,b)|b.parent==Some(bone)
            && b.pos.distance_squared(head)>1e-6)
            .max_by(|(_,a),(_,b)|(a.pos-head).normalize().dot(axis).total_cmp(&(b.pos-head).normalize().dot(axis)));
        let tip=if let Some((id,b))=child{
            // Some garments use a short marker as a terminal bone. The
            // physical lever extends beyond the marker to the far hem.
            if body.shape==1 && body.mode==1 && axis.length_squared()>0.49*b.pos.distance_squared(head)
                && !m.bodies.iter().any(|next|next.bone==Some(id)&&dynamic(next)){
                head+2.*axis
            }else{b.pos}
        }
            else if axis.length_squared()>0.0001{head+2.*axis}
            else if let Some(parent)=m.bones[bone].parent.and_then(|p|m.bones.get(p)){head+(head-parent.pos)}
            else{head-Vec3::Y*radius(body)};
        if !tip.is_finite()||!head.is_finite()||tip.distance_squared(head)<1e-6{continue}
        let mass=body.mass.clamp(0.025,20.);
        let drag=body.linear_drag.clamp(0.,1.);
        let (limit,anchor)=joint_frame(m,body_id,bone,(tip-head).normalize());
        let (sin,cos)=limit.sin_cos();
        let thickness=radius(body)*if body.shape==1{0.82}else{0.58};
        map[bone]=Some(links.len());
        links.push(Link{
            head:head.extend(thickness).to_array(),tip:tip.extend(4.5+8.5*drag).to_array(),
            tether:[anchor as u32,0,0,0],
            indices:[bone as u32,NO_PARENT,group(body),body.mask as u32],
            material:[mass,64.+75.*body.angular_drag.clamp(0.,1.),cos,sin],
        });
    }
    for i in 0..links.len(){
        let id=links[i].indices[0] as usize;
        if map[links[i].tether[0] as usize].is_some(){links[i].tether[0]=id as u32;}
        let Some(parent)=m.bones[id].parent.and_then(|p|map.get(p).copied().flatten()) else{continue};
        let head=Vec3::from_slice(&links[i].head);
        // A fork that does not actually meet its parent's end remains anchored.
        if i!=parent&&head.distance_squared(Vec3::from_slice(&links[parent].tip))<0.0001{
            links[i].indices[1]=parent as u32;
        }
    }
    let obstacles=m.bodies.iter().filter(|b|b.mode==0&&b.position.is_finite()).filter_map(|b|{
        let id=b.bone.filter(|&id|id<m.bones.len()&&map[id].is_none())?;
        let axis=if b.shape==2 && b.rotation.is_finite() && b.size.y.is_finite(){
            crate::scene::rotate(b.rotation)*Vec3::Y*(b.size.y.abs().min(1e4)*0.5)
        }else{Vec3::ZERO};
        Some(Obstacle{centre:b.position.extend(radius(b)).to_array(),
            segment:axis.extend(0.).to_array(),
            indices:[id as u32,group(b),b.mask as u32,0]})
    }).take(CAP+1).collect::<Vec<_>>();
    ensure!(obstacles.len()<=CAP,"GPU物理演算で扱える衝突判定用の剛体は1モデルあたり128個までです");
    Ok((links,obstacles))
}

#[derive(Clone,Default)]
pub(super) struct Kernel {
    links:SharedPipe,
    joints:SharedPipe,
}
type SharedPipe=std::sync::Arc<std::sync::OnceLock<std::result::Result<Pipeline,String>>>;
struct Pipeline {pipe:gpu::ComputePipeline,layout:gpu::BindGroupLayout}

impl Kernel {
    fn slot(&self,rigid:bool)->&SharedPipe {
        if rigid{&self.joints}else{&self.links}
    }

    pub(super) fn build(device:&gpu::Device)->Result<Self>{
        let limits=device.limits();
        ensure!(limits.max_compute_workgroup_storage_size>=8192 &&
            limits.max_compute_workgroup_size_x>=CAP as u32,"GPUの共有メモリが不足しています");
        Ok(Self::default())
    }

    fn pipeline(&self,device:&gpu::Device,rigid:bool)->Result<&Pipeline>{
        self.slot(rigid).get_or_init(||{
            let source=if rigid{include_str!("rigid.wgsl")}else{include_str!("chain.wgsl")};
            device.push_error_scope(gpu::ErrorFilter::Validation);
            let module=device.create_shader_module(gpu::ShaderModuleDescriptor{
                label:Some("GPU secondary motion"),source:gpu::ShaderSource::Wgsl(source.into()),
            });
            let pipe=device.create_compute_pipeline(&gpu::ComputePipelineDescriptor{
                label:Some(if rigid{"Rigid body joints"}else{"Secondary motion / distance constraints"}),
                layout:None,module:&module,entry_point:Some("solve"),compilation_options:Default::default(),cache:None
            });
            if let Some(e)=pollster::block_on(device.pop_error_scope()){
                return Err(format!("GPU物理演算の初期化に失敗しました。{e}"))
            }
            let layout=pipe.get_bind_group_layout(0);
            Ok(Pipeline{pipe,layout})
        }).as_ref().map_err(|e|anyhow::anyhow!("{e}"))
    }
}

// Independent models occupy disjoint slices in the same buffers.
// Indices in the model and in workgroup memory stay local.
const MAX_RIGS:usize=32;
struct Part {
    bones:Vec<usize>,
    entries:u32, auxiliary:u32, batches:u32,
    offsets:[u32;4], // bodies/history, joints/multipliers, palette, impulses
    impulses:usize,
}

#[derive(Default)]
struct Packed {
    parts:Vec<Part>,
    bodies:Vec<physics::rigid_gpu::Rigid>,
    joints:Vec<physics::rigid_gpu::Limit>,
    palette:usize,
    impulses:usize,
}
impl Packed {
    fn fits(&self,m:&Model,layout:&physics::rigid_gpu::Layout,limit:usize)->bool{
        self.parts.len()<MAX_RIGS
            && (self.palette+m.bones.len())*size_of::<Bone>()<=limit
            && (self.bodies.len()+layout.bodies.len())*size_of::<physics::rigid_gpu::Rigid>()<=limit
            && (self.joints.len()+layout.limits.len())*size_of::<physics::rigid_gpu::Limit>()<=limit
    }
    fn push(&mut self,m:&Model,layout:physics::rigid_gpu::Layout){
        let offsets=[self.bodies.len() as u32,self.joints.len() as u32,self.palette as u32,self.impulses as u32];
        let impulses=if m.impulses.is_empty(){0}else{layout.bodies.len()};
        self.parts.push(Part{bones:layout.bones,entries:layout.bodies.len() as u32,auxiliary:layout.levels,
            batches:layout.batches,offsets,impulses});
        self.palette+=m.bones.len();
        self.impulses+=impulses;
        self.bodies.extend(layout.bodies);
        self.joints.extend(layout.limits);
    }
}

fn bone_buffer(device: &gpu::Device, count: usize) -> gpu::Buffer {
    device.create_buffer(&gpu::BufferDescriptor {
        label: Some("Shared bone palette"),
        size: (count * size_of::<Bone>()) as u64,
        // The baker reads final poses back to the project. The preview
        // binds these same poses directly in the skinning pass.
        usage: gpu::BufferUsages::STORAGE | gpu::BufferUsages::COPY_DST | gpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    })
}

struct Rig {
    pipe:gpu::ComputePipeline,
    group:gpu::BindGroup, params:gpu::Buffer,
    impulses:Option<gpu::Buffer>,
    parts:Vec<Part>,
}
impl Rig {
    fn layout(device:&gpu::Device,m:&Model)->Result<Option<physics::rigid_gpu::Layout>>{
        let limits=device.limits();
        let capacity=physics::rigid_gpu::CAPACITY as u32;
        let rigid=if limits.max_compute_workgroup_storage_size>=16384 &&
            limits.max_compute_workgroup_size_x>=capacity && limits.max_compute_invocations_per_workgroup>=capacity &&
            limits.max_storage_buffers_per_shader_stage>=6 {
            physics::rigid_gpu::layout(m)?
        }else{None};
        ensure!(m.impulses.is_empty() || rigid.is_some(),
            "このモデルの衝撃モーフには通常の物理演算を使用してください");
        Ok(rigid)
    }

    fn build(device:&gpu::Device,kernel:&Kernel,bones:&gpu::Buffer,m:&Model,mut data:Packed)->Result<Option<Self>>{
        let upload=|name:&str,bytes:&[u8]|device.create_buffer_init(&gpu::util::BufferInitDescriptor{
            label:Some(name),contents:bytes,usage:gpu::BufferUsages::STORAGE,
        });
        let working=|name:&str,size:u64|device.create_buffer(&gpu::BufferDescriptor{
            label:Some(name),size,usage:gpu::BufferUsages::STORAGE,mapped_at_creation:false,
        });
        let rigid=!data.parts.is_empty();
        let pipeline=kernel.pipeline(device,rigid)?;
        let (source,constraints,state,lambda)=if rigid{
            let n=data.bodies.len() as u64;
            (upload("Rigid bodies",bytemuck::cast_slice(&data.bodies)),
             upload("Rigid joints",bytemuck::cast_slice(&data.joints)),
             working("Rigid motion history",64*n),
             Some(working("Joint multipliers",32*data.joints.len() as u64)))
        }else{
            // Models without joint frames use an endpoint and thickness per
            // bone. Keep the smaller kernel available on limited devices.
            let (links,mut shapes)=topology(m)?;
            if links.is_empty(){return Ok(None)}
            let n=links.len() as u32;
            let obstacles=shapes.len() as u32;
            if shapes.is_empty(){shapes.push(Obstacle::zeroed())}
            let mut drivers=links.iter().map(|l|l.indices[0] as usize).collect::<Vec<_>>();
            drivers.sort_unstable();
            data.parts.push(Part{bones:drivers,entries:n,auxiliary:obstacles,batches:0,offsets:[0;4],impulses:0});
            (upload("Simulated bones",bytemuck::cast_slice(&links)),
             upload("Animated colliders",bytemuck::cast_slice(&shapes)),
             working("Secondary pose history",96*u64::from(n.max(obstacles))),
             None)
        };
        let params=device.create_buffer(&gpu::BufferDescriptor{
            label:Some("Secondary motion clock"),size:(size_of::<Params>()*if rigid{MAX_RIGS}else{1}) as u64,
            usage:gpu::BufferUsages::UNIFORM|gpu::BufferUsages::COPY_DST,mapped_at_creation:false,
        });
        let impulses=(data.impulses>0).then(||device.create_buffer(&gpu::BufferDescriptor {
            label:Some("PMX impulses"),size:16*data.impulses as u64*size_of::<Impulse>() as u64,
            usage:gpu::BufferUsages::STORAGE|gpu::BufferUsages::COPY_DST,mapped_at_creation:false,
        }));
        // Bind a read-only placeholder when this model has no impulses.
        // No impulse data is then allocated, sampled, uploaded or read.
        let impulse_binding=lambda.as_ref().map(|_|impulses.as_ref().unwrap_or(&source));
        let buffers=[bones,&source,&constraints,&state,&params];
        let group=device.create_bind_group(&gpu::BindGroupDescriptor{
            label:Some("Secondary motion"),layout:&pipeline.layout,
            entries:&buffers.into_iter().chain(lambda.as_ref()).chain(impulse_binding).enumerate().map(|(i,b)|gpu::BindGroupEntry{
                binding:i as u32,resource:b.as_entire_binding(),
            }).collect::<Vec<_>>(),
        });
        Ok(Some(Self{pipe:pipeline.pipe.clone(),group,params,impulses,parts:data.parts}))
    }

    fn dispatch(&self,pass:&mut gpu::ComputePass<'_>,active:usize){
        pass.set_pipeline(&self.pipe);
        pass.set_bind_group(0,&self.group,&[]);
        pass.dispatch_workgroups(active as u32,1,1);
    }
}

// The binding owns immutable per-model offsets. Only the active clocks
// are packed for a draw, so skipping a mesh cannot advance its history.
type Clock = (u64, u64, u32, u32);

pub(super) struct Preview {
    batch: std::sync::Arc<Rig>,
    pub(super) shared: Option<Palette>,
    lane: usize,
    last: Option<Clock>,
    scheduled: Option<(Clock, Params)>,
}

impl Preview {
    fn attach(
        device: &gpu::Device,
        queue: &gpu::Queue,
        kernel: &Kernel,
        scene: &Scene,
        meshes: &mut [Mesh],
        actors: &[usize],
        pack: Packed,
    ) -> Result<u32> {
        let first = actors[0];
        let palette = (actors.len() > 1).then(|| bone_buffer(device, pack.palette));
        let slot = meshes[first].skin.as_ref().context("モデルの頂点変形を準備中です")?;
        let basis = palette.as_ref().unwrap_or(&slot.local.buffer);
        let rig = Rig::build(device, kernel, basis, &scene.actors[first].model, pack)?
            .context("物理ボーンに有効な長さがありません")?;
        debug_assert_eq!(rig.parts.len(), actors.len());
        let batch = std::sync::Arc::new(rig);
        let mut count = 0;
        for (lane, &actor) in actors.iter().enumerate() {
            let mesh = &mut meshes[actor];
            let slot = mesh.skin.as_mut().context("モデルの頂点変形を準備中です")?;
            let shared = palette.as_ref().map(|buffer| {
                let offset = u64::from(batch.parts[lane].offsets[2]) * size_of::<Bone>() as u64;
                slot.streams.bind(device, &mesh.vertex_buffer, &mesh.surface_buffer,
                    buffer, offset, slot.local.buffer.size())
            });
            let preview = Self { batch: batch.clone(), shared, lane, last: None, scheduled: None };
            count += preview.count();
            slot.chain = Some(preview);
            // A paused viewport can already have a pose queued at attachment.
            if palette.is_some() { slot.write_bones(queue, &slot.scratch); }
        }
        Ok(count)
    }

    fn part(&self) -> &Part {
        &self.batch.parts[self.lane]
    }

    fn count(&self) -> u32 {
        self.part().bones.len() as u32
    }

    pub(super) fn pending(&self) -> bool {
        self.scheduled.is_some()
    }

    fn prepare(&mut self, queue: &gpu::Queue, d: &Document, index: usize, frame: f32) -> u32 {
        let hz = d.physics.hz.clamp(30, 120);
        let tick = (frame * hz as f32 / 30.).round().max(0.) as u32;
        let last = self.last.and_then(|(tab, version, rate, at)| {
            (tab == d.mcp_id && version == d.version && rate == hz).then_some(at)
        });
        let (mut params, impulses) = self.part().parameters(&d.physics, &d.scene, index, tick, last);
        // A live jump may consume several source frames. Each model has
        // its own 16-frame slice. The baker advances one source frame.
        params.offsets[3] *= 16;
        if let Some(buffer) = &self.batch.impulses && !impulses.is_empty() {
            let offset = u64::from(params.offsets[3]) * size_of::<Impulse>() as u64;
            queue.write_buffer(buffer, offset, bytemuck::cast_slice(&impulses));
        }
        self.scheduled = Some(((d.mcp_id, d.version, hz, tick), params));
        params.counts[2]
    }
}

impl Part {
    fn parameters(&self,physics:&physics::Options,scene:&Scene,index:usize,tick:u32,
        last:Option<u32>)->(Params,Vec<Impulse>){
        let hz=physics.hz.clamp(30,120);
        // A cut, a scrub backwards or a tab change has no valid step history.
        // Settle at the new pose. Never advance twice for the monitor camera.
        let elapsed=last.and_then(|at|tick.checked_sub(at)).filter(|&n|n<=16);
        let steps=elapsed.unwrap_or(tick.min(hz/8));
        let mut forces=[[0.;4];16];
        let id=scene.actors[index].model.actor_guid.as_deref();
        for (i,f) in forces.iter_mut().enumerate().take(steps as usize) {
            let at=tick.saturating_sub(steps)+i as u32+1;
            *f=physics.actor_force_with_wind(at,id,&scene.wind).extend(0.).to_array();
        }
        // An authored impulse at F acts on the first tick after F, including
        // when one display update spans several 30 fps animation frames.
        let period=hz/30;
        let first=(tick-steps).div_ceil(period);
        let range=first..tick.div_ceil(period);
        let mut params=Params{dt:1./hz as f32,first_impulse:first*period-(tick-steps),period,
            impulse_frames:0,forces,counts:[self.entries,self.auxiliary,steps,elapsed.is_none() as u32],
            flags:[physics.floor as u32,physics.modern as u32,tick,self.batches],offsets:self.offsets};
        let impulses=if self.impulses>0 && !range.is_empty(){
            params.impulse_frames=range.len() as u32;
            physics::rigid_gpu::impulses(&scene.actors[index],range)
        }else{Vec::new()};
        (params,impulses)
    }
}

impl Kernel {
    pub(super) fn encode(
        &self,
        meshes: &mut [Mesh],
        encoder: &mut gpu::CommandEncoder,
        queue: &gpu::Queue,
    ) {
        let mut active: Vec<(&Rig, Vec<Params>)> = Vec::new();
        for skin in meshes.iter_mut().filter_map(|m| m.skin.as_mut()) {
            // A later view may be the first to draw this actor at the current tick.
            if !skin.queued { continue; }
            let Some(chain) = skin.chain.as_mut() else { continue };
            let Some((tick, params)) = chain.scheduled.take() else { continue };
            let batch = chain.batch.as_ref();
            if let Some((_, clocks)) = active.iter_mut().find(|(other, _)| std::ptr::eq(*other, batch)) {
                clocks.push(params);
            } else {
                let mut clocks = Vec::with_capacity(batch.parts.len());
                clocks.push(params);
                active.push((batch, clocks));
            }
            chain.last = Some(tick);
        }
        if active.is_empty() { return; }
        {
            let mut pass = encoder.begin_compute_pass(&gpu::ComputePassDescriptor {
                label: Some("Simulate hair and clothing"), timestamp_writes: None,
            });
            for (batch, clocks) in active {
                queue.write_buffer(&batch.params, 0, bytemuck::cast_slice(&clocks));
                batch.dispatch(&mut pass, clocks.len());
            }
        }
    }
}

impl super::Pipeline {
    fn motion_kernel(&mut self,device:&gpu::Device)->Result<&Kernel>{
        if self.motion.is_none(){self.motion=Some(Kernel::build(device)?);}
        self.motion.as_ref().context("GPU物理演算を準備できません")
    }
}

impl Renderer {
    pub(crate) fn reset_chains(&mut self){
        for rig in self.meshes.iter_mut().filter_map(|m|m.skin.as_mut()?.chain.as_mut()){
            rig.last=None;
            rig.scheduled=None;
        }
    }

    // The driver may spend hundreds of milliseconds creating a compute
    // pipeline. Only the device and immutable kernel cache leave this thread.
    // Bindings to the active meshes are created after the scene is rechecked.
    pub(crate) fn prepare_chain_pipelines(&mut self,scene:&Scene)
        ->Result<Option<impl FnOnce()->Result<()> + Send + 'static + use<>>>
    {
        let skin=self.skin.as_mut().context("GPU頂点変形を利用できません")?;
        let kernel=skin.motion_kernel(&self.device)?;
        let mut missing=[false;2];
        for actor in &scene.actors{
            if !actor.model.bodies.iter().any(dynamic){continue}
            let rigid=Rig::layout(&self.device,&actor.model)?.is_some();
            if kernel.slot(rigid).get().is_none(){missing[rigid as usize]=true;}
        }
        if !missing.contains(&true){return Ok(None)}
        let device=self.device.clone();
        let kernel=kernel.clone();
        Ok(Some(move||{
            for (i,needed) in missing.into_iter().enumerate(){
                if needed{kernel.pipeline(&device,i==1)?;}
            }
            Ok(())
        }))
    }

    pub(crate) fn try_chains(&mut self,scene:&Scene,mask:&[bool])->Result<u32>{
        ensure!(mask.len()==scene.actors.len()&&mask.len()==self.meshes.len(),
            "GPU頂点変形を有効にしてください");
        let skin=self.skin.as_mut().context("GPU頂点変形を利用できません")?;
        let kernel=skin.motion_kernel(&self.device)?;
        let limit = self.device.limits().max_storage_buffer_binding_size as usize;
        // Bone consists of five 16-byte vectors. A multiple of the device
        // alignment in vectors is safe for any array of whole bones.
        let stride = (self.device.limits().min_storage_buffer_offset_alignment as usize / 16).max(1);
        let mut pack = Packed::default();
        let mut actors = Vec::new();
        let mut bones = 0;
        for (index, (actor, &ready)) in scene.actors.iter().zip(mask).enumerate() {
            let model = &actor.model;
            if !model.bodies.iter().any(dynamic) { continue; }
            ensure!(ready, "物理演算を使うモデルの一部がGPU頂点変形に対応していません");
            let slot = self.meshes[index].skin.as_ref().context("モデルの頂点変形を準備中です")?;
            if let Some(chain) = &slot.chain {
                bones += chain.count();
                continue;
            }
            let Some(layout) = Rig::layout(&self.device, model)? else {
                bones += Preview::attach(&self.device, &self.queue, kernel, scene, &mut self.meshes, &[index], Packed::default())?;
                continue;
            };
            let end = pack.palette;
            pack.palette = end.next_multiple_of(stride);
            if !actors.is_empty() && !pack.fits(model, &layout, limit) {
                pack.palette = end;
                bones += Preview::attach(&self.device, &self.queue, kernel, scene, &mut self.meshes, &actors, pack)?;
                actors.clear();
                pack = Packed::default();
            }
            ensure!(pack.fits(model, &layout, limit), "GPUで扱える物理ジョイント数を超えています");
            actors.push(index);
            pack.push(model, layout);
        }
        if !actors.is_empty() {
            bones += Preview::attach(&self.device, &self.queue, kernel, scene, &mut self.meshes, &actors, pack)?;
        }
        ensure!(bones>0,"このシーンには対応する物理ボーンがありません");
        Ok(bones)
    }
    pub(crate) fn schedule_chains(&mut self,d:&Document,frame:f32)->u64{
        let mut updates=0;
        for (index,m) in self.meshes.iter_mut().enumerate(){
            if let Some(chain)=m.skin.as_mut().and_then(|s|s.chain.as_mut()){
                updates+=u64::from(chain.prepare(&self.queue,d,index,frame))*u64::from(chain.count());
            }
        }
        updates
    }
}
