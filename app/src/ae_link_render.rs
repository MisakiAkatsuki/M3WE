use super::*;
use crate::compositing::Stack;
#[cfg(feature = "mme-runtime")]
use crate::export::PixelLayout;
use crate::render::{Renderer, Shadows, link::Image};

pub(super) enum Frame {
    Host(Vec<u8>),
    Device(Image),
}
impl Frame {
    pub(super) fn host(self) -> Result<Vec<u8>> {
        match self {
            Self::Host(v) => Ok(v),
            _ => bail!("画像の転送先が違います"),
        }
    }
    pub(super) fn device(self) -> Result<Image> {
        match self {
            Self::Device(v) => Ok(v),
            _ => bail!("GPU の描画先が違います"),
        }
    }
}

impl Surface {
    #[cfg(feature="mme-runtime")]
    pub(in crate::export) fn fx_image(&mut self,s:&crate::motion::Scene,poses:&[scene::Pose],camera:&scene::Camera,time:f32,layout:PixelLayout)->Result<Image>{
        let gpu=self.renderer.as_mut().context("MME device")?;
        let clear=self.fx.as_ref().context("MME unavailable")?.opaque_clear(gpu,s,poses,camera,time)?;
        let previous=gpu.scene_clear.replace(clear);
        let input=self.linked(poses,camera,time,None,None,None);
        let slot=&mut self.renderer.as_mut().context("MME device")?.scene_clear;
        let frame=std::mem::replace(slot,previous).context("MME scene input")?;
        let input=input?.device()?;
        let mut view=*camera;
        view.aspect=self.width as f32/self.height as f32;
        let gpu=self.renderer.as_mut().context("MME device")?;
        let fx = self.fx.as_ref().context("MME unavailable")?;
        let background = match &mut self.backdrop {
            Some((plate,job)) if job.use_plate && fx.needs_plate() => {
                let size = [self.width as f32,self.height as f32];
                Some(plate.background(job,time,self.width,self.height,size)?)
            }
            _ => None,
        };
        fx.apply(gpu,&frame.overlays,s,poses,&view,time,input,background,layout)
    }

    // Mirror the final-output path, including scene plates and camera
    // transitions, while keeping the final color texture on the device.
    fn linked(
        &mut self,
        poses: &[scene::Pose],
        camera: &scene::Camera,
        time: f32,
        matte: Option<(usize, MatteMode)>,
        shadow: Option<ShadowPass>,
        map: Option<(u32, u8, f32, f32)>,
    ) -> Result<Frame> {
        let g = self.renderer.as_mut().context("GPU の描画先がありません")?;
        let size = (self.width, self.height);
        let gate = [size.0 as f32, size.1 as f32];
        let beauty = matte.is_none() && shadow.is_none() && map.is_none();
        g.post.frame = time;
        let graded = g.post.stack.active(time);
        if matte.is_none()
            && shadow.is_none()
            && let Some((plate, job)) = &mut self.backdrop
        {
            if job.style.screen_mode == 3 {
                plate.screen(job, time, g)?;
            }
            if graded && job.use_plate {
                g.composite_output(job, size, plate.preview_sources(job, time)?)?;
            }
        }
        let style = g.style;
        if self.clean && beauty {
            g.style.shadows = Shadows::Off;
            g.style.ground = false;
        }
        let result = g.link_output(
            poses,
            camera,
            size,
            self.scale,
            matte.map(|(i, m)| (i, m == MatteMode::Visible)),
            shadow.map(|p| (p.channel(), p.casters())),
            map,
        );
        g.style = style;
        let mut image = result?;
        if beauty
            && !graded
            && let Some((plate, job)) = &mut self.backdrop
            && job.use_plate
        {
            image = image.over(plate.background(job, time, size.0, size.1, gate)?)?;
        }
        Ok(Frame::Device(image))
    }
}

#[derive(PartialEq)]
struct Key {
    scene: u32,
    size: (u32, u32),
    scale: u32,
    transparent: bool,
    draft: bool,
    with_post: bool,
    #[cfg(feature="mme-runtime")]
    with_fx:bool,
    blank_gpu: bool,
}

pub(super) struct Slot {
    key: Key,
    surface: Box<Surface>,
    simulation: Cache,
    stamp: i64,
}

