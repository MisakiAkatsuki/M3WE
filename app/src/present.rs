//! Display-only GPU path. A swap chain belongs to a window, not to a model
//! or a project tab. No web page ever receives a preview image.
use super::*;
use serde::Deserialize;
use std::time::Instant;

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all="camelCase")]
pub(crate) struct Rect {
    pub x: u32, pub y: u32, pub w: u32, pub h: u32,
    pub client_w: u32, pub client_h: u32,
    #[serde(default)]
    pub light: bool,
    #[serde(default)]
    pub monitor: Option<[u32;4]>,
}
impl Rect {
    pub(crate) fn valid(self) -> bool {
        self.w >= 2 && self.h >= 2 && self.x.saturating_add(self.w) <= self.client_w
            && self.y.saturating_add(self.h) <= self.client_h
            && self.client_w <= 16384 && self.client_h <= 16384
            && self.monitor.is_none_or(|[x,y,w,h]| w>=2 && h>=2 && x>=self.x && y>=self.y
                && x.saturating_add(w)<=self.x+self.w && y.saturating_add(h)<=self.y+self.h)
    }
}

// Pace a DX12 window on the output carrying it, rather than filling
// DXGI's FIFO and waiting for a free buffer. Mailbox never requests
// tearing. Other adapters and simultaneous outputs keep their own FIFO.
#[cfg(windows)]
#[derive(Default)]
struct Refresh {
    hwnd:isize,
    screen:isize,
    output:Option<windows::Win32::Graphics::Dxgi::IDXGIOutput>,
    last:Option<Instant>,
    streaming:bool,
}

#[cfg(windows)]
impl Refresh {
    fn select(&mut self,gpu:&Renderer)->bool {
        use windows::Win32::{Foundation::HWND,Graphics::Gdi::{MonitorFromWindow,MONITOR_DEFAULTTONULL}};
        if self.hwnd==0 || gpu.backend!=gpu::Backend::Dx12 {return false;}
        // The surface retains the window. HMONITOR is borrowed and never freed here.
        let screen=unsafe{MonitorFromWindow(HWND(self.hwnd as *mut _),MONITOR_DEFAULTTONULL)};
        if self.screen!=screen.0 as isize {
            self.screen=screen.0 as isize;
            self.output=None;
            self.last=None;
            self.streaming=false;
            if self.screen!=0 && let Some(adapter)=&gpu.memory_adapter {
                for index in 0.. {
                    let Ok(output)=(unsafe{adapter.EnumOutputs(index)}) else {break;};
                    if let Ok(desc)=unsafe{output.GetDesc()} && desc.AttachedToDesktop.as_bool() && desc.Monitor==screen {
                        self.output=Some(output);
                        break;
                    }
                }
            }
        }
        self.output.is_some()
    }

    fn pace(&mut self, streaming:bool){
        // Scrubbing, pausing and the first pose after pressing Play are
        // already event-driven. Only pace subsequent playback frames.
        let previous=std::mem::replace(&mut self.streaming,streaming);
        if !streaming || !previous {self.last=None;return;}
        let Some(output)=&self.output else{return};
        // A removed/remote output can fail or report success immediately.
        // On the next draw use FIFO in either case, never a free-running loop.
        let waited=unsafe{output.WaitForVBlank()}.is_ok();
        let now=Instant::now();
        if !waited || self.last.is_some_and(|t|now.duration_since(t).as_micros()<500) {
            self.output=None;
        }
        self.last=Some(now);
    }
}

// Interpret the encoded viewport pixels only at final presentation.
#[derive(Clone, Copy, Debug, Default, Deserialize, serde::Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
#[repr(u32)]
pub(crate) enum DisplayColor {
    #[default]
    Srgb = 0,
    DisplayP3 = 1,
    Rec709 = 2,
}

