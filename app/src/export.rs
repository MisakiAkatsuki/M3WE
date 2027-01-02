use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};

use crate::{motion::Scene, render::Renderer, scene};

#[cfg(feature="mme-runtime")]
#[path = "fx_probe.rs"]
pub(crate) mod fx_probe;
#[path = "shadow_layers.rs"]
mod shadow_layers;
pub use shadow_layers::{ShadowOutput, ShadowPass};
#[path = "export_space.rs"]
pub(crate) mod space;
#[path = "map_output.rs"]
mod map_output;
pub use map_output::{MapOutput,RenderMap};
#[path = "render_batch.rs"]
mod render_batch;

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    #[default]
    Png,
    #[serde(alias = "jpg")]
    Jpeg,
    Bmp,
    #[serde(alias = "tif")]
    Tiff,
    Tga,
    Exr,
    Avi,
    Mp4,
    Prores4444,
    Prores422Hq,
}
impl Format {
    pub fn ext(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Bmp => "bmp",
            Self::Tiff => "tif",
            Self::Tga => "tga",
            Self::Exr => "exr",
            Self::Avi => "avi",
            Self::Mp4 => "mp4",
            Self::Prores4444 | Self::Prores422Hq => "mov",
        }
    }
    pub fn movie(self) -> bool {
        matches!(self, Self::Avi | Self::Mp4) || self.prores()
    }
    pub fn prores(self) -> bool {
        matches!(self, Self::Prores4444 | Self::Prores422Hq)
    }
    pub fn alpha(self) -> bool {
        matches!(self, Self::Png | Self::Tiff | Self::Tga | Self::Exr | Self::Prores4444)
    }
}
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum MatteMode {
    #[default]
    None,
    Isolated,
    Visible,
}

/// File references and numeric controls only. Projects and recovery files
/// cannot grant permission to execute the shader.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SceneFx {
    // The primary layer stays flat for projects written by the single-effect editor.
    #[serde(flatten)]
    pub first: FxLayer,
    #[serde(default, skip_serializing_if="Vec::is_empty")]
    pub after: Vec<FxLayer>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FxLayer {
    pub file: String,
    pub root: String,
    pub material: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assignments: Vec<FxAssignment>,
    // The keys are names declared by CONTROLOBJECT. Values resolve only
    // against the open scene or stack, never as files to load from disk.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub controllers: std::collections::BTreeMap<String, String>,
    pub scale: f32,
    pub opacity: f32,
    pub params: String,
    // Older files and their per-project AE permission receipts include
    // this bit. Keep its serialized value but never dispatch on it.
    #[serde(default, rename = "native")]
    pub(crate) legacy_native: bool,
}

/// The scene owns these overrides. They never modify the effect or an EMD.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FxAssignment {
    pub target: String,
    pub object: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub subset: String,
    pub effect: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Job {
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub scene_fx: Option<std::sync::Arc<SceneFx>>,
    #[cfg(feature="mme-runtime")]
    #[serde(skip)]
    pub(crate) fx_access:crate::mme_portable::output::Access,
    #[cfg(feature="mme-runtime")]
    #[serde(skip)]
    pub(crate) fx_cancel:crate::mme_portable::Cancellation,
    /// Optional, read-only sequence snapshot for playback and render workers.
    #[serde(skip)]
    pub(crate) reel: Option<std::sync::Arc<crate::assembly::Reel>>,
    #[serde(skip)]
    pub(crate) omit_scene_audio: bool,
    #[serde(default,skip_serializing_if="crate::compositing::Stack::is_empty")]
    pub compositing: std::sync::Arc<crate::compositing::Stack>,
    pub width: u32,
    pub height: u32,
    pub start: u32,
    pub end: u32,
    pub fps: u32,
    pub scale: u32,
    pub sequence: bool,
    pub format: Format,
    pub ae: bool,
    pub ae_scene: bool,
    pub ae_data:AeOptions,
    // Snapshot for the running export only. The editable source lives in Settings.
    #[serde(skip)]
    pub(crate) ae_ranges: Vec<crate::project::WorkRange>,
    pub bitrate: u32,
    pub avi_limit: u32,
    pub mipmaps: bool,
    pub mattes: Vec<(usize, MatteMode)>,
    pub shadow_mattes: ShadowOutput,
    pub maps:MapOutput,
    pub surfaces: Vec<(usize, crate::render::SurfaceOptions)>,
    pub audio: Option<PathBuf>,
    pub offset: i32,
    pub transparent: bool,
    pub simulate_still: bool,
    pub use_plate: bool,
    pub style: crate::render::Style,
    /// Only a folder explicitly chosen by the user is a saved reference.
    pub shared_toon: Option<PathBuf>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub disable_auto_toon: bool,
    #[serde(skip)]
    pub(crate) detected_toon: Option<PathBuf>,
    pub plate: Option<PathBuf>,
    pub plate_visible: bool,
    pub still_plate: Option<PlateLayer>,
    pub still_on_top: bool,
    pub plate_offset: i32,
    pub plate_x: i32,
    pub plate_y: i32,
    pub plate_scale: f32,
    pub plate_cover: bool,
    pub plate_flip: bool,
    pub plate_opacity: f32,
    /// PMM position units are pixels of the source output, not the viewport.
    pub plate_base: [u32; 2],
    pub background: [u8; 3],
    pub physics: crate::physics::Options,
    #[serde(skip)]
    pub version: u64,
}
impl Default for Job {
    fn default() -> Self {
        Self {
            scene_fx: None,
            #[cfg(feature="mme-runtime")]
            fx_access: Default::default(),
            #[cfg(feature="mme-runtime")]
            fx_cancel: Default::default(),
            reel: None,
            omit_scene_audio: false,
            compositing: Default::default(),
            width: 0,
            height: 0,
            start: 0,
            end: 0,
            fps: 30,
            scale: 1,
            sequence: false,
            format: Format::Png,
            ae: false,
            ae_scene: true,
            ae_data:AeOptions::default(),
            ae_ranges: Vec::new(),
            bitrate: 0,
            avi_limit: 0,
            mipmaps: false,
            mattes: Vec::new(),
            shadow_mattes: ShadowOutput::default(),
            maps:MapOutput::default(),
            surfaces: Vec::new(),
            audio: None,
            offset: 0,
            transparent: false,
            simulate_still: false,
            use_plate: false,
            style: Default::default(),
            shared_toon: None,
            disable_auto_toon: false,
            detected_toon: None,
            plate: None,
            plate_visible: true,
            still_plate: None,
            still_on_top: false,
            plate_offset: 0,
            plate_x: 0,
            plate_y: 0,
            plate_scale: 1.,
            plate_cover: false,
            plate_flip: false,
            plate_opacity: 1.,
            plate_base: [0, 0],
            background: [255; 3],
            physics: Default::default(),
            version: 0,
        }
    }
}

