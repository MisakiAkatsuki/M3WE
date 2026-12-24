//! Compute path for PMD / PMX. Animation, IK and physics supply the final
//! skeleton. The CPU path is retained for editing tools that inspect vertices.
use super::*;
use crate::model::Skin;
use glam::Mat3;
#[path="chain.rs"]
mod chain;
#[repr(C)]
#[derive(Clone,Copy,Pod,Zeroable)]
struct BindVertex {
    p:[f32;4],
    n:[f32;4],
    bones:[u32;4],
    weights:[f32;4],
    center:[f32;4],
    half:[f32;4],
    uv:[f32;4],
    span:[u32;4],
}
#[repr(C)]
#[derive(Clone,Copy,Pod,Zeroable)]
struct Bone {
    x:[f32;4],y:[f32;4],z:[f32;4],
    q:[f32;4],pivot:[f32;4],
}
impl Bone {
    fn new(basis:Mat3,t:Vec3,q:Quat,pivot:Vec3)->Self{
        Self{x:basis.x_axis.extend(t.x).to_array(),y:basis.y_axis.extend(t.y).to_array(),
             z:basis.z_axis.extend(t.z).to_array(),q:q.to_array(),pivot:pivot.extend(1.).to_array()}
    }
}
#[repr(C)]
#[derive(Clone,Copy,Pod,Zeroable)]
struct Params{count:u32,bones:u32,opacity:f32,scale:f32}

#[derive(Clone)]
pub(super) struct Pipeline {
    kernel:gpu::ComputePipeline,
    layout:gpu::BindGroupLayout,
    pub(super) contact: Option<ground_fit::Kernels>,
    motion:Option<chain::Kernel>,
    pub(super) rays:Option<ray::Kernels>,
}
impl Pipeline {
    pub(super) fn new(device:&gpu::Device)->Option<Self>{
        let limits=device.limits();
        if limits.max_storage_buffers_per_shader_stage<6 || limits.max_compute_invocations_per_workgroup<128{
            return None
        }
        device.push_error_scope(gpu::ErrorFilter::Validation);
        let module=device.create_shader_module(gpu::ShaderModuleDescriptor{
            label:Some("Morph and skin"),
            source:gpu::ShaderSource::Wgsl(include_str!("skin.wgsl").into()),
        });
        let kernel=device.create_compute_pipeline(&gpu::ComputePipelineDescriptor{
            label:Some("Morph and skin"),layout:None,module:&module,entry_point:Some("skin"),
            compilation_options:Default::default(),cache:None,
        });
        if let Some(e)=pollster::block_on(device.pop_error_scope()){
            eprintln!("GPU 頂点変形を初期化できません。CPU を使用します。{e}");
            return None
        }
        let layout=kernel.get_bind_group_layout(0);
        Some(Self { motion:None,rays:None,kernel, layout, contact: ground_fit::Kernels::new(device) })
    }
}
// The solver and skinning pass use the same slice of the bone palette.
// Each model keeps its original vertex streams and local bone indices.
struct Palette {
    buffer: gpu::Buffer,
    offset: u64,
    group: gpu::BindGroup,
}

struct Streams {
    layout: gpu::BindGroupLayout,
    source: gpu::Buffer,
    weights: gpu::Buffer,
    deltas: gpu::Buffer,
    params: gpu::Buffer,
}

impl Streams {
    fn bind(
        &self,
        device: &gpu::Device,
        vertex: &gpu::Buffer,
        surface: &gpu::Buffer,
        buffer: &gpu::Buffer,
        offset: u64,
        bytes: u64,
    ) -> Palette {
        let palette = gpu::BindingResource::Buffer(gpu::BufferBinding {
            buffer, offset, size: gpu::BufferSize::new(bytes),
        });
        let buffers = [
            self.source.as_entire_binding(), palette, self.weights.as_entire_binding(),
            self.deltas.as_entire_binding(), vertex.as_entire_binding(), surface.as_entire_binding(),
            self.params.as_entire_binding(),
        ];
        let group = device.create_bind_group(&gpu::BindGroupDescriptor {
            label: Some("Pose to vertex stream"), layout: &self.layout,
            entries: &buffers.into_iter().enumerate().map(|(i, resource)| gpu::BindGroupEntry {
                binding: i as u32, resource,
            }).collect::<Vec<_>>(),
        });
        Palette { buffer: buffer.clone(), offset, group }
    }
}