fn prepared<'a>(
    slots: &'a mut Vec<Slot>,
    d: &Document,
    id: u32,
    r: &Request,
    mut job: Job,
) -> Result<&'a mut Slot> {
    job.width = r.w;
    job.height = r.h;
    job.format = Format::Png;
    job.scale = match r.quality {
        1 => 1,
        2 => job.scale.max(2),
        _ => job.scale.max(1),
    };
    while job.scale > 1
        && !valid_output_size(
            u64::from(r.w) * job.scale as u64,
            u64::from(r.h) * job.scale as u64,
        )
    {
        job.scale /= 2;
    }
    if r.quality == 1 {
        job.style.dxr = Default::default();
        job.style.high_resolution_shadows = false;
        if job.style.shadows == Shadows::Dxr {
            job.style.shadows = Shadows::Scene;
        }
    }
    // The sequence canvas uses a plate for the already rendered scene pixels.
    // Transparency applies to the actual scene background, not that canvas.
    if r.alpha && !d.is_sequence() {
        job.use_plate = false;
        job.transparent = true;
    }
    if r.bypass || r.pass >= 2 {
        job.compositing = Default::default();
    }
    #[cfg(feature="mme-runtime")]
    if r.bypass || r.pass>=2 || r.adjustment!=0 || d.is_sequence(){
        job.fx_access=Default::default();
    }
    #[cfg(feature="mme-runtime")]
    let fx_enabled=job.scene_fx.is_some() && !matches!(job.fx_access,crate::mme_portable::output::Access::Off);
    #[cfg(not(feature="mme-runtime"))]
    let fx_enabled=false;
    let key = Key {
        scene: id,
        size: (r.w, r.h),
        scale: job.scale,
        transparent: r.alpha,
        draft: r.quality == 1,
        with_post: !job.compositing.is_empty(),
        #[cfg(feature="mme-runtime")]
        with_fx:fx_enabled,
        blank_gpu: r.gpu.is_some() && d.scene.actors.is_empty() && job.compositing.is_empty() && !fx_enabled,
    };
    job.compositing.validate(d.scene.actors.len())?;
    let slot = if let Some(n) = slots.iter().position(|s| s.key == key) {
        slots.remove(n)
    } else {
        // At most two cameras' source scenes and the optional composite canvas.
        if slots.len() >= 3 {
            slots.remove(0);
        }
        let parent = slots.iter().rev().find_map(|s| s.surface.renderer.as_ref());
        // An AE worker can pin its rendering API without changing the project's
        // lighting or the desktop app's GPU preference. DXR still requires DX12.
        let backend = match std::env::var("SM_LINK_BACKEND").as_deref() {
            Ok("dx12") => Some(wgpu::Backends::DX12),
            Ok("vulkan") => Some(wgpu::Backends::VULKAN),
            _ => None,
        };
        let mut surface = Box::new(Surface::new_reusing(&d.scene, &job, parent, backend)?);
        if key.blank_gpu {
            surface.renderer = Some(match parent {
                Some(parent) => parent.link_renderer()?,
                None => Renderer::create_with_api(
                    None,
                    crate::render::PreviewDevice::Automatic,
                    backend,
                )?,
            });
        }
        if d.is_sequence() {
            surface.assembly = None;
        }
        Slot {
            key,
            surface,
            simulation: d.cache.clone(),
            stamp: 0,
        }
    };
    slots.push(slot);
    let slot = slots.last_mut().unwrap();
    if let Some(gpu) = &mut slot.surface.renderer {
        gpu.post.stack = job.compositing;
        gpu.post.output_height = r.h as f32;
        gpu.post.alternate = None;
    }
    slot.surface.clean = r.pass == 1;
    Ok(slot)
}