#[path = "media_ae.rs"]
mod media_ae;
#[path = "ae_link.rs"]
pub(crate) mod ae_link;
pub use media_ae::Options as AeOptions;
#[cfg(windows)]
pub(crate) use media_mp4::mp4_components;
#[path = "media_audio.rs"]
mod media_audio;
#[path = "media_avi.rs"]
mod media_avi;
#[path = "media_dds.rs"]
mod media_dds;
#[path = "media_image.rs"]
mod media_image;
#[path = "media_sequence.rs"]
mod media_sequence;
#[cfg(windows)]
#[path = "media_aac.rs"]
mod media_aac;
#[cfg_attr(windows, path = "media_mp4.rs")]
#[cfg_attr(target_os = "macos", path = "macos/mp4.rs")]
mod media_mp4;
#[cfg(windows)]
#[path = "media_prores.rs"]
pub(crate) mod media_prores;
#[cfg(windows)]
use media_prores::ProRes;
#[cfg(target_os = "macos")]
use media_mp4::Mp4 as ProRes;
#[path = "media_plate.rs"]
mod media_plate;
#[path = "media_preview.rs"]
mod media_preview;
#[path = "media_progress.rs"]
pub(crate) mod progress;
#[path = "sequence_render.rs"]
pub(crate) mod sequence_render;
#[path = "export_poses.rs"]
mod export_poses;
pub(crate) use media_audio::{audio_extension, decode_audio};
pub(crate) use media_audio::{AudioEdit,decode_sequence};
pub(crate) use media_dds::{decode_rgba, read_rgba};
pub use media_plate::{Plate, PlateLayer};
pub use media_preview::{PreviewFrame, preview_file, preview_layer};

/// Both the output gate and the supersampled rendering surface must fit.
/// Check each side before multiplying, including for untrusted CLI input.
pub(crate) fn valid_output_size(width: u64, height: u64) -> bool {
    width.min(height) > 0 && width.max(height) <= 8192 && width * height <= 33_554_432
}