pub(crate) struct Display {
    #[cfg(target_os = "macos")]
    window:tauri::WebviewWindow,
    #[cfg(target_os = "macos")]
    color:Option<DisplayColor>,
    #[cfg(windows)]
    refresh:Refresh,
    surface: gpu::Surface<'static>,
    config: gpu::SurfaceConfiguration,
    pipeline: gpu::RenderPipeline,
    bindings: gpu::BindGroupLayout,
    sampler: gpu::Sampler,
    frame: gpu::Buffer,
    monitor_frame:gpu::Buffer,
    #[cfg(all(feature="mme-runtime",any(windows,target_os="macos")))]
    fx_input:Option<(gpu::RenderPipeline,gpu::Buffer,gpu::Buffer,gpu::TextureFormat,gpu::Buffer)>,
    images:[Option<Backdrop>;2],
    reference:[Option<Backdrop>;2],
    blank: Option<gpu::TextureView>,
    pub(crate) frames: u64,
    pub(crate) latest_submit: Option<Instant>,
    // Benchmark only. No fence, readback or per-frame I/O in this path.
    pub(crate) pacing: Option<(Instant,[f64;6])>,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct SurfaceInfo {
    background: [f32; 4],
    flags: [u32; 4],
    color: [u32; 4],
    eye:[f32;4],
    right:[f32;4],
    up:[f32;4],
    forward:[f32;4],
    primary:[f32;4],
    still:[f32;4],
    plate:[f32;4],
    gate:[f32;4],
}

#[derive(Clone)]
pub(super) struct Backdrop {
    texture:gpu::Texture,
    pub(super) view:gpu::TextureView,
    key:(usize,Option<i64>),
}
impl Backdrop {
    pub(super) fn linked(texture: gpu::Texture) -> Self {
        let view = texture.create_view(&Default::default());
        Self { texture, view, key: (0, None) }
    }
}
pub(super) fn upload(slots:&mut [Option<Backdrop>;2],device:&gpu::Device,queue:&gpu::Queue,images:[(Option<i64>,Option<&image::RgbaImage>);2])->Result<()>{
        for (slot,(stamp,image)) in slots.iter_mut().zip(images){
            let Some(image)=image else{*slot=None;continue};
            let key=(image.as_ptr() as usize,stamp);
            let (width,height)=image.dimensions();
            ensure!(width.max(height)<=device.limits().max_texture_dimension_2d,"背景がGPUのサイズ上限を超えています");
            let size=gpu::Extent3d{width,height,depth_or_array_layers:1};
            if slot.as_ref().is_none_or(|p|p.texture.size()!=size || p.key.0 == 0){
                let texture=device.create_texture(&gpu::TextureDescriptor{
                    label:Some("Stage background"),size,mip_level_count:1,sample_count:1,
                    dimension:gpu::TextureDimension::D2,format:gpu::TextureFormat::Bgra8Unorm,
                    usage:gpu::TextureUsages::COPY_DST|gpu::TextureUsages::TEXTURE_BINDING,view_formats:&[]
                });
                let view=texture.create_view(&Default::default());
                *slot=Some(Backdrop{texture,view,key:(0,None)});
            }
            let item=slot.as_mut().unwrap();
            if item.key!=key{
                queue.write_texture(item.texture.as_image_copy(),image.as_raw(),
                    gpu::TexelCopyBufferLayout{offset:0,bytes_per_row:Some(width*4),rows_per_image:None},size);
                item.key=key;
            }
        }
        Ok(())
    }
pub(super) fn placement(layers:&[Option<Backdrop>;2],job:&crate::export::Job,size:(u32,u32),gate:[f32;2])->[[f32;4];3]{
    let mut info=SurfaceInfo::zeroed();
    info.gate[..2].copy_from_slice(&gate);
    info.plate[2]=job.still_on_top as u8 as f32;
    for (i,slot) in layers.iter().enumerate(){
        if let Some(item)=slot{info.place(i,&item.texture,job,size);}
    }
    [info.primary,info.still,info.plate]
}
pub(crate) fn fit_preview(w: u32, h: u32, limit: u32) -> (u32, u32) {
    let side = w.max(h);
    if limit < 720 || side <= limit { return (w, h); }
    let scale = |v: u32| ((v as u64 * limit as u64 + side as u64 / 2) / side as u64).max(1) as u32;
    (scale(w), scale(h))
}

#[test]
fn preview_limits_preserve_aspect_and_never_upscale() {
    assert_eq!(fit_preview(3840, 2160, 1440), (1440, 810));
    assert_eq!(fit_preview(2160, 3840, 960), (540, 960));
    assert_eq!(fit_preview(640, 360, 960), (640, 360));
    assert_eq!(fit_preview(3840, 2160, 0), (3840, 2160));
    assert_eq!(fit_preview(16384, 1, 960), (960, 1));
}

pub(crate) struct View<'a>{
    #[cfg(all(feature="mme-runtime",any(windows,target_os="macos")))]
    pub fx:Option<(&'a crate::mme_portable::Live, &'a crate::motion::Scene, f32, Camera)>,
    pub color:DisplayColor,
    pub preview_hz:u32,
    #[cfg(windows)]
    pub playing:bool,
    pub job:&'a crate::export::Job,
    /// Only the final work surface may sample this. The camera monitor and
    /// the compositor always use `job` and the scene's own textures.
    pub work_plate:Option<&'a crate::export::Job>,
    pub gate:[f32;2],
    pub grid:bool,
    pub mask:bool,
    pub monitor:Option<Camera>,
    pub preview_cap:u32,
    pub hidden:&'a [usize],
    pub fade:Option<(usize,f32)>,
}