pub(super) struct Resident{
    chain:Option<chain::Preview>,
    local: Palette,
    streams: Streams,
    rest_bones:Vec<Vec3>,
    scratch:Vec<Bone>,
    morph_count:usize,
    count:u32,
    pub(super) queued:bool,
}

fn offsets(m:&Model,mut add:impl FnMut(usize,[f32;4])){
    // Preserve source order even for duplicate offsets within a morph.
    for (slot,mo) in m.morphs.iter().enumerate(){
        let tag=slot as u32;
        for &(index,delta) in &mo.offsets{
            if index<m.vertices.len(){add(index,delta.extend(f32::from_bits(tag)).to_array())}
        }
        if !matches!(mo.kind,3|4){continue}
        let tag=tag|((mo.kind as u32-2)<<30);
        for &(index,uv) in &mo.uvs{
            if index<m.vertices.len(){add(index,[uv.x,uv.y,0.,f32::from_bits(tag)])}
        }
    }
}

fn offset_count(m:&Model)->usize{
    m.morphs.iter().map(|mo|
        mo.offsets.len()+if matches!(mo.kind,3|4){mo.uvs.len()}else{0}
    ).sum()
}

pub(super) fn memory(m:&Model)->u64{
    (size_of::<BindVertex>()*m.vertices.len()+16*offset_count(m).max(1)
        +m.bones.len().max(1)*size_of::<Bone>()+4*m.morphs.len().max(1)+size_of::<Params>()) as u64
}

impl Resident{
    pub(super) fn fits(device:&gpu::Device,m:&Model,rigid:bool)->bool{
        let n=m.vertices.len();
        if n==0 || (rigid && n<512) || m.morphs.len()>=1<<30{return false}
        let limits=device.limits();
        let bytes=limits.max_storage_buffer_binding_size as usize;
        n<=bytes/size_of::<BindVertex>()
            && n.div_ceil(128)<=limits.max_compute_workgroups_per_dimension as usize
            && m.bones.len()<=bytes/size_of::<Bone>()
            && m.morphs.len()<=bytes/4
            && offset_count(m)<=bytes/16
    }

    pub(super) fn new(pipe:&Pipeline, device:&gpu::Device,m:&Model,rigid:bool,
        vertex:&gpu::Buffer,surface:&gpu::Buffer, uv:&[SurfaceVertex])->Self{
        let mut rest=m.vertices.iter().zip(uv).map(|(v,u)|{
            let (kind,c,h)=match (rigid,v.skin) {
                (true,_)=>(3,Vec3::ZERO,Vec3::ZERO),
                (_,Skin::Sdef{center,half})=>(1,center,half),
                (_,Skin::Qdef)=>(2,Vec3::ZERO,Vec3::ZERO),
                _=>(0,Vec3::ZERO,Vec3::ZERO),
            };
            BindVertex{
                p:v.pos.extend(1.).to_array(),n:v.normal.extend(0.).to_array(),
                bones:v.bones.map(|i|u32::try_from(i).unwrap_or(u32::MAX)),
                weights:v.weights.map(|w|if w.is_finite(){w}else{0.}),
                center:c.extend(0.).to_array(),half:h.extend(0.).to_array(),
                uv:[u.uv[0],u.uv[1],u.extra_uv[0],u.extra_uv[1]],span:[0,0,kind,0],
            }
        }).collect::<Vec<_>>();
        offsets(m,|i,_|rest[i].span[1]+=1);
        let mut cursor=0;
        for v in &mut rest{
            let count=v.span[1];
            v.span[0]=cursor;
            v.span[1]=cursor;
            cursor+=count;
        }
        let mut entries=vec![[0f32;4];cursor.max(1) as usize];
        offsets(m,|i,value|{
            let span=&mut rest[i].span;
            entries[span[1] as usize]=value;
            span[1]+=1;
            span[3]|=value[3].to_bits()>>30;
        });
        let immutable=|name:&str,data:&[u8]|device.create_buffer_init(&gpu::util::BufferInitDescriptor{
            label:Some(name),contents:data,usage:gpu::BufferUsages::STORAGE,
        });
        let dynamic=|name:&str,size:usize,usage|device.create_buffer(&gpu::BufferDescriptor{
            label:Some(name),size:size as u64,usage:usage|gpu::BufferUsages::COPY_DST,mapped_at_creation:false,
        });
        let source=immutable("Bind pose",bytemuck::cast_slice(&rest));
        let deltas=immutable("Vertex-local morph offsets",bytemuck::cast_slice(&entries));
        let basis=dynamic("Bone palette",m.bones.len().max(1)*size_of::<Bone>(),gpu::BufferUsages::STORAGE);
        let weights=dynamic("Morph weights",m.morphs.len().max(1)*4,gpu::BufferUsages::STORAGE);
        let params=dynamic("Deformation parameters",size_of::<Params>(),gpu::BufferUsages::UNIFORM);
        let streams = Streams { layout: pipe.layout.clone(), source, weights, deltas, params };
        let local = streams.bind(device, vertex, surface, &basis, 0, basis.size());
        Self{chain:None,local,streams,
            rest_bones:m.bones.iter().map(|b|b.pos).collect(),scratch:Vec::with_capacity(m.bones.len().max(1)),
            morph_count:m.morphs.len(),count:rest.len() as u32,queued:false}
    }