/// Output FPS and motion FPS deliberately differ. Both interval endpoints
/// refer to the source's 30 Hz time line.
impl Job {
    pub(crate) fn scene_sound(&self)->bool {
        self.audio.is_none()&&!self.omit_scene_audio&&self.reel.as_ref()
            .is_some_and(|r|r.sources.values().any(|s|s.job.audio.is_some()))
    }
    pub(crate) fn playback_audio(&self)->Option<&Path>{
        // Empty is an in-memory track identity only. It is never opened or saved.
        self.audio.as_deref().or_else(||self.scene_sound().then_some(Path::new("")))
    }
    /// Rendering and preview both sample the 30 fps scene on the same grid.
    /// The output index is zero-based, independent of the file number.
    pub fn at(&self, s: &Scene, index: u32) -> f32 {
        let at = self.start as f64 + index as f64 * 30. / self.fps.max(1) as f64;
        at.min(s.end as f64) as f32
    }
    pub fn nearest(&self, frame: u32) -> u32 {
        let index = (frame.saturating_sub(self.start) as u64 * self.fps as u64 + 15) / 30;
        index.min(u64::from(self.count().saturating_sub(1))) as u32
    }
    pub fn still(&self) -> bool {
        !self.sequence && !self.ae && !self.format.movie()
    }
    pub fn count(&self) -> u32 {
        if self.still() {
            return 1;
        }
        ((self.end.saturating_sub(self.start) as u64 + 1) * self.fps as u64)
            .div_ceil(30)
            .min(u32::MAX as u64) as u32
    }
    /// Cheap enough for panel redraws. Never open media or allocate textures
    /// here: audio metadata is read once the writer is actually requested.
    pub fn summary(&self, s: &Scene) -> String {
        let (w, h) = self.size(s);
        let frames = self.count();
        let mut label = if self.still() {
            format!("{} F  ·  {} × {}", self.start, w, h)
        } else {
            let seconds = frames as f64 / self.fps.max(1) as f64;
            let rounded =
                (u64::from(self.end.saturating_sub(self.start)) + 1) * u64::from(self.fps) % 30
                    != 0;
            let rounding = if rounded { "（切上げ）" } else { "" };
            format!("{frames} 枚{rounding}  ·  {seconds:.2} 秒")
        };
        let count = self
            .mattes
            .iter()
            .filter(|p| p.1 != MatteMode::None)
            .count() + self.shadow_mattes.layers(s).len();
        if count > 0 {
            label.push_str(&format!(
                "  ·  マット {} 枚",
                count as u64 * u64::from(frames)
            ));
        }
        if !self.maps.passes.is_empty(){
            label.push_str(&format!("  ·  マップ {} 枚",self.maps.passes.len() as u64*u64::from(frames)));
        }
        if u64::from(w) * u64::from(s.height) != u64::from(h) * u64::from(s.width) {
            label.push_str("  ·  縦横比が異なります")
        }
        label
    }
    pub fn size(&self, s: &Scene) -> (u32, u32) {
        (
            if self.width > 0 { self.width } else { s.width },
            if self.height > 0 {
                self.height
            } else {
                s.height
            },
        )
    }
    pub fn script_only(&self)->bool{self.ae && self.ae_data.script_only}
    pub fn uses_folder(&self, s: &Scene) -> bool {
        if self.script_only(){return false;}
        self.ae
            || self.sequence
            || (self.format == Format::Avi && self.count() > self.frames_per_part(s))
    }
    fn frames_per_part(&self, s: &Scene) -> u32 {
        if self.format != Format::Avi {
            return u32::MAX;
        }
        let packet = if self.scene_sound(){u64::from(48000u32.div_ceil(self.fps.max(1))*4)}else{self
            .audio
            .as_deref()
            .and_then(|path| media_audio::packet_size(path, self.fps).ok())
            .map_or(0, u64::from)};
        self.frames_for_packet(s, packet)
    }
    fn frames_for_packet(&self, s: &Scene, packet: u64) -> u32 {
        let (w, h) = self.size(s);
        let (overhead, bytes) = Self::avi_size(w, h, packet);
        let max = ((i32::MAX as u64 - overhead) / bytes.max(1)) as u32;
        if self.avi_limit == 0 {
            max
        } else {
            max.min(self.avi_limit)
        }
    }
    fn avi_size(w: u32, h: u32, packet: u64) -> (u64, u64) {
        let overhead = if packet > 0 { 334 } else { 232 };
        let bytes = (u64::from(w) * 3)
            .next_multiple_of(4)
            .saturating_mul(h as u64)
            .saturating_add(
                24 + if packet > 0 {
                    24 + packet + (packet & 1)
                } else {
                    0
                },
            );
        (overhead, bytes)
    }
    pub(crate) fn transparent_reel(&self) -> bool {
        self.reel.is_some() && self.format == Format::Prores4444 && self.transparent
    }
    pub fn check(&self, s: &Scene) -> Result<()> {
        if let Some(reel)=&self.reel{
            ensure!(!reel.spans.is_empty(),"シーケンスにシーンを配置してください");
            ensure!(!self.ae && self.maps.passes.is_empty() && self.mattes.is_empty() && self.shadow_mattes.layers(s).is_empty(),
                "After Effects用データ、マップ、マットは元のシーンから書き出してください");
        }
        ensure!(
            matches!(self.fps, 24 | 25 | 30 | 50 | 60),
            "出力速度は24・25・30・50・60 fpsを指定してください"
        );
        ensure!(
            matches!(self.scale, 1 | 2 | 4),
            "輪郭補正は 1・2・4 倍を指定してください"
        );
        let (w, h) = self.size(s);
        let (sw, sh) = (w as u64 * self.scale as u64, h as u64 * self.scale as u64);
        ensure!(
            valid_output_size(sw, sh),
            "補正後の描画サイズは各辺 1～8192 px、合計 33,554,432 画素以内です ({sw} × {sh})"
        );
        ensure!(
            self.start <= s.end && (self.still() || self.start <= self.end && self.end <= s.end),
            "開始・終了は 0〜{} F の範囲で指定してください",
            s.end
        );
        ensure!(
            self.offset.unsigned_abs() <= 1_000_000,
            "音声のオフセットは ±1,000,000 F 以内で指定してください"
        );
        ensure!(
            !self.format.movie() || !self.sequence,
            "動画と画像連番を同時に指定できません"
        );
        if self.ae {
            if self.ae_scene && let Some((actor,ref name))=self.ae_data.selected{
                ensure!(s.actors.get(actor).is_some_and(|a|a.accessory.is_empty()&&a.model.bones.iter().any(|b|&b.name==name)),"ヌルにするボーンを選び直してください");
            }
            ensure!(
                self.format == Format::Png,
                "AE 用出力は PNG 連番を指定してください"
            );
            ensure!(
                w.min(h) >= 4
                    && self.count() <= 10800 * self.fps
                    && self.start <= 86339 * 30
                    && (self.audio.is_none()
                        || (self.offset as i64 - self.start as i64).abs() <= 10800 * 30),
                "AE の出力サイズまたは時間範囲を超えています"
            );
        }
        if self.format.prores() {
            ensure!((w | h) % 2 == 0 && w.min(h) >= 16,
                "ProRes は幅と高さを 16 px 以上の偶数で指定してください");
            ensure!(!self.transparent || self.format == Format::Prores4444,
                "アルファチャンネルを保持するには ProRes 4444 を選んでください");
            ensure!(!(self.transparent && self.use_plate),
                "透過 MOV では背景をオフにしてください");
        }
        if self.format == Format::Mp4 {
            ensure!(
                (w | h) % 2 == 0 && w.min(h) >= 64 && w.max(h) <= 4096 && w * h <= 4096 * 2304,
                "MP4 は 64〜4096 px の偶数、最大 4096 × 2304 画素です"
            );
            ensure!(
                self.bitrate <= 200,
                "MP4 のビットレートは 1〜200 Mbps、0 で自動です"
            );
        }
        if self.format == Format::Avi {
            // Geometry validation also runs during image-only preview. Audio
            // is checked with the actual packet by the estimator and writer.
            ensure!(
                self.frames_for_packet(s, 0) > 0,
                "1フレームが AVI の容量上限を超えています"
            )
        }
        let mut seen = std::collections::BTreeSet::new();
        for &(index, style) in &self.surfaces {
            ensure!(
                index < s.actors.len() && seen.insert(index) && style.is_valid(),
                "モデル {} の材質設定が無効または重複しています",
                index.saturating_add(1)
            );
        }
        seen.clear();
        self.shadow_mattes.check(s)?;
        self.maps.check()?;
        for &(index, mode) in &self.mattes {
            ensure!(
                mode == MatteMode::None || index < s.actors.len() && seen.insert(index),
                "マット対象 {} の指定が無効または重複しています",
                index.saturating_add(1)
            );
        }
        Ok(())
    }
}

/// Frame layout at the encoder boundary. Renderer and host surfaces use
/// associated BGRA8. Files can take straight BGRA8 or straight RGBA16F.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PixelLayout {
    Premultiplied,
    Straight,
    Float,
}

