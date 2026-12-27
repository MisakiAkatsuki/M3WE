//! A bake has its own palettes, simulation history and clock. Sharing only
//! immutable pipelines and the queue lets the editor keep presenting a scene.
use super::*;
use crate::scene::{self, Joint};

pub(crate) struct GpuBaker {
    device: gpu::Device,
    queue: gpu::Queue,
    kernel: Option<Kernel>,
}

impl Renderer {
    pub(crate) fn gpu_baker(&self) -> GpuBaker {
        GpuBaker {
            device: self.device.clone(),
            queue: self.queue.clone(),
            kernel: self.skin.as_ref().and_then(|k| k.motion.clone()),
        }
    }
}

struct RigGroup {
    actors: Vec<usize>,
    palette: gpu::Buffer,
    rig: Rig,
    offset: usize,
}

impl RigGroup {
    fn create(device:&gpu::Device,kernel:&Kernel,scene:&Scene,actors:Vec<usize>,pack:Packed,offset:usize)->Result<Self>{
        let first=&scene.actors[actors[0]].model;
        let count=if pack.parts.is_empty(){first.bones.len()}else{pack.palette};
        let palette=bone_buffer(device,count);
        let rig=Rig::build(device,kernel,&palette,first,pack)?
            .context("物理ボーンに有効な長さがありません")?;
        debug_assert_eq!(rig.parts.len(),actors.len());
        Ok(Self{actors,palette,rig,offset})
    }
    fn clocks(&self)->usize { self.actors.len()*size_of::<Params>() }
    fn impulses(&self)->usize {
        self.rig.parts.iter().map(|part|part.impulses*size_of::<Impulse>()).sum()
    }
    fn lanes(&self)->impl Iterator<Item=(usize,&Part)> {
        self.actors.iter().copied().zip(&self.rig.parts)
    }
}

// Sample the animation independently for each frame. Writes go directly to
// ordered, disjoint rows of a single upload buffer. Only the rigid solver
// needs the previous frame, and that history stays on the GPU.
struct Upload<'a> {
    scene: &'a Scene,
    options: &'a physics::Options,
    groups: &'a [RigGroup],
    targets: Vec<usize>,
    row_size: usize,
}

impl Upload<'_> {
    fn prepare(&self, first:u32, last:u32, bytes:&mut [u8]) -> Result<()> {
        use rayon::prelude::*;
        let rows=&mut bytes[..self.row_size*(last-first+1) as usize];
        let sample = |(offset,row):(usize,&mut [u8])| -> Result<()> {
            let index=first+offset as u32;
            let ticks=self.options.hz/30;
            let tick=index*ticks;
            let rig=scene::sample_rigs(self.scene,index as f32,Some(&self.targets),None,|_,_,_|{});
            let mut cursor=0;
            for group in self.groups {
                // One contiguous upload per binding. Each model retains its
                // own animated wind, impulse morphs, joints and local indices.
                let mut clock=cursor;
                let mut kick=clock+group.clocks();
                cursor=kick+group.impulses();
                for (actor,part) in group.lanes() {
                    let (params,impulses)=part.parameters(self.options,self.scene,actor,tick,tick.checked_sub(ticks));
                    row[clock..clock+size_of::<Params>()].copy_from_slice(bytemuck::bytes_of(&params));
                    clock+=size_of::<Params>();
                    let size=part.impulses*size_of::<Impulse>();
                    if !impulses.is_empty(){
                        row[kick..kick+size].copy_from_slice(bytemuck::cast_slice(&impulses));
                    }
                    kick+=size;
                    let bones=&self.scene.actors[actor].model.bones;
                    let pose=&rig[actor];
                    ensure!(pose.len()==bones.len(), "物理演算中にボーン数が変わりました");
                    for (b,joint) in bones.iter().zip(pose.iter()) {
                        let basis=Mat3::from_quat(joint.q);
                        let value=Bone::new(basis,joint.p-basis*b.pos,joint.q,joint.p);
                        row[cursor..cursor+size_of::<Bone>()].copy_from_slice(bytemuck::bytes_of(&value));
                        cursor+=size_of::<Bone>();
                    }
                }
            }
            debug_assert_eq!(cursor,row.len());
            Ok(())
        };
        if last>first && let Some(pool)=scene::frame_pool() {
            pool.install(||rows.par_chunks_exact_mut(self.row_size).enumerate().try_for_each(sample))
        } else {
            rows.chunks_exact_mut(self.row_size).enumerate().try_for_each(sample)
        }
    }
}