fn draw(
    slots: &mut Vec<Slot>,
    d: &Document,
    id: u32,
    time: f32,
    fx: Option<&Arc<Stack>>,
    r: &Request,
) -> Result<Frame> {
    let s = &d.scene;
    let mut job = d.job(&Cmd::RenderJob);
    if let Some(fx) = fx {
        job.compositing = sequence_render::combine(&job.compositing, fx);
    }
    let slot = prepared(slots, d, id, r, job)?;
    let target = r.actor.saturating_sub(1);
    let missing =
        (matches!(r.pass, 2 | 3 | 5 | 7) || r.visibility == 1) && target >= s.actors.len();
    if missing || (s.actors.is_empty() && r.pass >= 2) || slot.key.blank_gpu {
        if r.gpu.is_none() {
            return Ok(Frame::Host(vec![0u8; r.w as usize * r.h as usize * 4]));
        }
        let surface = &mut slot.surface;
        let g = surface
            .renderer
            .as_ref()
            .context("GPU の描画先がありません")?;
        let mut image = g.link_fill((r.w, r.h), wgpu::Color::TRANSPARENT);
        if !missing
            && r.pass < 2
            && let Some((plate, job)) = &mut surface.backdrop
        {
            if job.use_plate {
                image = image.over(plate.background(
                    job,
                    time,
                    r.w,
                    r.h,
                    [r.w as f32, r.h as f32],
                )?)?;
            } else if !job.transparent {
                image = g.link_fill((r.w, r.h), wgpu::Color::WHITE);
            }
        }
        return Ok(Frame::Device(image));
    }
    let mut pose = slot
        .simulation
        .pose(s, time, d.version, &d.physics, false, true);
    let camera = r.camera(s, time, &pose)?;
    let output = &mut slot.surface;
    if r.camera == 0 && r.view.is_none() {
        output.prepare_shot(s, &pose, time);
        if let Some((other, _)) = output
            .renderer
            .as_mut()
            .and_then(|g| g.post.alternate.as_mut())
        {
            r.apply_lights(other);
        }
    }
    for (n, p) in pose.iter_mut().enumerate() {
        if (r.visibility == 1 && n != target)
            || (r.visibility == 2 && n == target)
            || r.hidden.contains(&(n + 1))
        {
            p.opacity = 0.;
            p.cast = false;
        }
    }
    if r.pass <= 3 {
        let matte = match r.pass {
            2 => Some((target, MatteMode::Isolated)),
            3 => Some((target, MatteMode::Visible)),
            _ => None,
        };
        #[cfg(feature="mme-runtime")]
        if matte.is_none() && output.fx.is_some(){
            if r.gpu.is_some(){
                return output.fx_image(s,&pose,&camera,time,PixelLayout::Premultiplied).map(Frame::Device)
            }
            return output.color(s,&pose,&camera,true,time).map(Frame::Host)
        }
        if r.gpu.is_some() {
            return output.linked(&pose, &camera, time, matte, None, None);
        }
        return output
            .render(&pose, &camera, matte, true, time)
            .map(Frame::Host);
    }
    if r.pass <= 8 {
        let ch = match r.pass {
            4 => ShadowPass::Ground,
            5 => ShadowPass::GroundBy(target),
            6 => ShadowPass::Models,
            7 => ShadowPass::Model(target),
            _ => ShadowPass::Stage,
        };
        if r.gpu.is_some() {
            return output.linked(&pose, &camera, time, None, Some(ch), None);
        }
        return output
            .shadow_masks(&pose, &camera, &[ch], true)?
            .take_shadow()
            .map(Frame::Host);
    }
    let layer = match r.pass {
        9 => RenderMap::Depth,
        10 => RenderMap::Normal,
        11 => RenderMap::WorldNormal,
        12 => RenderMap::ObjectId,
        13 => RenderMap::MaterialId,
        14 => RenderMap::Albedo,
        15 => RenderMap::Uv,
        16 => RenderMap::Position,
        17 => RenderMap::DepthExr,
        _ => bail!("出力の種類が不正です"),
    };
    // Map rendering consumes the same camera, projected geometry and surface state as beauty.
    let mut settings = d.output.maps.clone();
    if r.pass == 9 && (r.near != 0. || r.far != 0.) {
        settings.near = r.near;
        if r.far != 0. {
            settings.far = r.far;
        }
        settings.check()?;
    }
    if r.gpu.is_some() {
        return output.linked(
            &pose,
            &camera,
            time,
            None,
            None,
            Some((layer.group(), r.pass, settings.near, settings.far)),
        );
    }
    output.render(&pose, &camera, None, true, time)?;
    let data = map_output::MapCache::default().read(output, &pose, &settings, layer)?;
    Ok(Frame::Host(if r.pass == 17 {
        data.camera_depth()
    } else {
        data.preview()
    }))
}