struct Surface {
    #[cfg(feature="mme-runtime")]
    fx:Option<crate::mme_portable::output::Output>,
    assembly: Option<Box<sequence_render::Pass>>,
    renderer: Option<Renderer>,
    clean: bool,
    width: u32,
    height: u32,
    scale: u32,
    backdrop: Option<(Plate, Job)>,
}
impl Surface {
    fn prepare_shot(&mut self,s:&Scene,pose:&[scene::Pose],time:f32) {
        if let Some(renderer)=&mut self.renderer {
            renderer.post.alternate=s.rig.other_shot(time,s.end).map(|(index,weight)|{
                let mut view=scene::track_view_with_pose(s,time,pose,index);
                view.aspect=self.width as f32/self.height as f32;
                (view,weight)
            });
        }
    }
    fn new(s: &Scene, job: &Job) -> Result<Self> {
        Self::new_reusing(s,job,None,None)
    }
    fn new_reusing(
        s: &Scene,
        job: &Job,
        reuse: Option<&Renderer>,
        preferred: Option<wgpu::Backends>,
    ) -> Result<Self> {
        let (width, height) = job.size(s);
        job.compositing.validate(s.actors.len())?;
        let assembly=sequence_render::Pass::new(job);
        #[cfg(feature="mme-runtime")]
        let use_fx=job.scene_fx.is_some() && !matches!(job.fx_access,crate::mme_portable::output::Access::Off);
        #[cfg(not(feature="mme-runtime"))]
        let use_fx=false;
        if s.actors.is_empty() && job.compositing.is_empty() && !use_fx {
            return Ok(Self {
                #[cfg(feature="mme-runtime")]
                fx:None,
                assembly,
                renderer: None,
                clean: false,
                width,
                height,
                scale: 1,
                backdrop: Some((Plate::default(), job.clone())),
            });
        }
        let mut renderer=if let Some(parent)=reuse.filter(|r|!job.style.requires_dxr() || r.supports_dxr()) {
            parent.link_renderer()?
        } else if job.style.requires_dxr() {
            let r=Renderer::create_with_api(None,crate::render::PreviewDevice::Automatic,Some(wgpu::Backends::DX12))?;
            ensure!(r.supports_dxr(),"このGPUでは DXR を使えません。描画設定でレイトレーシングをオフにしてください");
            r
        } else {
            Renderer::create_with_api(None,crate::render::PreviewDevice::Automatic,preferred)?
        };
        renderer.style = job.style;
        renderer.post.stack = job.compositing.clone();
        renderer.post.canvas=[s.width as f32,s.height as f32];
        renderer.post.output_height=height as f32;
        renderer.capture_aspect = Some(width as f32 / height as f32);
        renderer.surfaces.clone_from(&job.surfaces);
        renderer.draw_order.clone_from(&s.draw_order);
        renderer.shared_toon = job.toon_source();
        renderer.style.mipmaps = job.mipmaps;
        renderer.style.transparent = assembly.is_some() || job.use_plate || job.transparent && job.format.alpha();
        renderer.upload(&s.actors.iter().map(|a| &a.model).collect::<Vec<_>>())?;
        renderer.set_stage_receivers(&job.shadow_mattes.stages);
        let movie_screen = job.style.screen_mode == 3 && renderer.has_screen();
        let backdrop = if assembly.is_none() && (job.use_plate || movie_screen) {
            let mut plate = Plate::default();
            let mut config = job.clone();
            if !movie_screen {
                config.style.screen_mode = 0;
            }
            plate.prepare(&config)?;
            Some((plate, config))
        } else {
            None
        };
        Ok(Self {
            #[cfg(feature="mme-runtime")]
            fx:if assembly.is_none() {crate::mme_portable::output::Output::new(s,job,&renderer,(width,height))?}else{None},
            assembly,
            renderer: Some(renderer),
            clean: job.shadow_mattes.clean && !job.shadow_mattes.layers(s).is_empty(),
            width,
            height,
            scale: job.scale,
            backdrop,
        })
    }
    // Visible masks use the same occluders and depth. A separate depth
    // test is essential for every isolated mask, so stop at the first one.
    fn visible_masks(
        &mut self,
        pose: &[scene::Pose],
        camera: &scene::Camera,
        targets: &[(usize, MatteMode)],
        upload_pose: bool,
    ) -> Result<MaskChannels> {
        let count = targets.iter().take(3).take_while(|m| m.1 == MatteMode::Visible).count();
        if count < 2 || self.width * self.height > 8_388_608 {
            return Ok(MaskChannels::default());
        }
        let renderer = self.renderer.as_mut().context("マット対象がありません")?;
        let mut view = *camera;
        view.aspect = self.width as f32 / self.height as f32;
        let ids = std::array::from_fn(|i| targets[i.min(count - 1)].0);
        let cpu = if renderer.gpu_reduction { 1 } else { self.scale };
        let pixels = renderer.draw_channels(
            pose, &view, (self.width * cpu, self.height * cpu),
            self.scale / cpu, Some((ids, true)), upload_pose,
        )?;
        Ok(MaskChannels {
            pixels: media_image::resolve(pixels, self.width, self.height, cpu),
            count,
            channel: 2,
        })
    }

    // Auxiliary maps and mattes use the original, unfiltered renderer.
    fn file_layout(&self, _format: Format) -> PixelLayout {
        #[cfg(feature="mme-runtime")]
        if let Some(fx) = &self.fx {
            return fx.file_layout(_format);
        }
        PixelLayout::Premultiplied
    }
    fn color(&mut self, s:&Scene, pose:&[scene::Pose], camera:&scene::Camera,
             upload_pose:bool, time:f32)->Result<Vec<u8>> {
        self.color_frame(s, pose, camera, upload_pose, time, PixelLayout::Premultiplied)
    }
    fn color_frame(&mut self, _s:&Scene, pose:&[scene::Pose], camera:&scene::Camera,
                   upload_pose:bool, time:f32, _layout:PixelLayout)->Result<Vec<u8>> {
        #[cfg(feature="mme-runtime")]
        if self.fx.is_some(){
            let output=self.fx_image(_s,pose,camera,time,_layout)?;
            return self.fx.as_ref().unwrap().read(output)
        }
        self.render(pose,camera,None,upload_pose,time)
    }
    fn render(
        &mut self,
        pose: &[scene::Pose],
        cam: &scene::Camera,
        matte: Option<(usize, MatteMode)>,
        upload_pose: bool,
        frame: f32,
    ) -> Result<Vec<u8>> {
        let (w, h) = (self.width * self.scale, self.height * self.scale);
        if let Some(pass)=&mut self.assembly {
            ensure!(matte.is_none(),"マットは元のシーンから書き出してください");
            let job=&pass.job;
            let size=(self.width,self.height);
            let (stamp,image)=pass.player.image(job.reel.as_ref().unwrap(),frame,size,job.scale,self.height)?;
            if let Some(renderer)=self.renderer.as_mut().filter(|r|r.post.stack.active(frame)){
                renderer.composite_output(job,size,[(Some(stamp),Some(image)),(None,None)])?;
            }else{
                return Ok(image.as_raw().clone())
            }
        }
        let Some(renderer) = &mut self.renderer else {
            let (plate, job) = self
                .backdrop
                .as_mut()
                .context("背景設定を確認してください")?;
            return plate.alone(
                job,
                frame,
                self.width,
                self.height,
                [self.width as f32, self.height as f32],
            );
        };
        let mut view = *cam;
        view.aspect = self.width as f32 / self.height as f32;
        let matte = matte
            .filter(|m| m.1 != MatteMode::None)
            .map(|(index, mode)| (index, mode == MatteMode::Visible));
        if matte.is_none()
            && let Some((plate, job)) = &mut self.backdrop
            && job.style.screen_mode == 3
        {
            plate.screen(job, frame, renderer)?;
        }
        renderer.post.frame=frame;
        let graded_plate=matte.is_none() && renderer.post.stack.active(frame) && self.backdrop.as_ref().is_some_and(|(_,job)|job.use_plate);
        if graded_plate && let Some((plate,job))=&mut self.backdrop {
            renderer.composite_output(job,(self.width,self.height),plate.preview_sources(job,frame)?)?;
        }
        let style=renderer.style;
        if self.clean && matte.is_none() {
            renderer.style.shadows=crate::render::Shadows::Off;
            renderer.style.ground=false;
        }
        let image = if self.scale > 1 && renderer.gpu_reduction {
            renderer.draw_scaled_pass(
                pose, &view, (self.width, self.height), self.scale, matte, upload_pose,
            )
        } else {
            // Preserve the CPU path for software rendering and virtual adapters.
            renderer.draw_pass(pose, &view, w, h, matte, upload_pose)
                .map(|p|media_image::resolve(p, self.width, self.height, self.scale))
        };
        renderer.style=style;
        let mut pixels=image?;
        if matte.is_none()
            && let Some((plate, job)) = &mut self.backdrop
            && job.use_plate && !graded_plate
        {
            plate.compose(
                job,
                frame,
                self.width,
                self.height,
                [self.width as f32, self.height as f32],
                &mut pixels,
            )?;
        }
        Ok(pixels)
    }
}