impl SurfaceInfo {
    fn new(camera:&Camera,view:&View<'_>,r:Rect,size:(u32,u32),monitor:bool,fix:bool,srgb:bool)->Self{
        let (w,h)=(size.0 as f32,size.1 as f32);
        let grid=view.grid&&!monitor;
        let rads=-camera.rotation;
        let rot=Quat::from_euler(EulerRot::YXZ,rads.y,rads.x,rads.z);
        let forward=rot*Vec3::Z;
        let eye=camera.target+forward*camera.distance;
        let len=camera.half_height_ratio(w/h)*
            if camera.perspective{1.}else{camera.distance.abs().max(0.1)};
        let job=if monitor{view.job}else{view.work_plate.unwrap_or(view.job)};
        let bg=if job.use_plate{let [a,b,c]=job.background.map(|v|v as f32/255.);[a,b,c,1.]}
            else if r.light{[0.84,0.85,0.86,1.]}else{[0.175,0.182,0.191,1.]};
        let [gw,gh]=if monitor{[w,h]}else{view.gate};
        let mut params=Self {
            background:bg,flags:[srgb as u32,fix as u32,grid as u32,r.light as u32],
            // ColorSync handles the entire Metal layer, including both
            // monitors. Converting the same signal twice would shift colors.
            color:[if cfg!(target_os="macos"){0}else{view.color as u32},0,0,0],
            eye:eye.extend(camera.perspective as u8 as f32).to_array(),
            right:(rot*Vec3::X*(len*w/h)).extend(0.).to_array(),
            up:(rot*Vec3::Y*len).extend(0.).to_array(),forward:forward.extend(0.).to_array(),
            gate:[gw/w,gh/h,view.mask as u8 as f32,monitor as u8 as f32],
            ..Self::zeroed()
        };
        params.plate[2]=job.still_on_top as u8 as f32;
        params
    }
    fn place(&mut self,i:usize,tex:&gpu::Texture,job:&crate::export::Job,size:(u32,u32)){
        let (x,y,scale,cover,flip,opacity)=if i==0{(job.plate_x,job.plate_y,job.plate_scale,job.plate_cover,job.plate_flip,job.plate_opacity)}
            else if let Some(p)=&job.still_plate{(p.x,p.y,p.scale,p.cover,p.flip,p.opacity)}else{return};
        let (w,h)=(size.0 as f32,size.1 as f32);
        let (gw,gh)=(self.gate[0]*w,self.gate[1]*h);
        let (sw,sh)=(tex.width() as f32,tex.height() as f32);
        let ratio=if cover{(gw/sw).max(gh/sh)}else{(gw/sw).min(gh/sh)}*scale.clamp(0.01,100.);
        let base=|i:usize,fallback:u32|if job.plate_base[i]>0{job.plate_base[i] as f32}else{fallback.max(1) as f32};
        let loc=[0.5+x as f32*self.gate[0]/base(0,job.width),0.5+y as f32*self.gate[1]/base(1,job.height),
                 w/(sw*ratio)*if flip{-1.}else{1.},h/(sh*ratio)];
        if i==0{self.primary=loc;}else{self.still=loc;}
        self.plate[i]=opacity.clamp(0.,1.);
    }
}
impl Renderer {
    /// Drain submitted presentation work once before binding a new device to
    /// the same native windows. No wait is added to normal frame submission.
    pub(crate) fn finish_presenting(&self) {
        let _ = self.device.poll(gpu::Maintain::Wait);
    }
}

impl Display {
    pub(crate) fn open(window: tauri::WebviewWindow, gpu: &Renderer, r: Rect) -> Result<Self> {
        Self::prepare(window,gpu,r)()
    }