impl Project {
    // An AE adjustment layer supplies the current pixels below it. Apply only
    // its own grade, so AE edits are visible and the sequence is never redrawn.
    pub(super) fn grade(&mut self, r: &Request, input: &[u8]) -> Result<Vec<u8>> {
        ensure!(
            valid_output_size(r.w.into(), r.h.into())
                && input.len() == r.w as usize * r.h as usize * 4
                && r.adjustment != 0
                && self.doc.is_sequence(),
            "調整レイヤーの入力が不正です"
        );
        let Some(job) = self.grade_job(r)? else {
            return Ok(input.to_vec());
        };
        let d = &self.doc;
        let slot = prepared(&mut self.surfaces, d, 0, r, job.clone())?;
        let image = image::RgbaImage::from_raw(r.w, r.h, input.to_vec())
            .context("調整レイヤーのサイズが不正です")?;
        let gpu = slot
            .surface
            .renderer
            .as_mut()
            .context("調整レイヤーを処理できません")?;
        slot.stamp = slot.stamp.wrapping_add(1);
        let time = (r.time * 30.).clamp(0., 1_000_000.) as f32;
        gpu.composite_output(
            &job,
            (r.w, r.h),
            [(Some(slot.stamp), Some(&image)), (None, None)],
        )?;
        slot.surface.render(
            &[],
            &scene::view_with_pose(&d.scene, time, &[]),
            None,
            true,
            time,
        )
    }

    fn grade_job(&self, r: &Request) -> Result<Option<Job>> {
        let d = &self.doc;
        let mut layer = d
            .output
            .compositing
            .layers
            .iter()
            .find(|l| l.id == r.adjustment && l.text.is_none())
            .context("元の調整レイヤーがありません")?
            .clone();
        if r.bypass || layer.effects.iter().all(|x| !x.enabled) {
            return Ok(None);
        }
        // Timing, visibility and opacity belong to the AE layer.
        layer.enabled = true;
        layer.start = 0;
        layer.end = 1_000_000;
        layer.fade_in = 0;
        layer.fade_out = 0;
        layer.join = None;
        layer.opacity.keys.clear();
        layer.opacity.value = 100.;
        let mut job = d.job(&Cmd::RenderJob);
        job.compositing = Arc::new(Stack {
            preset: None,
            layers: vec![layer],
        });
        sequence_render::configure(&mut job);
        Ok(Some(job))
    }

    // Reserve the input on the same lane as the subsequent render. CUDA
    // packs the AE layer into it before sending its generation back.
    pub(super) fn shared_grade(
        &mut self,
        r: &Request,
        target: exchange::Target,
    ) -> Result<Vec<u8>> {
        ensure!(
            r.adjustment != 0 && self.doc.is_sequence(),
            "調整レイヤーの指定が無効です"
        );
        let grade = self.grade_job(r)?;
        let mut job = grade
            .clone()
            .unwrap_or_else(|| self.doc.job(&Cmd::RenderJob));
        if grade.is_none() {
            job.compositing = Default::default();
        }
        sequence_render::configure(&mut job);
        let slot = prepared(&mut self.surfaces, &self.doc, 0, r, job.clone())?;
        let gpu = slot
            .surface
            .renderer
            .as_mut()
            .context("調整レイヤーの描画先がありません")?;
        let (device, queue) = gpu.link_io();
        if target.input == 0 {
            return self.exchange.reserve(target, device, queue, (r.w, r.h));
        }
        let texture = self.exchange.input(target, device, queue, (r.w, r.h))?;
        let input = gpu.link_image(texture);
        let image = if grade.is_some() {
            gpu.link_plate(&job, input)?;
            let time = (r.time * 30.).clamp(0., 1_000_000.) as f32;
            slot.surface
                .linked(
                    &[],
                    &scene::view_with_pose(&self.doc.scene, time, &[]),
                    time,
                    None,
                    None,
                    None,
                )?
                .device()?
        } else {
            input
        };
        self.exchange.publish(target, &image)
    }