pub fn sequence(s: &Scene, dir: &Path, start: u32, end: u32, ae: bool) -> Result<()> {
    write(
        s,
        dir,
        &Job {
            start,
            end,
            sequence: true,
            ae,
            ..Default::default()
        },
    )
}

pub fn write(s: &Scene, path: &Path, job: &Job) -> Result<()> {
    write_with(s, path, job, |_, _| true)
}

pub fn write_with(
    s: &Scene,
    path: &Path,
    job: &Job,
    progress: impl FnMut(u32, u32) -> bool,
) -> Result<()> {
    let mut cache = crate::physics::Cache::default();
    write_cached(s, path, job, &mut cache, progress)
}
pub(crate) struct Pending {
    target: PathBuf,
    dir: PathBuf,
    pub(crate) path: PathBuf,
}
impl Pending {
    pub(crate) fn new(target: &Path, extension: &str) -> Result<Self> {
        ensure!(
            !target.try_exists()?,
            "出力先が既に存在します ({})",
            target.display()
        );
        let target = std::path::absolute(target)?;
        let root = target.parent().context("出力先が不正です")?;
        for nonce in 0..1024 {
            let dir = root.join(format!(".m3we-export-{}-{nonce}", std::process::id()));
            match fs::create_dir(&dir) {
                Ok(()) => {
                    return Ok(Self {
                        target,
                        path: dir.join(format!("pending.{extension}")),
                        dir,
                    });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e.into()),
            }
        }
        anyhow::bail!("一時出力先を作成できません")
    }
    pub(crate) fn publish(self) -> Result<()> {
        crate::project::publish_new(&self.path, &self.target)?;
        Ok(())
    }
}
impl Drop for Pending {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
        let _ = fs::remove_dir(&self.dir);
    }
}
// FrameWeave limits the model portion of a matte filename to 40 UTF-16
// units. Stop before a supplementary character if only one unit is left.
fn matte_name(source: &str) -> String {
    let mut name = String::new();
    let mut units = 0;
    for c in source.chars() {
        units += c.len_utf16();
        if units > 40 {
            break;
        }
        name.push(if c <= '\u{1f}' || "<>:\"/\\|?*".contains(c) {
            '_'
        } else {
            c
        });
    }
    let trimmed = name.trim().trim_end_matches('.');
    if trimmed.is_empty() {
        "model".into()
    } else {
        trimmed.into()
    }
}