impl GpuBaker {
    /// Sample each animation frame from zero. Interpolate the kinematic
    /// bodies at the physics rate inside the same kernel as the viewport,
    /// even for a late selection. Limit each submission by its memory cost.
    /// Read back only the requested frames, never the warm-up ticks.
    pub(crate) fn freeze(
        self, scene: &Scene, start: u32, end: u32, settings: &physics::Options,
        mut progress: impl FnMut(u32) -> bool,
    ) -> Result<physics::Cache> {
        ensure!(start <= end && end <= scene.end && end <= 1_000_000, "物理演算の固定範囲を確認してください");
        ensure!(progress(0), "固定を中止しました");
        ensure!(scene.actors.iter().all(|a| a.motion.physics_off.is_empty()),
            "物理演算の切り替えキーがある作品は通常の物理演算で固定してください");
        let Self { device, queue, kernel } = self;
        let kernel = match kernel { Some(k) => k, None => Kernel::build(&device)? };
        let options = settings.sanitized();
        let hz = options.hz;
        let ticks = hz / 30;
        let mut groups=Vec::new();
        let mut pack=Packed::default();
        let mut indices=Vec::new();
        let mut stride=0usize;
        let mut work=0u64;
        let limit=device.limits().max_storage_buffer_binding_size as usize;
        let mut flush=|indices:&mut Vec<usize>,pack:&mut Packed|->Result<()>{
            if !indices.is_empty(){
                let group=RigGroup::create(&device,&kernel,scene,std::mem::take(indices),std::mem::take(pack),stride)?;
                stride+=group.palette.size() as usize;
                groups.push(group);
            }
            Ok(())
        };
        for (actor,a) in scene.actors.iter().enumerate(){
            let m=&a.model;
            work+=(m.bones.len()+m.morphs.len()+m.bodies.len()+m.joints.len()) as u64;
            if m.bones.is_empty() || !m.bodies.iter().any(dynamic){continue;}
            ensure!(m.bones.len()*size_of::<Bone>()<=limit,"GPUで扱えるボーン数を超えています");
            if let Some(layout)=Rig::layout(&device,m)? {
                if !pack.fits(m,&layout,limit){
                    flush(&mut indices,&mut pack)?;
                    ensure!(pack.fits(m,&layout,limit),"GPUで扱える物理ジョイント数を超えています");
                }
                indices.push(actor);
                pack.push(m,layout);
            } else {
                // A distance-chain model uses a different kernel and bindings.
                flush(&mut indices,&mut pack)?;
                indices.push(actor);
                flush(&mut indices,&mut pack)?;
            }
        }
        flush(&mut indices,&mut pack)?;
        let mut bones=Vec::new();
        for (actor,part) in groups.iter().flat_map(RigGroup::lanes){
            bones.extend(part.bones.iter().map(|&id|(actor,id)));
        }
        ensure!(!bones.is_empty(), "物理演算で動くボーンがありません");
        let count = bones.len().saturating_mul((end - start + 1) as usize);
        ensure!(count <= physics::MAX_BAKED / 28, "固定データが 28 MB を超えます。固定範囲を短くしてください");
        ensure!(work.saturating_mul((end as u64 + 1) * ticks as u64) <= 60_000_000,
            "0 F からの計算量が上限を超えます。終了フレームか演算頻度を下げてください");
        let per_frame = stride + groups.iter().map(|g|g.clocks()+g.impulses()).sum::<usize>();
        let limit = (device.limits().max_buffer_size as usize).min(32 * 1024 * 1024);
        // Amortize submission and readback while bounding cancel latency.
        let chunk = (limit / per_frame).min(32) as u32;
        ensure!(chunk > 0, "1フレーム分のボーンがGPUの作業領域に収まりません");
        let output = device.create_buffer(&gpu::BufferDescriptor {
            label: Some("Baked bone readback"), size: stride as u64 * chunk as u64,
            usage: gpu::BufferUsages::MAP_READ | gpu::BufferUsages::COPY_DST, mapped_at_creation: false,
        });
        let sampler=Upload { scene, options:&options, groups:&groups,
            targets:groups.iter().flat_map(|g|g.actors.iter().copied()).collect(), row_size:per_frame };
        let mut upload=vec![0u8;per_frame*chunk as usize];
        sampler.prepare(0,(chunk-1).min(end),&mut upload)?;
        let mut samples = Vec::with_capacity(count);
        for first in (0..=end).step_by(chunk as usize) {
            let last = (first + chunk - 1).min(end);
            let staging = device.create_buffer_init(&gpu::util::BufferInitDescriptor {
                label: Some("Animation frames"), contents:&upload[..per_frame*(last-first+1) as usize],
                usage: gpu::BufferUsages::COPY_SRC,
            });
            let mut encoder = device.create_command_encoder(&gpu::CommandEncoderDescriptor { label: Some("Bake GPU motion") });
            let mut cursor = 0u64;
            let mut written = 0u64;
            for index in first..=last {
                ensure!(progress(index), "固定を中止しました");
                for a in &groups {
                    encoder.copy_buffer_to_buffer(&staging,cursor,&a.rig.params,0,a.clocks() as u64);
                    cursor+=a.clocks() as u64;
                    if let Some(buffer)=&a.rig.impulses {
                        let bytes=a.impulses() as u64;
                        encoder.copy_buffer_to_buffer(&staging,cursor,buffer,0,bytes);
                        cursor+=bytes;
                    }
                    encoder.copy_buffer_to_buffer(&staging,cursor,&a.palette,0,a.palette.size());
                    cursor+=a.palette.size();
                }
                {
                    let mut pass = encoder.begin_compute_pass(&gpu::ComputePassDescriptor {
                        label: Some("Simulate secondary motion"), timestamp_writes: None,
                    });
                    for a in &groups {
                        a.rig.dispatch(&mut pass,a.rig.parts.len());
                    }
                }
                if index >= start {
                    for a in &groups {
                        encoder.copy_buffer_to_buffer(&a.palette, 0, &output, written + a.offset as u64, a.palette.size());
                    }
                    written += stride as u64;
                }
            }
            let submitted = queue.submit([encoder.finish()]);
            let pending=(written>0).then(||{
                let slice = output.slice(..written);
                let (tx, rx) = std::sync::mpsc::sync_channel(1);
                slice.map_async(gpu::MapMode::Read, move |r| { let _ = tx.send(r); });
                (slice,rx)
            });
            // The GPU owns the staging copy. Prepare the next animation
            // frames now, but keep history updates and readback in order.
            let prepared=if last<end {
                sampler.prepare(last+1,(last+chunk).min(end),&mut upload)
            }else{Ok(())};
            let _ = device.poll(gpu::Maintain::WaitForSubmissionIndex(submitted));
            let Some((slice,rx))=pending else{prepared?;continue};
            rx.recv().context("物理演算の読み戻しが中断されました")??;
            {
                let bytes = slice.get_mapped_range();
                for row in bytes.chunks_exact(stride) {
                    for (base,part) in groups.iter().flat_map(|g|g.lanes().map(move |(_,p)|(g.offset,p))) {
                        for &id in &part.bones {
                            let at = base + (part.offsets[2] as usize + id) * size_of::<Bone>();
                            let b: Bone = bytemuck::pod_read_unaligned(&row[at..at + size_of::<Bone>()]);
                            let q = Quat::from_array(b.q).normalize();
                            let p = Vec3::from_slice(&b.pivot);
                            samples.push(Joint { p, q });
                        }
                    }
                }
            }
            output.unmap();
            prepared?;
        }
        let result = physics::Cache::from_gpu_samples(scene, start, end, &bones, samples)?;
        ensure!(progress(end + 1), "固定を中止しました");
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::motion::Actor;

    #[test]
    #[ignore = "Requires a compute device"]
    fn gpu_hinge_and_bake_range() -> Result<()> {
        use crate::model::{Bone as BoneDef, JointLimit};
        // Pendulum with a locked lateral axis and an offset pivot.
        let mut scene = scene::blank();
        let head = Vec3::Y * 8.;
        let m = Model {
            bones: vec![
                BoneDef { name: "支点".into(), pos: head, ..Default::default() },
                BoneDef { name: "先端".into(), pos: head, parent: Some(0), ..Default::default() },
            ],
            hierarchy: vec![0,1], deform_order: vec![0,1],
            bodies: vec![
                Body { bone: Some(0), position: head+Vec3::Y, size: Vec3::splat(0.2), ..Default::default() },
                Body { mode: 1, bone: Some(1), position: head-Vec3::Y,
                    shape: 2, size: Vec3::new(0.2,1.6,0.), mass: 0.5, linear_drag: 0.5,
                    angular_drag: 0.7, ..Default::default() },
            ],
            joints: vec![JointLimit { a: 0, b: 1, position: head,
                angle_min: Vec3::new(-0.25,0.,0.), angle_max: Vec3::new(0.25,0.,0.),
                angular_spring: Vec3::splat(3.), ..Default::default() }],
            ..Default::default()
        };
        scene.actors.push(Actor { model:m, motion:Default::default(), accessory:vec![] });
        let renderer = Renderer::new()?;
        let kernel = Kernel::build(&renderer.device)?;
        for (hz,modern) in [(30,false),(60,false),(120,true)] {
            let options = physics::Options { hz, modern, direction: Vec3::new(0.,-0.8,0.6), ..Default::default() };
            let run=||GpuBaker{kernel:Some(kernel.clone()),..renderer.gpu_baker()};
            let mut gpu=run().freeze(&scene,0,18,&options,|_|true)?;
            let mut range=run().freeze(&scene,12,18,&options,|_|true)?;
            let mut cpu=physics::Cache::default();
            cpu.freeze(&scene,0,18,0,&options)?;
            let mut peak=0f32;
            for i in 0..=18 {
                let f=i as f32;
                let sample=|c:&mut physics::Cache|c.rigs(&scene,f,0,&options,false,true)[0][1];
                let a=sample(&mut gpu);
                let b=sample(&mut cpu);
                peak=peak.max((a.q*Vec3::Y).z.abs());
                assert!(a.p.distance(b.p)<0.005 && (a.q*Vec3::Y).distance(b.q*Vec3::Y)<0.005,
                    "{hz} Hz {i} F  {:?} {:?}",a.q,b.q);
                if i>=12 {
                    let c=sample(&mut range);
                    assert!(a.p.distance(c.p)<1e-5 && a.q.dot(c.q).abs()>0.99999);
                }
            }
            assert!(peak>0.05 && peak<0.26,"{hz} Hz {peak}");
        }
        Ok(())
    }

    #[test]
    #[ignore = "Requires a compute device"]
    fn gpu_impulse_morph_tracks_source_frames() -> Result<()> {
        use crate::{model::{Bone as BoneDef, Impulse as Kick, Morph}, motion::FaceKey};
        let mut scene=scene::blank();
        let pos=Vec3::Y*10.;
        let m=Model {
            pmx:true,
            bones:vec![BoneDef {name:"裾".into(),pos,..Default::default()}],
            hierarchy:vec![0],deform_order:vec![0],
            bodies:vec![Body {mode:1,bone:Some(0),position:pos,mass:2.,
                size:Vec3::ONE,..Default::default()}],
            morphs:vec![
                Morph {name:"風".into(),kind:0,members:vec![(1,0.5)],..Default::default()},
                Morph {name:"衝撃".into(),kind:10,..Default::default()},
                Morph {name:"停止".into(),kind:10,..Default::default()},
            ],
            morph_order:vec![0],
            impulses:vec![
                (1,Kick {local:true,linear:Vec3::X*6.,angular:Vec3::Z,..Default::default()}),
                (1,Kick {linear:Vec3::Y*2.,..Default::default()}),
                (2,Kick::default()),
            ],
            ..Default::default()
        };
        let mut actor=Actor {model:m,motion:Default::default(),accessory:vec![]};
        actor.motion.faces.insert("風".into(),vec![
            FaceKey{frame:0,value:1.},FaceKey{frame:1,value:0.},
            FaceKey{frame:2,value:1.},FaceKey{frame:3,value:0.},
        ]);
        actor.motion.faces.insert("停止".into(),vec![
            FaceKey{frame:4,value:0.},FaceKey{frame:5,value:1.},FaceKey{frame:6,value:0.},
        ]);
        // A second rig with identical local indices must not receive the first rig's kicks.
        let mut quiet = actor.clone();
        quiet.motion.faces.clear();
        scene.actors.extend([actor, quiet]);
        let renderer=Renderer::new()?;
        let kernel=Kernel::build(&renderer.device)?;
        for hz in [30,60,120] {
            let o=physics::Options {hz,acceleration:0.,floor:false,..Default::default()};
            let mut cpu=physics::Cache::default();
            cpu.freeze(&scene,0,9,0,&o)?;
            let mut gpu=GpuBaker {kernel:Some(kernel.clone()),..renderer.gpu_baker()}
                .freeze(&scene,0,9,&o,|_|true)?;
            let sample=|cache:&mut physics::Cache,f|cache.rigs(&scene,f,0,&o,false,true)[0][0];
            for i in 0..=9 {
                let a=sample(&mut cpu,i as f32);
                let b=sample(&mut gpu,i as f32);
                let quiet = gpu.rigs(&scene, i as f32, 0, &o, false, true)[1][0];
                assert!(quiet.p.distance(pos) < 0.0002 && quiet.q.w.abs() > 0.99999);
                assert!(a.p.distance(b.p)<0.0002 && a.q.dot(b.q).abs()>0.99999,
                    "{hz} Hz at {i} F, CPU {:?} GPU {:?}",a.p,b.p);
            }
            let kicked=sample(&mut gpu,1.);
            assert!(kicked.p.x>0.04 && kicked.p.y>pos.y && kicked.q.z>0.);
            assert!(sample(&mut gpu,5.).p.distance(sample(&mut gpu,9.).p)<0.0001);
        }
        Ok(())
    }

    // A simulated bone must carry the same world translation as a keyed
    // bone all the way to the final PMX vertex buffer, including QDEF.
    #[test]
    #[ignore = "Requires a compute device"]
    fn gpu_preview_keeps_separate_history_after_hiding_first_actor() -> Result<()> {
        use crate::{model::{Bone as BoneDef, Impulse as Kick, Material, Morph, Vertex as Source}, motion::FaceKey};
        let mut scene = scene::blank();
        for x in [-3., 5.] {
            let pos = Vec3::new(x, 10., 0.);
            let model = Model {
                pmx: true,
                bones: vec![BoneDef { name: "裾".into(), pos, ..Default::default() }],
                hierarchy: vec![0], deform_order: vec![0],
                bodies: vec![Body { mode: 1, bone: Some(0), position: pos, mass: 1.,
                    size: Vec3::ONE, ..Default::default() }],
                morphs: vec![Morph { name: "衝撃".into(), kind: 10, ..Default::default() }],
                impulses: vec![(0, Kick { linear: Vec3::X * x, ..Default::default() })],
                vertices: [pos, pos + Vec3::X, pos + Vec3::Y].map(|pos| Source {
                    pos, normal: Vec3::Z, bones: [0; 4], weights: [1., 0., 0., 0.],
                    ..Default::default()
                }).to_vec(),
                indices: vec![0, 1, 2], materials: vec![Material { count: 3, ..Default::default() }],
                ..Default::default()
            };
            let mut actor = Actor { model, motion: Default::default(), accessory: vec![] };
            actor.motion.faces.insert("衝撃".into(), vec![
                FaceKey { frame: 0, value: 1. }, FaceKey { frame: 1, value: 0. },
                FaceKey { frame: 2, value: 1. }, FaceKey { frame: 3, value: 0. },
            ]);
            scene.actors.push(actor);
        }
        let mut doc = Document::new(scene, None);
        doc.physics = physics::Options { hz: 60, acceleration: 0., floor: false, ..Default::default() };
        let mut r = Renderer::for_preview(Default::default())?;
        r.upload(&[&doc.scene.actors[0].model, &doc.scene.actors[1].model])?;
        assert_eq!(r.try_chains(&doc.scene, &[true; 2])?, 2);
        let chain = |i: usize| r.meshes[i].skin.as_ref().unwrap().chain.as_ref().unwrap().batch.clone();
        assert!(std::sync::Arc::ptr_eq(&chain(0), &chain(1)));
        let mut baked = r.gpu_baker().freeze(&doc.scene, 0, 4, &doc.physics, |_| true)?;
        let size = size_of::<Vertex>() as u64;
        let copy = r.device.create_buffer(&gpu::BufferDescriptor {
            label: Some("Preview pose check"), size: 4 * size,
            usage: gpu::BufferUsages::MAP_READ | gpu::BufferUsages::COPY_DST, mapped_at_creation: false,
        });
        let mut expected = Vec::new();
        for (frame, visible) in [(0, [true, true]), (2, [false, true]), (4, [true, false]), (4, [true, true])] {
            r.schedule_chains(&doc, frame as f32);
            let poses = baked.rigs(&doc.scene, frame as f32, 0, &doc.physics, false, true);
            for (i, actor) in doc.scene.actors.iter().enumerate() {
                if !visible[i] { continue; }
                let pose = Pose { joints: vec![actor.model.bones[0].pos],
                    orientations: vec![Quat::IDENTITY], ..Default::default() };
                r.meshes[i].skin.as_mut().unwrap().stage(&r.queue, &pose, 1., &[0.])?;
            }
            let mut encoder = r.device.create_command_encoder(&Default::default());
            r.skin.as_ref().unwrap().encode(&mut r.meshes, &mut encoder, &r.queue);
            for (mesh, shown) in r.meshes.iter().zip(visible) {
                let chain = mesh.skin.as_ref().unwrap().chain.as_ref().unwrap();
                assert_eq!(chain.pending(), !shown);
            }
            if frame != 0 {
                for i in 0..2 {
                    if !visible[i] { continue; }
                    encoder.copy_buffer_to_buffer(&r.meshes[i].vertex_buffer, 0, &copy, expected.len() as u64 * size, size);
                    expected.push(poses[i][0].p);
                }
            }
            r.queue.submit([encoder.finish()]);
        }
        let (tx, rx) = std::sync::mpsc::channel();
        copy.slice(..).map_async(gpu::MapMode::Read, move |v| { let _ = tx.send(v); });
        let _ = r.device.poll(gpu::Maintain::Wait);
        rx.recv()??;
        let data = copy.slice(..).get_mapped_range();
        let actual = bytemuck::cast_slice::<_, Vertex>(&data);
        assert_eq!(actual.len(), expected.len());
        assert!(expected[0].x > 5. && expected[1].x < -3.);
        for (vertex, reference) in actual.iter().zip(expected) {
            let point = Vec3::from_array(vertex.position);
            assert!(point.distance(reference) < 0.0002, "{point:?} vs {reference:?}");
        }
        Ok(())
    }

    #[test]
    #[ignore = "Requires a compute device"]
    fn gpu_simulated_qdef_translation() -> Result<()> {
        use crate::model::{Bone as BoneDef,JointLimit,Material,Vertex as Source};
        let position=Vec3::new(2.,5.,1.);
        let shift=Vec3::new(5.,-2.,3.);
        let rot=Quat::from_rotation_z(0.35);
        let model=Model {
            pmx:true,
            bones:vec![BoneDef {name:"支点".into(),pos:Vec3::X,..Default::default()},
                BoneDef {name:"裾".into(),pos:Vec3::Y,..Default::default()}],
            hierarchy:vec![0,1],deform_order:vec![0,1],
            bodies:vec![Body {bone:Some(0),position:Vec3::X,..Default::default()},
                Body {bone:Some(1),mode:1,mass:1.,position:Vec3::Y*2.,size:Vec3::ONE,..Default::default()}],
            joints:vec![JointLimit {a:0,b:1,..Default::default()}],
            vertices:[0.,0.5,1.].map(|w|Source {pos:position,normal:Vec3::Y,skin:Skin::Qdef,
                bones:[0,1,0,0],weights:[1.-w,w,0.,0.],..Default::default()}).to_vec(),
            indices:vec![0,1,2],materials:vec![Material {count:3,..Default::default()}],
            ..Default::default()
        };
        let mut scene=scene::blank();
        scene.actors.push(Actor {model,motion:Default::default(),accessory:vec![]});
        let doc=Document::new(scene,None);
        let mut r=Renderer::for_preview(Default::default())?;
        r.upload(&[&doc.scene.actors[0].model])?;
        assert_eq!(r.try_chains(&doc.scene,&[true])?,1);
        let pose=Pose {joints:vec![shift+rot*Vec3::X,shift+rot*Vec3::Y],
            orientations:vec![rot,-rot],..Default::default()};
        r.meshes[0].skin.as_mut().context("GPU頂点変形")?.stage(&r.queue,&pose,1.,&[])?;
        r.schedule_chains(&doc,0.);
        let bytes=(3*size_of::<Vertex>()) as u64;
        let copy=r.device.create_buffer(&gpu::BufferDescriptor {label:Some("QDEF readback"),size:bytes,
            usage:gpu::BufferUsages::MAP_READ|gpu::BufferUsages::COPY_DST,mapped_at_creation:false});
        let mut encoder=r.device.create_command_encoder(&Default::default());
        r.skin.as_ref().unwrap().encode(&mut r.meshes,&mut encoder,&r.queue);
        encoder.copy_buffer_to_buffer(&r.meshes[0].vertex_buffer,0,&copy,0,bytes);
        let index=r.queue.submit([encoder.finish()]);
        let (tx,rx)=std::sync::mpsc::channel();
        copy.slice(..).map_async(gpu::MapMode::Read,move|v|{let _=tx.send(v);});
        r.device.poll(gpu::Maintain::WaitForSubmissionIndex(index));
        rx.recv()??;
        let data=copy.slice(..).get_mapped_range();
        for v in bytemuck::cast_slice::<_,Vertex>(&data){
            assert!(Vec3::from_array(v.position).distance(shift+rot*position)<0.00001);
            assert!(Vec3::from_array(v.normal).distance(rot*Vec3::Y)<0.00001);
        }
        Ok(())
    }

    // Compare the same live physics commands with and without packing.
    // Keep identical animated palettes, clocks and shaders. No swap chain,
    // vertex deformation, image readback or refresh-rate cap is involved.
    #[test]
    #[ignore = "Requires a compute device and a multi-model M3WE_TEST_SCENE"]
    fn measure_preview_batches() -> Result<()> {
        let path = std::path::PathBuf::from(std::env::var_os("M3WE_TEST_SCENE").context("M3WE_TEST_SCENE")?);
        let (scene, settings) = crate::project::open(&path)?;
        let mut doc = Document::new(scene, None);
        doc.physics = settings.job.physics.sanitized();
        let backend = match std::env::var("M3WE_GPU").as_deref() {
            Ok("dx12") => Some(gpu::Backends::DX12),
            Ok("vulkan") => Some(gpu::Backends::VULKAN),
            _ => None,
        };
        let mut r = Renderer::create_with_api(Some(Default::default()), PreviewDevice::Automatic, backend)?;
        let models: Vec<_> = doc.scene.actors.iter().map(|a| &a.model).collect();
        r.upload(&models)?;
        let mask = r.deformation_plan();
        r.try_chains(&doc.scene, &mask)?;
        let kernel = r.skin.as_ref().unwrap().motion.as_ref().unwrap().clone();
        let ids: Vec<_> = r.meshes.iter().enumerate()
            .filter(|(_, m)| m.skin.as_ref().is_some_and(|s| s.chain.is_some()))
            .map(|(i, _)| i).collect();
        ensure!(ids.len() >= 2, "物理演算を使うモデルが2体以上必要です");
        let mut separate = Vec::new();
        for &i in &ids {
            let mut data = Packed::default();
            if let Some(layout) = Rig::layout(&r.device, models[i])? { data.push(models[i], layout); }
            let packed = r.meshes[i].skin.as_mut().unwrap().chain.take();
            Preview::attach(&r.device, &r.queue, &kernel, &doc.scene, &mut r.meshes, &[i], data)?;
            separate.push(std::mem::replace(&mut r.meshes[i].skin.as_mut().unwrap().chain, packed));
        }
        let ticks = doc.scene.end.min(90) * 2;
        let mut rows = Vec::new();
        for k in 0..=ticks {
            let joints = scene::sample_rigs(&doc.scene, k as f32 * 0.5, Some(&ids), None, |_,_,_| {});
            let mut row = Vec::new();
            for &i in &ids {
                let mut values = Vec::new();
                for (b, j) in models[i].bones.iter().zip(joints[i].iter()) {
                    let basis = Mat3::from_quat(j.q);
                    values.push(Bone::new(basis, j.p - basis * b.pos, j.q, j.p));
                }
                row.push(values);
            }
            rows.push(row);
        }
        let api = r.backend;
        let mut packed = true;
        let mut run = |together: bool, n: usize| -> Result<f64> {
            if packed != together {
                for (&i, alt) in ids.iter().zip(&mut separate) {
                    std::mem::swap(alt, &mut r.meshes[i].skin.as_mut().unwrap().chain);
                }
                packed = together;
            }
            r.reset_chains();
            let start = std::time::Instant::now();
            for (k, row) in rows.iter().take(n).enumerate() {
                r.schedule_chains(&doc, k as f32 * 0.5);
                for (&i, values) in ids.iter().zip(row) {
                    let skin = r.meshes[i].skin.as_mut().unwrap();
                    skin.write_bones(&r.queue, values);
                    skin.queued = true;
                }
                let mut encoder = r.device.create_command_encoder(&Default::default());
                kernel.encode(&mut r.meshes, &mut encoder, &r.queue);
                r.queue.submit([encoder.finish()]);
            }
            let _ = r.device.poll(gpu::Maintain::Wait);
            Ok(start.elapsed().as_secs_f64() * 1000. / n as f64)
        };
        for mode in [true, false] { run(mode, rows.len().min(8))?; }
        for mode in [false, true, true, false, false, true] {
            let elapsed = run(mode, rows.len())?;
            eprintln!("preview GPU: {:?} rigs={} frames={} grouped={} elapsed={:.4}ms/frame",
                api, ids.len(), rows.len(), mode, elapsed);
        }
        Ok(())
    }

    // Measure the same physical point in both solvers. The animated pose
    // provides a third reference so a motionless or reset chain is visible.
    fn reference_renderer() -> Result<Renderer> {
        let backend = match std::env::var("M3WE_GPU").as_deref() {
            Ok("dx12") => gpu::Backends::DX12,
            Ok("vulkan") => gpu::Backends::VULKAN,
            _ => return Renderer::new(),
        };
        Renderer::create_with_api(None, PreviewDevice::Automatic, Some(backend))
    }

    #[test]
    #[ignore = "Requires a compute device"]
    fn gpu_fast_body_does_not_cross_a_capsule() -> Result<()> {
        use crate::{model::{Bone as BoneDef, JointLimit}, motion::BoneKey};
        // A torso moves entirely past a thin strand in one tick. The final
        // poses alone never overlap. The neighbouring rig has collisions off.
        let mut scene = scene::blank();
        let at = Vec3::Y * 10.;
        let model = Model {
            bones: vec![
                BoneDef { name: "体".into(), pos: at, movable: true, ..Default::default() },
                BoneDef { name: "髪".into(), pos: at, ..Default::default() },
            ],
            hierarchy: vec![0,1], deform_order: vec![0,1],
            bodies: vec![
                Body { bone: Some(0), position: at, shape: 1, mask: 2,
                    size: Vec3::new(1., 1.5, 0.12), ..Default::default() },
                Body { mode: 1, bone: Some(1), position: at, shape: 2, group: 1, mask: 1,
                    size: Vec3::new(0.08, 1., 0.), mass: 0.5, ..Default::default() },
            ],
            // Use an unrestricted joint to exercise the full rigid solver.
            joints: vec![JointLimit { a: 0, b: 1, position: at,
                lower: Vec3::splat(-10.), upper: Vec3::splat(10.),
                angle_min: Vec3::splat(-3.), angle_max: Vec3::splat(3.), ..Default::default() }],
            ..Default::default()
        };
        let mut actor = Actor {model, motion: Default::default(), accessory: vec![]};
        actor.motion.bones.insert("体".into(), vec![
            BoneKey {frame: 0, pos: -Vec3::Z, ..Default::default()},
            BoneKey {frame: 1, pos: Vec3::Z, ..Default::default()},
        ]);
        let mut excluded = actor.clone();
        excluded.model.bodies[0].mask = 0;
        // Two sloping faces pinch a strand like the upper arm and torso.
        // Resolving the second plane alone would leave it inside the first.
        let mut corner = actor.clone();
        corner.motion.bones.clear();
        let angle = 75f32.to_radians();
        let normals = [angle, -angle].map(|a| Quat::from_rotation_y(a) * Vec3::Z);
        let side = corner.model.bodies[0].clone();
        corner.model.bodies.push(side);
        for (i, normal) in normals.into_iter().enumerate() {
            let wall = &mut corner.model.bodies[2 * i];
            wall.position = at - normal * 0.13;
            wall.rotation = Vec3::Y * [angle, -angle][i];
            wall.size.z = 0.1;
        }
        let rounded = |shape| {
            let mut rig = actor.clone();
            rig.model.bodies[0].shape = shape;
            rig.model.bodies[0].size = Vec3::new(0.12, 1., 0.);
            rig
        };
        let (sphere, capsule) = (rounded(0), rounded(2));
        // The capsule itself clears the wall. The half-weighted cross
        // section at the attachment would still clip it by 0.05.
        let mut blend = actor.clone();
        blend.motion.bones.clear();
        let m = &mut blend.model;
        m.bones.push(BoneDef { name: "頭".into(), pos: at, ..Default::default() });
        m.bones[1].parent = Some(2);
        m.hierarchy = vec![0, 2, 1];
        m.deform_order = m.hierarchy.clone();
        m.bodies[0].position.z = -0.34;
        m.bodies.push(Body { bone: Some(2), position: at, size: Vec3::splat(0.5), ..Default::default() });
        for x in [-0.08, 0., 0.08] {
            m.vertices.push(crate::model::Vertex {
                pos: at + Vec3::new(x, 0., -0.19),
                bones: [1, 2, 0, 0],
                weights: [0.5, 0.5, 0., 0.],
                ..Default::default()
            });
        }
        // A far vertex with the same weights does not belong to the joint.
        m.vertices.push(crate::model::Vertex {
            pos: at + Vec3::Y * 4.,
            bones: [1, 2, 0, 0],
            weights: [0.5, 0.5, 0., 0.],
            ..Default::default()
        });
        m.root_sections = m.compute_root_sections();
        let mut ignored = blend.clone();
        ignored.model.bodies[1].mask = 0;
        // The central cross section fits the capsule. Only a vertex
        // near its round end reaches the wall. Respect the two weights,
        // preserve frame zero and honour the model's collision mask.
        let mut rim = blend.clone();
        let m = &mut rim.model;
        m.vertices.truncate(3);
        for (i, v) in m.vertices.iter_mut().enumerate() {
            v.pos = at + Vec3::X * ((i as f32 - 1.) * 0.02);
        }
        let edge = Vec3::new(0., -0.45, -0.26);
        m.vertices.push(crate::model::Vertex {
            pos: at + edge, bones: [1, 2, 0, 0],
            weights: [0.75, 0.25, 0., 0.],
            ..Default::default()
        });
        m.root_sections = m.compute_root_sections();
        let mut skipped_rim = rim.clone();
        skipped_rim.model.bodies[1].mask = 0;
        let mut oblique = sphere.clone();
        oblique.model.bodies[0].position.x = 0.04;
        let mut grazing = sphere.clone();
        grazing.model.bodies[0].position.x = 0.199;
        // Long edges cross obliquely. Only their cross product separates
        // the two boxes. The capsule touches the same edge inside its axis.
        let normal = Vec3::new(1., -1., 1.).normalize();
        let skew = |shape| {
            let mut rig = actor.clone();
            rig.motion.bones.clear();
            let side = &mut rig.model.bodies[0];
            side.position = at - normal * 0.2;
            side.size = Vec3::new(1., 0.1, 0.1);
            side.rotation = Vec3::Z * std::f32::consts::FRAC_PI_4;
            let moving = &mut rig.model.bodies[1];
            moving.shape = shape;
            moving.size = if shape == 1 { Vec3::new(0.1, 1., 0.1) } else { Vec3::new(0.1, 2., 0.) };
            moving.rotation = Vec3::X * std::f32::consts::FRAC_PI_4;
            rig
        };
        let cross_contacts = [skew(1), skew(2)];
        scene.actors.extend([actor, excluded, corner, sphere, capsule, blend, ignored, oblique, grazing]);
        let cross_index = scene.actors.len();
        scene.actors.extend(cross_contacts);
        let rim_index = scene.actors.len();
        scene.actors.extend([rim, skipped_rim]);
        let scene = crate::ui::dynamics_panel::freeze_task::animation(&scene);
        let renderer = reference_renderer()?;
        let kernel = Kernel::build(&renderer.device)?;
        for (hz, modern) in [(30,false), (30,true), (60,false), (120,true)] {
            let o = physics::Options {hz, modern, acceleration: 0., floor: false, ..Default::default()};
            let mut gpu = GpuBaker {kernel:Some(kernel.clone()), ..renderer.gpu_baker()}
                .freeze(&scene, 0, 1, &o, |_|true)?;
            let initial = gpu.rigs(&scene, 0., 0, &o, false, true);
            assert!(initial[5][1].p.distance(at) < 1e-4);
            let sample = |rig: &[Joint]| {
                (rig[1].p + rig[1].q * edge) * 0.75 + (rig[2].p + rig[2].q * edge) * 0.25
            };
            assert!(sample(&initial[rim_index]).distance(at + edge) < 1e-4);
            let rigs = gpu.rigs(&scene, 1., 0, &o, false, true);
            assert!(sample(&rigs[rim_index]).z >= -0.22, "{hz} Hz, modern={modern}");
            assert!(sample(&rigs[rim_index+1]).distance(at + edge) < 1e-4);
            assert!((rigs[0][0].p.z-1.).abs() < 0.0001);
            assert!(rigs[1][1].p.distance(at) < 0.0001);
            for i in [0, 3, 4] {
                let strand = rigs[i][1];
                let gap = strand.p.z - 0.5 * (strand.q * Vec3::Y).z.abs() - rigs[i][0].p.z;
                assert!(gap >= 0.199, "{hz} Hz, modern={modern}, rig={i}, clearance={gap}");
            }
            let root = |rig: &[Joint]| {
                let local = Vec3::Z * -0.19;
                ((rig[1].p + rig[1].q * local) + (rig[2].p + rig[2].q * local)) * 0.5
            };
            let skin = root(&rigs[5]);
            assert!(skin.z >= -0.141, "{hz} Hz, modern={modern}, blended root={skin:?}");
            assert!((root(&rigs[6]).z + 0.19).abs() < 1e-4);
            if hz == 30 {
                // A deep off-centre hit transfers motion. A passing edge
                // must not carry the strand along an infinite plane.
                assert!(rigs[7][1].p.z > 1. && rigs[7][1].p.x < 0.);
                assert!(rigs[8][1].p.distance(at) < 1e-4);
            }
            if hz == 30 && !modern {
                // One translation-only tick. The support of each box along
                // the common normal is 0.1 * (sqrt(2) + 1) / sqrt(3).
                let edge = 0.1 * (2f32.sqrt() + 1.) / 3f32.sqrt();
                for (k, support) in [edge, 0.1].into_iter().enumerate() {
                    let expected = normal * (edge + support - 0.2);
                    let actual = rigs[cross_index + k][1].p - at;
                    assert!(actual.distance(expected) < 1e-4, "shape {k}: {actual:?} vs {expected:?}");
                }
            }
            let strand = rigs[2][1];
            for n in normals {
                let gap = (strand.p - at).dot(n) + 0.13 - 0.5 * (strand.q * Vec3::Y).dot(n).abs();
                assert!(gap >= 0.179, "{hz} Hz, modern={modern}, corner clearance={gap}");
            }
        }
        Ok(())
    }

    #[test]
    #[ignore = "Requires a compute device and M3WE_TEST_SCENE"]
    fn gpu_secondary_motion_reference() -> Result<()> {
        use std::path::PathBuf;
        let path = PathBuf::from(std::env::var_os("M3WE_TEST_SCENE").context("M3WE_TEST_SCENE")?);
        let (scene, settings) = crate::project::open(&path)?;
        let s = crate::ui::dynamics_panel::freeze_task::animation(&scene);
        let options = settings.job.physics.sanitized();
        let end = s.end.min(std::env::var("M3WE_TEST_FRAMES").ok()
            .and_then(|v| v.parse().ok()).unwrap_or(300));
        let renderer = reference_renderer()?;
        let start_time = std::time::Instant::now();
        // In the editor the simulation pipeline already exists when the
        // user asks to bake. Time the initial setup separately from the bake.
        let kernel = Kernel::build(&renderer.device)?;
        let run = || GpuBaker {kernel:Some(kernel.clone()),..renderer.gpu_baker()};
        run().freeze(&s, 0, 0, &options, |_| true)?;
        eprintln!("warmup={:.1}ms",start_time.elapsed().as_secs_f64()*1000.);
        let start_time = std::time::Instant::now();
        let mut gpu = run().freeze(&s, 0, end, &options, |_| true)?;
        let gpu_elapsed = start_time.elapsed();
        let mut cpu = physics::Cache::default();
        let start_time = std::time::Instant::now();
        cpu.freeze(&s, 0, end, 0, &options)?;
        eprintln!("freeze frames=0..={end} gpu={:.1}ms cpu={:.1}ms backend={:?}",
            gpu_elapsed.as_secs_f64()*1000.,start_time.elapsed().as_secs_f64()*1000.,renderer.backend);
        let mut collisions = std::collections::BTreeMap::new();
        let mut totals = std::collections::BTreeMap::new();
        let mut peaks = std::collections::BTreeMap::new();
        for frame in 1..=end {
            let a = cpu.rigs(&s, frame as f32, 0, &options, false, true);
            let b = gpu.rigs(&s, frame as f32, 0, &options, false, true);
            let base = scene::evaluate_frame(&s, || scene::walk(&s, frame as f32, |_, _, _| {}));
            for (i, actor) in s.actors.iter().enumerate() {
                if let Some(depth) = physics::rigid_gpu::hair_penetration(&actor.model, &b[i], &options) {
                    let (overlap, deep, peak, at) = collisions.entry(i).or_insert((0, 0, 0f32, 0));
                    *overlap += i32::from(depth > 0.001);
                    *deep += i32::from(depth > 0.1);
                    if depth > *peak {
                        *peak = depth;
                        *at = frame;
                    }
                }
                for body in actor.model.bodies.iter().filter(|def| dynamic(def)) {
                    let id = body.bone.unwrap();
                    let bone = &actor.model.bones[id];
                    let group = if bone.name.contains('髪') || bone.name.contains("テール") {
                        "hair"
                    } else if bone.name.contains("スカート") || bone.name.contains("ｽｶｰﾄ") {
                        "skirt"
                    } else { "other" };
                    let centre = |j: Joint| j.p + j.q * (body.position - bone.pos);
                    let truth = centre(a[i][id]);
                    let actual = centre(b[i][id]);
                    let start = centre(base[i][id]);
                    assert!(actual.is_finite() && b[i][id].q.is_normalized());
                    let stat = totals.entry((i, group)).or_insert([0f64; 5]);
                    stat[0] += 1.;
                    stat[1] += truth.distance_squared(actual) as f64;
                    stat[2] += truth.distance_squared(start) as f64;
                    stat[3] += actual.distance_squared(start) as f64;
                    let error = truth.distance(actual) as f64;
                    if stat[0] == 1. || error > stat[4] {
                        stat[4] = error;
                        peaks.insert((i, group), (frame, bone.name.as_str(), truth, actual));
                    }
                }
            }
        }
        for (i, (overlap, deep, peak, at)) in collisions {
            eprintln!("hair-contact actor={} frames={end} above_0.001={overlap} above_0.1={deep} maximum={peak:.7} frame={at}", i + 1);
        }
        assert!(!totals.is_empty());
        for ((actor, group), [n, delta, cpu, gpu, peak]) in totals {
            let (frame, bone, truth, actual) = peaks[&(actor, group)];
            eprintln!("motion actor={} {group} bodies={:.0} frames={end} rms={:.5} base_cpu={:.5} base_gpu={:.5} peak={peak:.5} frame={frame} bone={bone} cpu={truth:.3} gpu={actual:.3}",
                actor + 1, n / end as f64, (delta / n).sqrt(), (cpu / n).sqrt(), (gpu / n).sqrt());
        }
        Ok(())
    }

    #[test]
    #[ignore = "Requires a compute device"]
    fn gpu_mid_segment_contact_and_cancellation() -> Result<()> {
        // A small capsule crosses the link at 75% of its length. Neither
        // the midpoint nor the endpoint contacts the obstacle.
        let mut scene = scene::blank();
        let head = Vec3::Y * 10.;
        let model = Model {
            bones: vec![
                crate::model::Bone { name: "髪".into(), pos: head, ..Default::default() },
                crate::model::Bone { name: "体".into(), ..Default::default() },
            ],
            hierarchy: vec![0, 1], deform_order: vec![0, 1],
            bodies: vec![
                Body { mode: 1, bone: Some(0), size: Vec3::splat(0.1), mass: 1., mask: 1,
                    position: head - Vec3::Y, ..Default::default() },
                Body { mode: 0, bone: Some(1), shape: 2, size: Vec3::new(0.12, 0.8, 0.),
                    position: Vec3::new(0.07, 8.5, 0.), mask: 1,
                    rotation: Vec3::X * std::f32::consts::FRAC_PI_2, ..Default::default() },
            ], ..Default::default()
        };
        scene.actors.push(Actor { model, motion: Default::default(), accessory: vec![] });
        let options = physics::Options { acceleration: 0., ..Default::default() };
        let renderer = Renderer::new()?;
        let kernel = Kernel::build(&renderer.device)?;
        let run = || GpuBaker { kernel: Some(kernel.clone()), ..renderer.gpu_baker() };
        let mut cache = run().freeze(&scene, 0, 1, &options, |_| true)?;
        let pose = cache.rigs(&scene, 1., 0, &options, false, true)[0][0];
        let nearest = pose.p + pose.q * (Vec3::NEG_Y * 1.5);
        let distance = nearest.distance(Vec3::new(0.07, 8.5, 0.));
        eprintln!("contact distance: {distance:.5}, required: 0.17800");
        assert!(distance >= 0.177 && nearest.x < 0.);
        assert!(run().freeze(&scene, 9, 12, &options, |frame| frame < 6).is_err());
        assert_eq!(cache.frozen(), Some((0, 1)));
        Ok(())
    }
}