    pub(crate) fn prepare(window:tauri::WebviewWindow, gpu:&Renderer, r:Rect)
        -> impl FnOnce()->Result<Self> + Send + 'static + use<> {
        let (instance,adapter,device)=(gpu.instance.clone(),gpu.adapter.clone(),gpu.device.clone());
        move || Self::open_surface(window,&instance,&adapter,&device,r)
    }

    fn open_surface(window:tauri::WebviewWindow, instance:&gpu::Instance, adapter:&gpu::Adapter,
                    device:&gpu::Device, r:Rect)->Result<Self>{
        ensure!(r.valid(), "プレビューの大きさを確認してください");
        crate::desktop::startup::mark("surface-start");
        #[cfg(windows)]
        let hwnd=match raw_window_handle::HasWindowHandle::window_handle(&window).map(|h|h.as_raw()){
            Ok(raw_window_handle::RawWindowHandle::Win32(h))=>h.hwnd.get(),
            _=>0,
        };
        #[cfg(windows)]
        let surface=instance.create_surface(window)?;
        #[cfg(target_os = "macos")]
        let surface = {
            // AppKit owns the view hierarchy. Only create the native layer and
            // surface there. Pipeline compilation and drawing stay off the UI thread.
            let (tx, rx) = mpsc::sync_channel(1);
            let host = window.clone();
            let instance = instance.clone();
            window.run_on_main_thread(move || {
                let open = || -> Result<gpu::Surface<'static>> {
                    unsafe extern "C" {
                        fn m3we_stage_layer(window: *mut std::ffi::c_void) -> *mut std::ffi::c_void;
                    }
                    // SAFETY: the view owns the CAMetalLayer; wgpu retains it
                    // synchronously before handing the surface back to the editor.
                    let layer = unsafe { m3we_stage_layer(host.ns_window()?) };
                    ensure!(!layer.is_null(), "Metal の描画先を準備できません");
                    Ok(unsafe {
                        instance.create_surface_unsafe(gpu::SurfaceTargetUnsafe::CoreAnimationLayer(layer))?
                    })
                };
                let _ = tx.send(open());
            })?;
            rx.recv_timeout(std::time::Duration::from_secs(15)).context("描画先の準備が中断しました")??
        };
        crate::desktop::startup::mark("surface-created");
        // get_default_config also performs a full capabilities query. Pick
        // the same fallback format in one pass over the driver's answer.
        let caps = surface.get_capabilities(adapter);
        let format = caps.formats.iter().copied().find(|fmt| !fmt.is_srgb())
            .or_else(||caps.formats.first().copied())
            .context("このGPUではウィンドウに直接描画できません")?;
        #[cfg(windows)]
        let refresh=if caps.present_modes.contains(&gpu::PresentMode::Mailbox) {
            Refresh{hwnd,..Default::default()}
        }else{Refresh::default()};
        let config = gpu::SurfaceConfiguration {
            format, usage:gpu::TextureUsages::RENDER_ATTACHMENT,
            width:r.client_w, height:r.client_h,
            present_mode:gpu::PresentMode::AutoVsync, desired_maximum_frame_latency:2,
            alpha_mode:gpu::CompositeAlphaMode::Auto, view_formats:vec![],
        };
        crate::desktop::startup::mark("surface-format");
        let lim = device.limits().max_texture_dimension_2d;
        ensure!(r.client_w.max(r.client_h) <= lim, "GPUの表示サイズ上限を超えています");
        surface.configure(device, &config);
        crate::desktop::startup::mark("surface-configured");
        let shader = device.create_shader_module(gpu::ShaderModuleDescriptor {
            label:Some("Viewport composition"), source:gpu::ShaderSource::Wgsl(include_str!("present.wgsl").into())
        });
        let pipeline = device.create_render_pipeline(&gpu::RenderPipelineDescriptor {
            label:Some("Viewport composite"), layout:None,
            vertex:gpu::VertexState {module:&shader,entry_point:Some("vs"),buffers:&[],compilation_options:Default::default()},
            fragment:Some(gpu::FragmentState {module:&shader,entry_point:Some("fs"),
                targets:&[Some(gpu::ColorTargetState {format:config.format, blend:None, write_mask:gpu::ColorWrites::ALL})],
                compilation_options:Default::default()}),
            primitive:Default::default(),depth_stencil:None,multisample:Default::default(),multiview:None,cache:None
        });
        let bindings = pipeline.get_bind_group_layout(0);
        let sampler = device.create_sampler(&gpu::SamplerDescriptor {
            label:Some("Viewport samples"), min_filter:gpu::FilterMode::Linear,mag_filter:gpu::FilterMode::Linear,
            ..Default::default()
        });
        let frame = device.create_buffer(&gpu::BufferDescriptor {
            label:Some("Viewport options"),size:size_of::<SurfaceInfo>() as u64, mapped_at_creation:false,
            usage:gpu::BufferUsages::UNIFORM | gpu::BufferUsages::COPY_DST,
        });
        let monitor_frame=device.create_buffer(&gpu::BufferDescriptor{
            label:Some("Monitor options"),size:size_of::<SurfaceInfo>() as u64,mapped_at_creation:false,
            usage:gpu::BufferUsages::UNIFORM|gpu::BufferUsages::COPY_DST,
        });
        crate::desktop::startup::mark("surface-ready");
        Ok(Self {
            #[cfg(windows)]
            refresh,
            #[cfg(target_os="macos")]
            window,
            #[cfg(target_os="macos")]
            color:None,
            surface,config,pipeline,bindings,sampler,frame,monitor_frame,blank:None,
            #[cfg(all(feature="mme-runtime",any(windows,target_os="macos")))]
            fx_input:None,
            images:[None,None],reference:[None,None],frames:0,latest_submit:None,pacing:None,
        })
    }

    pub(crate) fn presentation(&self)->gpu::PresentMode{self.config.present_mode}
    #[cfg(target_os="macos")]
    fn set_color(&mut self, color:DisplayColor) -> Result<()> {
        if self.color == Some(color) {return Ok(())}
        let (tx,rx)=mpsc::sync_channel(1);
        let host=self.window.clone();
        self.window.run_on_main_thread(move || {
            unsafe extern "C" {
                fn m3we_stage_color(window:*mut std::ffi::c_void, profile:u32) -> bool;
            }
            // SAFETY: AppKit owns the window and this runs on its main thread.
            let applied=host.ns_window().is_ok_and(|w| unsafe {m3we_stage_color(w,color as u32)});
            let _=tx.send(applied);
        })?;
        ensure!(rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap_or(false),
                "Metal のプレビューの色空間を変更できません");
        self.color=Some(color);
        Ok(())
    }

    fn acquire(&mut self, device:&gpu::Device, r:Rect,mode:gpu::PresentMode) -> Result<Option<gpu::SurfaceTexture>> {
        ensure!(r.valid(),"表示領域が無効です");
        if (r.client_w,r.client_h) != (self.config.width,self.config.height)||self.config.present_mode!=mode {
            self.config.present_mode=mode;
            ensure!(r.client_w.max(r.client_h) <= device.limits().max_texture_dimension_2d,"GPUの表示サイズ上限を超えています");
            self.config.width=r.client_w;
            self.config.height=r.client_h;
            self.surface.configure(device,&self.config);
        }
        match self.surface.get_current_texture(){
            Ok(t)=>Ok(Some(t)),
            Err(gpu::SurfaceError::Timeout)=>Ok(None),
            Err(gpu::SurfaceError::Lost|gpu::SurfaceError::Outdated)=>{
                self.surface.configure(device,&self.config);
                Ok(Some(self.surface.get_current_texture()?))
            }
            Err(e)=>Err(e.into())
        }
    }

    pub(crate) fn upload_images(&mut self,gpu:&Renderer,images:[(Option<i64>,Option<&image::RgbaImage>);2])->Result<()>{
        upload(&mut self.images,&gpu.device,&gpu.queue,images)
    }
    pub(crate) fn clear_reference(&mut self){self.reference=[None,None];}
    pub(crate) fn upload_reference(&mut self,gpu:&Renderer,images:[(Option<i64>,Option<&image::RgbaImage>);2])->Result<()>{
        upload(&mut self.reference,&gpu.device,&gpu.queue,images)
    }
    fn bind(&self,gpu:&Renderer,texture:&gpu::TextureView,mut params:SurfaceInfo,uniform:&gpu::Buffer,
        job:&crate::export::Job,size:(u32,u32),layers:&[Option<Backdrop>;2])->gpu::BindGroup{
        for (i,layer) in layers.iter().enumerate(){
            if let Some(layer)=layer{params.place(i,&layer.texture,job,size);}
        }
        gpu.queue.write_buffer(uniform,0,bytemuck::bytes_of(&params));
        let source=|i:usize|layers[i].as_ref().map(|img|&img.view).unwrap_or(texture);
        let layout=&self.bindings;
        #[cfg(all(feature="mme-runtime",any(windows,target_os="macos")))]
        let fx_layout=if params.color[1]==1 {self.fx_input.as_ref().map(|(p,..)|p.get_bind_group_layout(0))}else{None};
        #[cfg(all(feature="mme-runtime",any(windows,target_os="macos")))]
        let layout=fx_layout.as_ref().unwrap_or(layout);
        gpu.device.create_bind_group(&gpu::BindGroupDescriptor{
            layout,label:Some("Stage textures"),
            entries:&[
                gpu::BindGroupEntry{binding:0,resource:gpu::BindingResource::TextureView(texture)},
                gpu::BindGroupEntry{binding:1,resource:gpu::BindingResource::Sampler(&self.sampler)},
                gpu::BindGroupEntry{binding:2,resource:uniform.as_entire_binding()},
                gpu::BindGroupEntry{binding:3,resource:gpu::BindingResource::TextureView(source(0))},
                gpu::BindGroupEntry{binding:4,resource:gpu::BindingResource::TextureView(source(1))},
            ],
        })
    }

    #[cfg(all(feature="mme-runtime",any(windows,target_os="macos")))]
    fn prepare_fx_input(&mut self,device:&gpu::Device,format:gpu::TextureFormat) {
        if self.fx_input.as_ref().is_some_and(|state|state.3!=format){self.fx_input=None;}
        self.fx_input.get_or_insert_with(||{
            let shader=device.create_shader_module(gpu::ShaderModuleDescriptor{
                label:Some("FX viewport input"),source:gpu::ShaderSource::Wgsl(include_str!("present.wgsl").into())
            });
            let pipeline=device.create_render_pipeline(&gpu::RenderPipelineDescriptor{
                label:Some("Viewport to FX"),layout:None,
                vertex:gpu::VertexState{module:&shader,entry_point:Some("vs"),buffers:&[],compilation_options:Default::default()},
                fragment:Some(gpu::FragmentState{module:&shader,entry_point:Some("fs"),
                    targets:&[Some(format.into())],compilation_options:Default::default()}),
                primitive:Default::default(),depth_stencil:None,multisample:Default::default(),multiview:None,cache:None
            });
            let uniform=||device.create_buffer(&gpu::BufferDescriptor{
                label:Some("FX composite"),size:size_of::<SurfaceInfo>() as u64,mapped_at_creation:false,
                usage:gpu::BufferUsages::UNIFORM|gpu::BufferUsages::COPY_DST,
            });
            (pipeline,uniform(),uniform(),format,uniform())
        });
    }

    pub(crate) fn draw(&mut self, gpu:&mut Renderer, r:Rect, size:(u32,u32),
        poses:&mut [Pose], camera:&Camera, wire:WireView, options:View<'_>,
        external:Option<(&mut Display,Rect,(u32,u32))>) -> Result<bool> {
        let timed=gpu.timing.is_some();
        let stamp=||timed.then(Instant::now);
        let start=stamp();
        let sync=options.preview_hz==crate::edit::MONITOR_SYNC;
        let mode=if sync {gpu::PresentMode::Fifo}else{gpu::PresentMode::AutoVsync};
        #[cfg(windows)]
        let mode=if sync && external.is_none() && self.refresh.select(gpu) {gpu::PresentMode::Mailbox}else{mode};
        #[cfg(target_os="macos")]
        self.set_color(options.color)?;
        let Some(frame)=self.acquire(&gpu.device,r,mode)? else {return Ok(false)};
        let srgb=self.config.format.is_srgb();
        let second=if let Some((output,area,dims))=external{
            #[cfg(target_os="macos")]
            output.set_color(options.color)?;
            output.acquire(&gpu.device,area,mode)?.map(|swap|(output,area,dims,swap))
        }else{None};
        let scene_start=stamp();
        let feed=second.as_ref().map(|(_,area,size,_)|(*area,*size))
            .or_else(||r.monitor.map(|[x,y,w,h]|(Rect{x,y,w,h,..r},fit_preview(w,h,options.preview_cap))));
        let mut graph=graph::Graph::default();
        // The output monitor must see all visible actors, including those
        // temporarily hidden in the work view. Its pose buffers seed both passes.
        let feed_group=if let (Some((target,(w,h))),Some(lens))=(feed,options.monitor){
            std::mem::swap(&mut gpu.output,&mut gpu.monitor_output);
            let transparent=gpu.style.transparent;
            gpu.style.transparent=options.job.use_plate;
            gpu.post.set_view(options.job,&self.images,(w,h),[1.,1.],true);
            let result=gpu.submit_pass(poses,&lens,(w,h),1,true,WireView::default(),false,super::Destination::Preview,&mut graph);
            std::mem::swap(&mut gpu.output,&mut gpu.monitor_output);
            gpu.style.transparent=transparent;
            let submitted=result?;
            let output=second.as_ref().map(|s|&*s.0).unwrap_or(self);
            let params=SurfaceInfo::new(&lens,&options,target,(w,h),true,submitted.fix_alpha,output.config.format.is_srgb());
            let source=&gpu.monitor_output.as_ref().context("カメラ小窓を描画できません")?.target.resolved_view;
            Some((target,output.bind(gpu,source,params,&output.monitor_frame,options.job,(w,h),&self.images)))
        }else{
            gpu.release_monitor();
            None
        };
        if !options.hidden.is_empty()||options.fade.is_some(){graph.invalidate_visibility();}
        if let Some((i,alpha))=options.fade && let Some(pose)=poses.get_mut(i){
            pose.opacity*=alpha;
            if feed_group.is_some(){gpu.update_work_alpha(i,pose)?;}
        }
        for &i in options.hidden{poses[i].opacity=0.;}
        // The background, floor, plates, framing and masks are all drawn by
        // this compositor. Without geometry a full-size transparent scene
        // (including MSAA, depth and shadow buffers) would add no pixels.
        gpu.post.set_view(options.job,&self.images,size,[options.gate[0]/size.0 as f32,options.gate[1]/size.1 as f32],false);
        #[cfg(all(feature="mme-runtime",any(windows,target_os="macos")))]
        let mut overlays=Vec::new();
        let (source,fix_alpha)=if poses.is_empty() && gpu.meshes.is_empty()
            && gpu.style.transparent && feed_group.is_none() && !gpu.post.needs_view() {
            gpu.output=None;
            let clear=self.blank.get_or_insert_with(||{
                let t=texture(&gpu.device,"Empty viewport",
                    gpu::Extent3d{width:1,height:1,depth_or_array_layers:1},
                    COLOR,1,gpu::TextureUsages::TEXTURE_BINDING|gpu::TextureUsages::COPY_DST);
                gpu.queue.write_texture(t.as_image_copy(),&[0;4],
                    gpu::TexelCopyBufferLayout::default(),t.size());
                t.create_view(&Default::default())
            });
            (clear.clone(),false)
        }else{
            #[cfg(all(feature="mme-runtime",any(windows,target_os="macos")))]
            let clear=options.fx.map(|(fx,world,time,framed)|fx.opaque_clear(gpu,world,poses,&framed,time))
                .transpose()?.map(|input|gpu.scene_clear.replace(input));
            let pass=gpu.submit_pass(poses,camera,size,1,feed_group.is_none(),wire,false,super::Destination::Preview,&mut graph);
            #[cfg(all(feature="mme-runtime",any(windows,target_os="macos")))]
            if let Some(previous)=clear{
                overlays=std::mem::replace(&mut gpu.scene_clear,previous).context("MME scene input")?.overlays;
            }
            let pass=pass?;
            (gpu.output.as_ref().context("描画先がありません")?.target.resolved_view.clone(),pass.fix_alpha)
        };
        let params=SurfaceInfo::new(camera,&options,r,size,false,fix_alpha,srgb);
        #[cfg(all(feature="mme-runtime",any(windows,target_os="macos")))]
        let float_scene = options.fx.is_some() && gpu.fx_float_scene().is_some();
        #[cfg(all(feature="mme-runtime",any(windows,target_os="macos")))]
        if options.fx.is_some(){
            self.prepare_fx_input(&gpu.device,if float_scene {super::resolve::FLOAT_COLOR}else{COLOR});
        }
        let (job,layers)=match options.work_plate{
            Some(work)=>(work,&self.reference),
            None=>(options.job,&self.images),
        };
        let mut enc=gpu.device.create_command_encoder(&gpu::CommandEncoderDescriptor{label:Some("Composite")});
        #[cfg(all(feature="mme-runtime",any(windows,target_os="macos")))]
        let fx_group=if let Some((fx,world,time,framed))=options.fx {
            // Evaluate the FX in camera space. The surrounding work area
            // must not enter its sampling domain, even on a tall viewport.
            let mut input=params;
            input.color[1]=1;
            if !job.use_plate && let Some(rgba)=fx.scene_clear(world,poses,&framed,time) {
                input.background=[rgba[0],rgba[1],rgba[2],1.];
            }
            let (pipeline,buffer,output_buffer,_,plate_buffer)=self.fx_input.as_ref().context("FX input unavailable")?;
            // Material passes draw into the target themselves. It may be HDR
            // and must not be bound to the normal 8-bit viewport pipeline.
            let viewport=fx.source(float_scene)?;
            // Redrawing materials must not retain the previously rendered models.
            let plate=(job.use_plate && fx.needs_plate()).then(||fx.background(float_scene,None)).transpose()?;
            for (target,params_buffer,plate_only) in [(viewport,buffer,false),(plate,plate_buffer,true)] {
                let Some(view)=target else {continue};
                input.color[2]=u32::from(plate_only);
                let scene=if float_scene {gpu.fx_float_scene().unwrap_or(&source)}else{&source};
                let textures=self.bind(gpu,scene,input,params_buffer,job,size,layers);
                let mut pass=enc.begin_render_pass(&gpu::RenderPassDescriptor{
                    label:Some("FX input"),color_attachments:&[Some(gpu::RenderPassColorAttachment{
                        view, resolve_target:None,
                        ops:gpu::Operations{load:gpu::LoadOp::Clear(gpu::Color::BLACK),store:gpu::StoreOp::Store},
                    })],..Default::default()
                });
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0,&textures,&[]);
                pass.draw(0..3,0..1);
            }
            let processed=fx.encode(gpu,&overlays,&mut enc,viewport.filter(|_|float_scene),plate,false,world,poses,&framed,camera,size,time)?;
            let mut output=params;
            output.color[1]=2;
            Some(self.bind(gpu,&processed,output,output_buffer,job,size,layers))
        } else {None};
        let group=self.bind(gpu,&source,params,&self.frame,job,size,layers);
        let scene_done=stamp();
        let view=frame.texture.create_view(&Default::default());
        {
            let mut pass=enc.begin_render_pass(&gpu::RenderPassDescriptor {
                label:Some("Viewport"),color_attachments:&[Some(gpu::RenderPassColorAttachment{
                    view:&view,resolve_target:None,
                    ops:gpu::Operations{load:gpu::LoadOp::Clear(gpu::Color::BLACK),store:gpu::StoreOp::Store}
                })],depth_stencil_attachment:None,timestamp_writes:None,occlusion_query_set:None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_viewport(r.x as f32,r.y as f32,r.w as f32,r.h as f32,0.,1.);
            pass.set_bind_group(0,&group,&[]);
            pass.draw(0..3,0..1);
            #[cfg(all(feature="mme-runtime",any(windows,target_os="macos")))]
            if let Some(fx)=&fx_group {
                let w=(r.w as f32*params.gate[0]).clamp(0.001,r.w as f32);
                let h=(r.h as f32*params.gate[1]).clamp(0.001,r.h as f32);
                pass.set_viewport(r.x as f32+(r.w as f32-w)*0.5,r.y as f32+(r.h as f32-h)*0.5,w,h,0.,1.);
                pass.set_bind_group(0,fx,&[]);
                pass.draw(0..3,0..1);
            }
            if second.is_none() && let Some((Rect{x,y,w,h,..},group))=&feed_group{
                pass.set_viewport(*x as f32,*y as f32,*w as f32,*h as f32,0.,1.);
                pass.set_bind_group(0,group,&[]);
                pass.draw(0..3,0..1);
            }
        }
        if let Some((output,area,_,swap))=&second && let Some((_,group))=&feed_group{
            let view=swap.texture.create_view(&Default::default());
            let mut pass=enc.begin_render_pass(&gpu::RenderPassDescriptor{
                label:Some("Output monitor"),color_attachments:&[Some(gpu::RenderPassColorAttachment{
                    view:&view,resolve_target:None,
                    ops:gpu::Operations{load:gpu::LoadOp::Clear(gpu::Color::BLACK),store:gpu::StoreOp::Store}
                })],depth_stencil_attachment:None,timestamp_writes:None,occlusion_query_set:None,
            });
            pass.set_pipeline(&output.pipeline);
            pass.set_viewport(area.x as f32,area.y as f32,area.w as f32,area.h as f32,0.,1.);
            pass.set_bind_group(0,group,&[]);
            pass.draw(0..3,0..1);
        }
        let encoded=stamp();
        gpu.queue.submit([enc.finish()]);
        #[cfg(all(feature="mme-runtime",m3we_ui_check,any(windows,target_os="macos")))]
        if let Some((fx,_,time,_))=options.fx {fx.verify_live(time.round() as u32)?;}
        let submitted=stamp();
        #[cfg(windows)]
        self.refresh.pace(mode==gpu::PresentMode::Mailbox && options.playing);
        let synced=stamp();
        frame.present();
        if let Some((_,_,_,swap))=second{
            swap.present();
            gpu.graph_counts.composites+=1;
        }
        gpu.graph_counts.frames+=1;
        gpu.graph_counts.composites+=1;
        self.frames+=1;
        self.latest_submit=Some(Instant::now());
        self.pacing=start.and_then(|start|{
            let ms=|a:Instant,b:Instant|b.duration_since(a).as_secs_f64()*1e3;
            Some((start,[
                ms(start,scene_start?),ms(scene_start?,scene_done?),
                ms(scene_done?,encoded?),ms(encoded?,submitted?),
                ms(submitted?,synced?),ms(synced?,self.latest_submit?),
            ]))
        });
        Ok(true)
    }
}