fn matte_path(
    s: &Scene,
    job: &Job,
    path: &Path,
    index: usize,
    number: u32,
    digits: usize,
    folder: bool,
) -> PathBuf {
    let name = matte_name(&s.actors[index].model.name);
    let n = index + 1;
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    if job.still() {
        return path.with_file_name(format!("{stem}_matte_{n:03}_{name}.png"));
    }
    let dir = if folder {
        path.join("mattes")
    } else {
        path.with_file_name(format!("{stem}_mattes"))
    };
    dir.join(format!("{n:03}"))
        .join(format!("{n:03}_{name}_{number:0digits$}.png"))
}
// The renderer uses premultiplied BGRA. Preserve the alpha sample and
// use the same rounding as transparent PNG when handing off straight RGB.
fn straight_alpha(bytes: &mut [u8]) {
    for p in bytes.chunks_exact_mut(4) {
        let a = u32::from(p[3]);
        if (1..255).contains(&a) {
            for channel in &mut p[..3] {
                *channel = ((u32::from(*channel) * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
}

fn matching_extension(path: &Path, format: Format) -> bool {
    let ext = path
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    ext == format.ext()
        || matches!(
            (format, ext.as_str()),
            (Format::Jpeg, "jpeg") | (Format::Tiff, "tiff")
        )
}

/// All passes for one sample consume exactly the same pose. Keep the cache
/// alive across split AVI boundaries and re-use any frozen simulation.
pub fn write_cached(
    s: &Scene,
    path: &Path,
    settings: &Job,
    cache: &mut crate::physics::Cache,
    mut progress: impl FnMut(u32, u32) -> bool,
) -> Result<()> {
    write_observed(s, path, settings, cache, |n, total, event| match event {
        progress::Event::Encoding(..) | progress::Event::Main | progress::Event::Finishing => true,
        _ => progress(n, total),
    })
}

pub(crate) fn write_observed(
    s: &Scene,
    path: &Path,
    settings: &Job,
    cache: &mut crate::physics::Cache,
    mut tick: impl FnMut(u32, u32, progress::Event<'_>) -> bool,
) -> Result<()> {
    use progress::Event;
    let mut job = settings.clone();
    (job.width, job.height) = settings.size(s);
    if job.script_only(){
        job.audio=None;
        job.maps=Default::default();
        job.shadow_mattes=Default::default();
        job.mattes.clear();
        job.scale=1;
        job.use_plate=false;
    }
    job.check(s)?;
    if job.script_only(){return media_ae::write_script(s,path,&job,cache,tick);}
    #[cfg(windows)]
    if job.format.prores() { media_prores::encoder(job.format)?; }
    let mut pcm = if job.format.movie() && job.scene_sound() {
        Some(media_audio::Pcm::sequence(&job)?)
    } else if job.format.movie() {
        job.audio
            .as_deref()
            .map(|path| media_audio::Pcm::new(path, &job))
            .transpose()?
    } else {
        None
    };
    let limit = if job.format == Format::Avi {
        let packet = pcm.as_ref().map_or(0, |audio| u64::from(audio.packet()));
        let limit = job.frames_for_packet(s, packet);
        ensure!(limit > 0, "1フレームが AVI の容量上限を超えています");
        limit
    } else {
        u32::MAX
    };
    let folder = job.ae || job.sequence || (job.format == Format::Avi && job.count() > limit);
    ensure!(
        folder || matching_extension(path, job.format),
        "保存先の拡張子は .{} を指定してください",
        job.format.ext()
    );
    ensure!(
        !path.try_exists()?,
        "出力先が既に存在します ({})",
        path.display()
    );
    ensure!(path.file_name().is_some(), "出力先が不正です");
    let count = job.count();
    let digits = (job.start + count - 1).to_string().len().max(6);
    let shadows=job.shadow_mattes.layers(s);
    let mut passes=job.maps.passes.clone();
    passes.sort_by_key(|m|m.group());
    let mattes = job
        .mattes
        .iter()
        .copied()
        .filter(|m| m.1 != MatteMode::None)
        .collect::<Vec<_>>();
    if job.ae
        && let Some(wav) = &job.audio
    {
        media_audio::packet_size(wav, job.fps)?;
    }
    let mask_paths:Vec<_>=mattes.iter().map(|&(index,_)|matte_path(s,&job,path,index,job.start,digits,folder))
        .chain(shadows.iter().map(|pass|pass.path(s,&job,path,job.start,digits,folder)))
        .chain(passes.iter().map(|pass|pass.path(&job,path,job.start,digits,folder))).collect();
    for first in &mask_paths {
        let check = if job.still() {
            first.as_path()
        } else {
            first
                .parent()
                .and_then(Path::parent)
                .context("マット保存先が不正です")?
        };
        ensure!(
            !check.try_exists()?,
            "マットまたはマップの出力先が既にあります ({})",
            check.display()
        );
    }
    let history = !job.still() || job.simulate_still;
    let warmup = if history
        && job.physics.runs(false, true)
        && s.actors.iter().any(|a| !a.model.bodies.is_empty())
    {
        job.start
    } else {
        0
    };
    ensure!(
        tick(0, count, Event::Preparing { warmup, limit }),
        "書き出しを中止しました"
    );
    // Keep all parts of the same job private until every encoder has closed.
    let batch = (folder || !mask_paths.is_empty())
        .then(|| render_batch::Batch::new(path, &mask_paths))
        .transpose()?;
    let path = batch.as_ref().map_or(path, |b| b.output.as_path());
    let mut surface = Surface::new(s, &job)?;
    let layout = surface.file_layout(job.format);
    if folder {
        fs::create_dir(path)?;
    }
    if !job.still() {
        for (i, m) in mask_paths.iter().enumerate() {
            let m = batch.as_ref().context("マット保存先が不正です")?.staged(m)?;
            let group = m.parent().context("マット保存先が不正です")?;
            if i == 0 || i == mattes.len() || i == mattes.len()+shadows.len() {
                fs::create_dir(group.parent().context("マット保存先が不正です")?)?;
            }
            fs::create_dir(group)?;
        }
    }
    let mut prores = if job.format.prores() {
        Some(ProRes::new(path, &job, pcm.as_ref())?)
    } else {
        None
    };
    let mut mp4 = if job.format == Format::Mp4 {
        Some(media_mp4::Mp4::new(path, &job, pcm.as_ref())?)
    } else {
        None
    };
    let mut avi = if job.format == Format::Avi {
        Some(media_avi::AviWriter::start(path, &job, pcm.take(), limit)?)
    } else {
        None
    };
    let mut bridge = job.ae.then(|| media_ae::Bridge::new(s, &job, path, digits));
    let mut image_queue = media_sequence::ImageQueue::new(&job, mask_paths.len(), count);
    for f in (0..warmup).step_by(30) {
        ensure!(tick(0, count, Event::Physics(f)), "書き出しを中止しました");
        // Maintain every solver tick without skinning meshes never drawn.
        cache.rigs(s, f as f32, job.version, &job.physics, false, true);
    }
    std::thread::scope(|scope| -> Result<()> {
        let mut frames = export_poses::Frames::new(scope, s, &job, cache, history)?;
        for n in 0..count {
            if let Some(queue) = &mut image_queue {
                queue.make_room()?;
            }
            ensure!(tick(n, count, Event::Pose), "書き出しを中止しました");
            let number = job.start + n;
            let at = job.at(s, n);
            let pose = frames.next(n)?;
            let cam = scene::view_with_pose(s, at, &pose);
            if let Some(data) = &mut bridge {
                data.push(s,at,&cam,|i,b|pose.get(i)?.joints.get(b).copied())?;
            }
            let mut masks = Vec::new();
            let mut packed = MaskChannels::default();
            for (slot, &(index, mode)) in mattes.iter().enumerate() {
                if slot != 0 && let Some(queue) = &mut image_queue {
                    queue.make_room()?;
                }
                ensure!(
                    tick(n, count, Event::Matte(index, slot)),
                    "書き出しを中止しました"
                );
                if packed.count == 0 && mode == MatteMode::Visible {
                    packed = surface.visible_masks(&pose, &cam, &mattes[slot..], slot == 0)?;
                }
                let mask = match packed.take() {
                    Some(pixels) => pixels,
                    None => surface.render(&pose, &cam, Some((index, mode)), slot == 0, at)?,
                };
                let dest = matte_path(s, &job, path, index, number, digits, folder);
                let pending = Pending::new(&dest, "png")?;
                if let Some(queue) = &mut image_queue {
                    queue.start(pending, mask, true);
                } else {
                    media_image::save(&pending.path, Format::Png, job.width, job.height, mask, true)?;
                    masks.push(pending);
                }
            }
            for (offset,layer) in shadows.iter().enumerate(){
                let slot=mattes.len()+offset;
                if slot!=0 && let Some(queue)=&mut image_queue{queue.make_room()?;}
                ensure!(tick(n,count,Event::Shadow(slot)),"書き出しを中止しました");
                if packed.count==0 {
                    packed=surface.shadow_masks(&pose,&cam,&shadows[offset..],slot==0)?;
                }
                let pixels=packed.take_shadow()?;
                let dest=layer.path(s,&job,path,number,digits,folder);
                let pending=Pending::new(&dest,"png")?;
                if let Some(queue)=&mut image_queue{
                    queue.start_shadow(pending,pixels);
                }else{
                    media_image::save(&pending.path,Format::Png,job.width,job.height,pixels,false)?;
                    masks.push(pending);
                }
            }
            if !mask_paths.is_empty() {
                if let Some(queue) = &mut image_queue {
                    queue.make_room()?;
                }
                ensure!(tick(n, count, Event::Main), "書き出しを中止しました");
            }
            surface.prepare_shot(s,&pose,at);
            let pixels = surface
                .color_frame(s, &pose, &cam, mattes.is_empty() && shadows.is_empty(), at, layout)
                .with_context(|| format!("{at:.3} F の描画に失敗しました"))?;
            if !passes.is_empty(){
                let mut data=map_output::MapCache::default();
                for (i,&layer) in passes.iter().enumerate(){
                    ensure!(tick(n,count,Event::Map(i)),"書き出しを中止しました");
                    if let Some(queue)=&mut image_queue{queue.make_room()?;}
                    let dest=layer.path(&job,path,number,digits,folder);
                    let pending=Pending::new(&dest,layer.extension())?;
                    let raw=data.read(&mut surface,&pose,&job.maps,layer)?;
                    if let Some(queue)=&mut image_queue{
                        queue.start_map(pending,raw);
                    }else{
                        raw.save(&pending.path)?;
                        masks.push(pending);
                    }
                }
                if let Some(queue)=&mut image_queue{queue.make_room()?;}
            }
            frames.recycle(pose);
            ensure!(
                tick(n, count, Event::Encoding(&pixels, layout)),
                "書き出しを中止しました"
            );
            if let Some(writer) = &mut avi {
                writer.push(pixels, masks)?;
                continue;
            }
            // AVAssetWriter requests audio and video independently. Other
            // encoders take one PCM packet together with each rendered frame.
            #[cfg(target_os = "macos")]
            let sound = pcm.as_mut();
            #[cfg(windows)]
            let packet = pcm.as_mut().map(|a| a.read(n)).transpose()?;
            #[cfg(windows)]
            let sound = packet.as_deref();
            if let Some(writer) = &mut prores {
                let mut pixels = pixels;
                if job.format == Format::Prores4444 && job.transparent && layout == PixelLayout::Premultiplied {
                    straight_alpha(&mut pixels);
                }
                writer.push(n, &pixels, sound)?;
            } else if let Some(writer) = &mut mp4 {
                writer.push(n, &pixels, sound)?;
            } else {
                let dest = if folder {
                    path.join(format!("{number:0digits$}.{}", job.format.ext()))
                } else {
                    path.to_path_buf()
                };
                let pending = Pending::new(&dest, job.format.ext())?;
                if let Some(queue) = &mut image_queue {
                    queue.start_color(pending, pixels, layout);
                    continue;
                }
                media_image::save_frame(
                    &pending.path,
                    job.format,
                    job.width,
                    job.height,
                    pixels,
                    false,
                    layout,
                )?;
                pending.publish()?;
            }
            for m in masks {
                m.publish()?;
            }
        }
        Ok(())
    })?;
    tick(count, count, Event::Finishing);
    if let Some(queue) = image_queue {
        queue.finish()?;
    }
    if let Some(writer) = avi {
        writer.finish()?;
    }
    if let Some(writer) = prores {
        writer.finish()?;
    }
    if let Some(writer) = mp4 {
        writer.finish()?;
    }
    if let Some(data) = bridge {
        data.finish(path, &job)?;
    }
    if let Some(batch) = batch {
        batch.publish()?;
    }
    tick(count, count, Event::Complete);
    Ok(())
}

#[derive(Default)]
struct MaskChannels {
    pixels: Vec<u8>,
    count: usize,
    channel: usize,
}

impl MaskChannels {
    fn take(&mut self) -> Option<Vec<u8>> {
        if self.count == 0 {
            return None;
        }
        self.count -= 1;
        // Shader writes RGB in request order. Readback is BGRA. Reuse
        // the allocation for the last channel to keep the same byte budget.
        let channel = self.channel;
        if self.count == 0 {
            let mut pixels = std::mem::take(&mut self.pixels);
            for p in pixels.chunks_exact_mut(4) {
                let a = p[channel];
                p.fill(a);
            }
            Some(pixels)
        } else {
            self.channel -= 1;
            Some(self.pixels.chunks_exact(4).flat_map(|p| [p[channel]; 4]).collect())
        }
    }
}

#[cfg(test)]
mod output_compatibility {
    use super::{Format, Job, matte_name};

    #[test]
    #[ignore = "requires a GPU and a local model or scene"]
    fn scaled_readback_matches_full_resolution_and_cpu_filter() -> anyhow::Result<()> {
        use super::{MatteMode, Surface};
        let path = std::env::var_os("M3WE_TEST_SCENE").expect("M3WE_TEST_SCENE");
        let (scene, settings) = crate::project::open(path.as_ref())?;
        let id = scene.actors.iter().position(|a| !a.model.vertices.is_empty()).unwrap();
        let mut job = settings.job;
        job.width = 343;
        job.height = 189;
        job.format = Format::Png;
        job.transparent = true;
        job.surfaces = vec![(id, crate::render::SurfaceOptions { additive: true, ..Default::default() })];
        let mut output = Surface::new(&scene, &job)?;
        let poses = crate::scene::pose(&scene, 10.);
        let camera = crate::scene::view_with_pose(&scene, 10., &poses);
        for scale in [2, 4] {
            output.scale = scale;
            for mode in [None, Some((id, MatteMode::Visible)), Some((id, MatteMode::Isolated))] {
                output.renderer.as_mut().unwrap().gpu_reduction = false;
                let reference = output.render(&poses, &camera, mode, true, 10.)?;
                output.renderer.as_mut().unwrap().gpu_reduction = true;
                let actual = output.render(&poses, &camera, mode, false, 10.)?;
                assert_eq!(actual.len(), 343 * 189 * 4);
                assert!(actual == reference, "different pixels at {scale}x, {mode:?}");
            }
            if scene.actors.len() >= 3 {
                let targets = [2, 0, 1].map(|i| (i, MatteMode::Visible));
                for gpu in [false, true] {
                    output.renderer.as_mut().unwrap().gpu_reduction = gpu;
                    let mut packed = output.visible_masks(&poses, &camera, &targets, false)?;
                    for target in targets {
                        let expected = output.render(&poses, &camera, Some(target), false, 10.)?;
                        assert!(packed.take().unwrap() == expected, "mask {target:?} at {scale}x");
                    }
                    assert!(packed.take().is_none());
                }
            }
        }
        Ok(())
    }

    fn prores_sequence() -> anyhow::Result<Job> {
        use crate::assembly::{Cut, Reel, Source, arrange};
        let mut second = Cut::new(2, 1);
        second.dissolve = 1;
        let source = Source {
            scene: crate::scene::blank(),
            job: Job { use_plate: true, background: [90, 30, 10], ..Default::default() },
            cache: Default::default(),
        };
        let reel = Reel {
            sources: [(1, source.into())].into(),
            spans: arrange(&[Cut::new(1, 1), second], |_| Some(2))?,
        };
        Ok(Job {
            format: Format::Prores4444, transparent: true, reel: Some(reel.into()),
            ..Default::default()
        })
    }

    #[test]
    fn prores_transparency_is_local_to_export_even_during_dissolves() -> anyhow::Result<()> {
        let mut job = prores_sequence()?;
        for (format, alpha) in [
            (Format::Prores4444, true),
            (Format::Prores4444, false),
            (Format::Prores422Hq, false),
            (Format::Mp4, false),
        ] {
            job.format = format;
            job.transparent = alpha;
            let scene = crate::scene::blank();
            for f in [0., 2., 4.] {
                let pixels = super::sequence_render::capture(&scene, &job, f, (32, 24))?;
                assert!(pixels.chunks_exact(4).all(|p| p[3] == if alpha { 0 } else { 255 }));
            }
            assert!(job.reel.as_ref().unwrap().sources[&1].job.use_plate);
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires a graphics adapter"]
    fn prores_transparency_survives_sequence_compositing() -> anyhow::Result<()> {
        let mut job = prores_sequence()?;
        job.compositing = serde_json::from_value(serde_json::json!({"layers":[{
            "id":2,"name":"Blur","enabled":true,"start":0,"end":4,"target":-1,
            "mode":"normal","opacity":{"value":100},"effects":[
                {"id":1,"kind":"blur","enabled":true,"params":{"radius":{"value":4},"mix":{"value":100}}}
            ]
        }]}))?;
        for transparent in [true, false] {
            job.transparent = transparent;
            let scene = crate::scene::blank();
            let pixels = super::sequence_render::capture(&scene, &job, 2., (64, 48))?;
            assert!(pixels.chunks_exact(4).all(|p| p[3] == if transparent { 0 } else { 255 }));
        }
        Ok(())
    }

    #[test]
    fn prores_profiles_and_straight_alpha() -> anyhow::Result<()> {
        let scene = crate::scene::blank();
        for (id,format,alpha) in [("prores4444",Format::Prores4444,true),("prores422hq",Format::Prores422Hq,false)] {
            assert_eq!(serde_json::to_value(format)?,serde_json::json!(id));
            assert!(format.movie() && format.prores());
            assert_eq!(format.alpha(),alpha);
            assert!(super::matching_extension("shot.MOV".as_ref(),format));
            assert!(!super::matching_extension("shot.mp4".as_ref(),format));
            let mut job=Job { format,width:640,height:360,transparent:true,..Default::default() };
            assert_eq!(job.check(&scene).is_ok(),alpha);
            job.use_plate=true;
            assert!(job.check(&scene).is_err());
            job.transparent=false;
            job.check(&scene)?;
            job.width=641;
            assert!(job.check(&scene).is_err());
            job.width=14;
            assert!(job.check(&scene).is_err());
        }
        let mut input=[64,80,128,128, 0,0,0,0, 80,120,160,255, 48,60,88,32];
        super::straight_alpha(&mut input);
        assert_eq!(input,[128,159,255,128, 0,0,0,0, 80,120,160,255, 255,255,255,32]);
        Ok(())
    }

    #[test]
    fn output_limits_use_the_full_supersampled_area() {
        let scene = crate::scene::blank();
        let mut job = Job {
            width: 3840,
            height: 2160,
            scale: 2,
            sequence: true,
            ..Job::default()
        };
        assert!(job.check(&scene).is_ok());
        job.width = 4096;
        job.height = 2048;
        assert!(job.check(&scene).is_ok());
        job.height += 1;
        assert!(job.check(&scene).is_err());
        job.height = 1024;
        job.width += 1;
        assert!(job.check(&scene).is_err());
        job.width = 7680;
        job.height = 4320;
        job.scale = 1;
        job.sequence = false;
        assert!(job.check(&scene).is_ok());
        job.format = Format::Mp4;
        assert!(job.check(&scene).is_err());
    }

    #[test]
    fn matte_names_observe_windows_utf16_boundaries() {
        let prefix = "あ".repeat(38);
        assert_eq!(matte_name(&format!("{prefix}𠮷野")), format!("{prefix}𠮷"));
        assert_eq!(matte_name(&format!("{prefix}山𠮷")), format!("{prefix}山"));
        assert_eq!(matte_name("  右:腕/1. "), "右_腕_1");
        assert_eq!(matte_name("..."), "model");
    }
}