    fn palette(&self) -> &Palette {
        self.chain.as_ref().and_then(|c| c.shared.as_ref()).unwrap_or(&self.local)
    }

    fn write_bones(&self, queue: &gpu::Queue, bones: &[Bone]) {
        if !bones.is_empty() {
            let palette = self.palette();
            queue.write_buffer(&palette.buffer, palette.offset, bytemuck::cast_slice(bones));
        }
    }

    pub(super) fn stage(&mut self,queue:&gpu::Queue,pose:&Pose,opacity:f32,weights:&[f32])->Result<()>{
        self.scratch.clear();
        let scale=if let Some((t,q,scale))=pose.x_transform{
            self.scratch.push(Bone::new(Mat3::from_quat(q),t,q,t));
            scale
        }else{
            for ((&pos,&q),rest) in pose.joints.iter().zip(&pose.orientations).zip(&self.rest_bones){
                let basis=Mat3::from_quat(q);
                self.scratch.push(Bone::new(basis,pos-basis**rest,q,pos));
            }
            1.
        };
        ensure!(weights.len()==self.morph_count,"転送済みのモーフ数と現在のモーフ数が一致しません");
        self.write_bones(queue, &self.scratch);
        if !weights.is_empty(){queue.write_buffer(&self.streams.weights,0,bytemuck::cast_slice(weights));}
        self.update_opacity(queue,opacity,scale);
        Ok(())
    }

    // Keep the simulated bone transforms in GPU memory when a second camera
    // needs a different opacity for the same model.
    pub(super) fn update_opacity(&mut self,queue:&gpu::Queue,opacity:f32,scale:f32){
        let params=Params{count:self.count,bones:self.scratch.len() as u32,opacity,scale};
        queue.write_buffer(&self.streams.params,0,bytemuck::bytes_of(&params));
        self.queued=true;
    }
}
impl Pipeline{
    pub(super) fn encode(&self,mesh:&mut [Mesh],encoder:&mut gpu::CommandEncoder,queue:&gpu::Queue){
        if let Some(kernel)=&self.motion && mesh.iter().any(|m|m.skin.as_ref()
            .and_then(|s|s.chain.as_ref()).is_some_and(|c|c.pending())){
            kernel.encode(mesh,encoder,queue);
        }
        let mut pass=encoder.begin_compute_pass(&gpu::ComputePassDescriptor{
            label:Some("Deform models"),timestamp_writes:None,
        });
        pass.set_pipeline(&self.kernel);
        for item in mesh.iter_mut().filter_map(|m|m.skin.as_mut()){
            if !std::mem::take(&mut item.queued){continue}
            pass.set_bind_group(0,&item.palette().group,&[]);
            pass.dispatch_workgroups(item.count.div_ceil(128),1,1);
        }
    }
}
impl Renderer {
    pub(crate) fn gpu_actors(&self)->usize {
        self.meshes.iter().filter(|mesh|mesh.skin.is_some()).count()
    }
    pub(crate) fn deformation_plan(&self)->Vec<bool>{
        let cpu_bounds = self.style.shadows == Shadows::Soft && self.style.ground
            && self.skin.as_ref().is_none_or(|p| p.contact.is_none());
        self.meshes.iter().map(|m| m.skin.is_some() && !(cpu_bounds && m.ground_shadow)).collect()
    }
}