    pub(super) fn image(&mut self, r: &Request) -> Result<Frame> {
        let id = if r.scene == 0 {
            self.default_id
        } else {
            r.scene
        };
        let d = self
            .doc
            .scene_slot(id)
            .context("シーンを選択してください")?;
        let time = (r.time * 30.).clamp(0., d.scene.end as f64) as f32;
        let Some(reel) = &d.output.reel else {
            let effects = if r.cut == 0 {
                None
            } else {
                self.doc
                    .book
                    .as_ref()
                    .and_then(|b| {
                        b.meta
                            .edit
                            .cuts
                            .iter()
                            .find(|c| c.id == r.cut && c.scene == id)
                    })
                    .map(|c| &c.effects)
            };
            return draw(&mut self.surfaces, d, id, time, effects, r);
        };
        let sample = assembly::locate(&reel.spans, time);
        let source = |slots: &mut Vec<Slot>, span: &assembly::Span| {
            let id = span.cut.scene;
            let scene = d.scene_slot(id).context("参照シーンがありません")?;
            draw(
                slots,
                scene,
                id,
                span.source_time(time),
                Some(&span.cut.effects),
                r,
            )
        };
        // There is no single metric surface across a dissolve. B consumers must
        // use each source separately. Never interpolate the bytes of two floats.
        if r.pass == 17 && sample.is_some_and(|(_, w)| w < 1.) {
            bail!("遷移中の実距離は元シーンごとに取得してください")
        }
        let mut pixels = if let Some((i, _)) = sample {
            source(&mut self.surfaces, &reel.spans[i])?
        } else {
            let a = if r.alpha || r.pass >= 2 { 0 } else { 255 };
            if r.gpu.is_some() {
                let mut job = d.job(&Cmd::RenderJob);
                sequence_render::configure(&mut job);
                let slot = prepared(&mut self.surfaces, d, 0, r, job)?;
                let g = slot
                    .surface
                    .renderer
                    .as_ref()
                    .context("シーケンスの描画先がありません")?;
                Frame::Device(g.link_fill(
                    (r.w, r.h),
                    if a == 0 {
                        wgpu::Color::TRANSPARENT
                    } else {
                        wgpu::Color::BLACK
                    },
                ))
            } else {
                Frame::Host([0, 0, 0, a].repeat(r.w as usize * r.h as usize))
            }
        };
        if let Some((i, weight)) = sample
            && i > 0
            && weight < 1.
        {
            match &mut pixels {
                Frame::Host(v) => {
                    let prior = source(&mut self.surfaces, &reel.spans[i - 1])?.host()?;
                    let w = (weight * 256.).round() as u16;
                    for (to, from) in v.iter_mut().zip(prior) {
                        *to = ((u16::from(*to) * w + u16::from(from) * (256 - w) + 128) >> 8) as u8;
                    }
                }
                Frame::Device(image) => {
                    let current = if reel.spans[i - 1].cut.scene == reel.spans[i].cut.scene {
                        image.snapshot()
                    } else {
                        image.clone()
                    };
                    let prior = source(&mut self.surfaces, &reel.spans[i - 1])?.device()?;
                    *image = current.dissolve(&prior, weight)?;
                }
            }
        }
        if r.pass <= 1 && !r.bypass && d.output.compositing.active(time) {
            let mut job = d.job(&Cmd::RenderJob);
            sequence_render::configure(&mut job);
            let slot = prepared(&mut self.surfaces, d, 0, r, job.clone())?;
            slot.stamp = slot.stamp.wrapping_add(1);
            let gpu = slot
                .surface
                .renderer
                .as_mut()
                .context("シーケンスを合成できません")?;
            let camera = scene::view_with_pose(&d.scene, time, &[]);
            let pixels = match pixels {
                Frame::Device(image) => {
                    gpu.link_plate(&job, image)?;
                    return slot.surface.linked(&[], &camera, time, None, None, None);
                }
                Frame::Host(v) => v,
            };
            let image = image::RgbaImage::from_raw(r.w, r.h, pixels)
                .context("シーケンスの画像サイズが不正です")?;
            gpu.composite_output(
                &job,
                (r.w, r.h),
                [(Some(slot.stamp), Some(&image)), (None, None)],
            )?;
            return slot
                .surface
                .render(&[], &camera, None, true, time)
                .map(Frame::Host);
        }
        Ok(pixels)
    }
}