#[cfg(test)]
#[test]
#[ignore = "requires a GPU adapter"]
fn proof_viewport_transfer_curves_and_gamut_on_sdr_surfaces() -> Result<()> {
    let renderer = Renderer::for_preview(LiveQuality::default())?;
    let device = &renderer.device;
    let module = device.create_shader_module(gpu::ShaderModuleDescriptor {
        label: Some("Check SDR presentation"),
        source: gpu::ShaderSource::Wgsl(concat!(include_str!("present.wgsl"), r#"
@group(0) @binding(5) var<storage, read_write> samples: array<vec4f>;
@compute @workgroup_size(1) fn proof() {
    let code = vec3f(0.75, 0.4, 0.25);
    for (var i = 0u; i < 3u; i++) {
        samples[i] = vec4f(displayColor(code, i, false), 1.);
        samples[3u + i] = vec4f(displayColor(code, i, true), 1.);
    }
    samples[6] = vec4f(displayColor(vec3f(0.02,0.05,0.08),2u,false),1.);
    samples[7] = vec4f(displayColor(vec3f(1.,0.,0.),1u,false),1.);
    samples[8] = vec4f(displayColor(vec3f(0.5),1u,false),1.);
}
"#).into()),
    });
    let pipeline = device.create_compute_pipeline(&gpu::ComputePipelineDescriptor {
        label: None, layout: None, module: &module, entry_point: Some("proof"),
        compilation_options: Default::default(), cache: None,
    });
    // Rows 0..2 are display codes. An sRGB render attachment needs the
    // corresponding linear values in rows 3..5 because it encodes on write.
    let expected: [[f32; 3]; 9] = [
        [0.75, 0.4, 0.25], [0.803731, 0.375717, 0.206501], [0.775741, 0.452873, 0.309739],
        [0.522522, 0.132868, 0.050876], [0.610170, 0.116481, 0.035167], [0.563522, 0.172984, 0.078154],
        [0.055453, 0.106802, 0.141804], [1., 0., 0.], [0.5; 3],
    ];
    let size = (expected.len() * size_of::<[f32; 4]>()) as u64;
    let buffer = |usage| device.create_buffer(&gpu::BufferDescriptor {
        label: None, size, usage, mapped_at_creation: false,
    });
    let output = buffer(gpu::BufferUsages::STORAGE | gpu::BufferUsages::COPY_SRC);
    let staging = buffer(gpu::BufferUsages::MAP_READ | gpu::BufferUsages::COPY_DST);
    let group = device.create_bind_group(&gpu::BindGroupDescriptor {
        label: None, layout: &pipeline.get_bind_group_layout(0),
        entries: &[gpu::BindGroupEntry { binding: 5, resource: output.as_entire_binding() }],
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(1, 1, 1);
    }
    encoder.copy_buffer_to_buffer(&output, 0, &staging, 0, size);
    let done = renderer.queue.submit([encoder.finish()]);
    let slice = staging.slice(..);
    let (tx, rx) = mpsc::channel();
    slice.map_async(gpu::MapMode::Read, move |result| { let _ = tx.send(result); });
    device.poll(gpu::Maintain::WaitForSubmissionIndex(done));
    rx.recv()??;
    let data = slice.get_mapped_range();
    for (rgb, got) in expected.iter().zip(bytemuck::cast_slice::<u8, [f32; 4]>(&data)) {
        for i in 0..3 {
            assert!((got[i] - rgb[i]).abs() < 0.0003, "expected {rgb:?}, got {got:?}");
        }
    }
    Ok(())
}