/// Diagnostic readback is intentionally absent from the playback path. Evaluate
/// both paths for the current source and include all visible models in one copy.
pub(crate) fn compare(path:&Path, frame:f32)->Result<()> {
    let mut d=crate::edit::Document::open(path)?;
    ensure!(frame.is_finite()&&frame>=0.&&frame<=d.scene.end as f32,"フレームが作品の範囲外です");
    let mut r=Renderer::for_preview(Default::default())?;
    r.upload(&d.scene.actors.iter().map(|a|&a.model).collect::<Vec<_>>())?;
    let mask=r.meshes.iter().map(|m|m.skin.is_some()).collect::<Vec<_>>();
    let host=d.evaluated(frame,false);
    let device=d.evaluated_for_view(frame,false,&mask);
    let mut segments=vec![];
    let mut length=0;
    let mut active=0;
    let mut special=[0usize;3];
    for (i,(mesh,p)) in r.meshes.iter_mut().zip(&device).enumerate(){
        let (Some(kernel),Some(weights))=(&mut mesh.skin,&p.gpu_weights) else{continue};
        if p.opacity<=0. {continue}
        active+=weights.iter().filter(|v|v.abs()>=1e-6).count();
        for v in &d.scene.actors[i].model.vertices{
            special[match v.skin{Skin::Linear=>0,Skin::Sdef{..}=>1,Skin::Qdef=>2}]+=1;
        }
        kernel.stage(&r.queue,p,p.opacity.clamp(0.,1.),weights)?;
        let n=mesh.original_uv.len() as u64;
        let surface=length+n*size_of::<Vertex>() as u64;
        let next=surface+n*size_of::<SurfaceVertex>() as u64;
        segments.push((i,length,surface,next));
        length=next;
    }
    ensure!(length>0,"GPU で比較できるモデルがありません");
    ensure!(length<=r.device.limits().max_buffer_size,"比較用メモリの上限を超えました");
    let copy=r.device.create_buffer(&gpu::BufferDescriptor{
        label:Some("Diagnostic pose readback"),size:length,mapped_at_creation:false,
        usage:gpu::BufferUsages::COPY_DST|gpu::BufferUsages::MAP_READ,
    });
    let mut encoder=r.device.create_command_encoder(&Default::default());
    r.skin.as_ref().context("GPU 頂点変形を利用できません")?.encode(&mut r.meshes,&mut encoder,&r.queue);
    for &(i,start,surface,end) in &segments{
        let m=&r.meshes[i];
        encoder.copy_buffer_to_buffer(&m.vertex_buffer,0,&copy,start,surface-start);
        encoder.copy_buffer_to_buffer(&m.surface_buffer,0,&copy,surface,end-surface);
    }
    let submitted=r.queue.submit([encoder.finish()]);
    let (tx,rx)=mpsc::channel();
    let slice=copy.slice(..);
    slice.map_async(gpu::MapMode::Read,move|v|{let _=tx.send(v);});
    r.device.poll(gpu::Maintain::WaitForSubmissionIndex(submitted));
    rx.recv()??;
    let data=slice.get_mapped_range();
    let mut dp=0f32;
    let mut dn=0f32;
    let mut du=0f32;
    let mut n=0usize;
    for &(i,start,surface,end) in &segments{
        let h=&host[i];
        let values:&[Vertex]=bytemuck::cast_slice(&data[start as usize..surface as usize]);
        let uvs:&[SurfaceVertex]=bytemuck::cast_slice(&data[surface as usize..end as usize]);
        ensure!(values.len()==h.positions.len()&&uvs.len()==h.normals.len(),"頂点数が一致しません");
        n+=values.len();
        for (j,v) in values.iter().enumerate(){
            let pos=Vec3::from_array(v.position).distance(h.positions[j]);
            let normal=Vec3::from_array(v.normal).distance(h.normals[j]);
            let original=&r.meshes[i].original_uv[j];
            let u=h.uvs.get(j).map_or(original.uv,|v|v.to_array());
            let e=h.extra_uvs.get(j).map_or(original.extra_uv,|v|v.to_array());
            let uv=glam::Vec2::from_array(uvs[j].uv).distance(u.into())+
                   glam::Vec2::from_array(uvs[j].extra_uv).distance(e.into());
            ensure!(pos.is_finite()&&normal.is_finite()&&uv.is_finite()
                && original.mouth_detail==uvs[j].mouth_detail && original.edge_scale==uvs[j].edge_scale
                && v.opacity==h.opacity.clamp(0.,1.),"不正な頂点出力です　モデル {}、頂点 {}",i+1,j);
            dp=dp.max(pos);dn=dn.max(normal);du=du.max(uv);
        }
    }
    println!("{}",serde_json::json!({"frame":frame,"backend":format!("{:?}",r.backend),
        "models":segments.len(),"vertices":n,"linear":special[0],"sdef":special[1],"qdef":special[2],
        "active_morphs":active,"max_position":dp,"max_normal":dn,"max_uv":du}));
    Ok(())
}
