//! The preview samples the real export pass before the image/video encoder.
//! The editor needs premultiplied BGRA. The CLI can write straight PNG directly.
use super::{Format, Job, MatteMode, PixelLayout, Plate, Surface, media_audio};
use crate::{motion::Scene, physics::Cache, scene};
use anyhow::{Context, Result, ensure};
use image::RgbaImage;
use std::{path::{Path, PathBuf}, time::SystemTime};

/// Only cache header-derived numbers, never a handle to the user's WAV.
/// Each output dialog owns a probe. The writer opens its own input.
#[derive(Default)]
pub(crate) struct AudioProbe {
    key: Option<(PathBuf, u64, SystemTime, u32)>,
    packet: u32,
}

impl AudioProbe {
    fn packet(&mut self, path: &Path, fps: u32) -> Result<u32> {
        let info = std::fs::metadata(path)?;
        let key = info.modified().ok().map(|time| (path.to_owned(), info.len(), time, fps));
        if key.is_none() || self.key != key {
            self.key = None;
            self.packet = media_audio::packet_size(path, fps)?;
            self.key = key;
        }
        Ok(self.packet)
    }
}

impl Job {
    pub fn video_mbps(&self) -> u32 {
        if self.bitrate != 0 {
            return self.bitrate;
        }
        (u64::from(self.width) * u64::from(self.height))
            .saturating_mul(u64::from(self.fps))
            .div_ceil(4_000_000)
            .clamp(2, 150) as u32
    }

    /// Called on settings changes, not on every GUI paint. Resolve the size
    /// first because 0 means "use the project's output dimensions".
    pub(crate) fn describe(&self, s: &Scene, probe: &mut AudioProbe) -> Result<String> {
        let mut job = self.clone();
        (job.width, job.height) = job.size(s);
        job.check(s)?;
        let audio = if job.format.movie() || job.ae {
            job.audio
                .as_deref()
                .map(|path| probe.packet(path, job.fps))
                .transpose()
                .context("音声を確認できません。音声を外すと映像のみ出力できます")?
        } else {
            None
        };
        let count = job.count();
        let mut matte_dir = if job.format.movie() { "動画名_mattes" } else { "mattes" };
        let mut desc = match job.format {
            Format::Mp4 => {
                let rate = job.video_mbps();
                let mb = (rate as f64 * 1e6 + if audio.is_some() { 192_000. } else { 0. })
                    * f64::from(count)
                    / (8. * 1_048_576. * f64::from(job.fps));
                let sound = if audio.is_some() {
                    "AAC"
                } else {
                    "音声なし"
                };
                format!("H.264   {rate} Mbps   ·   {sound}   ·   約 {mb:.1} MiB")
            }
            Format::Prores4444 | Format::Prores422Hq => {
                let profile = if job.format == Format::Prores4444 {
                    if job.transparent { "4444 + Alpha" } else { "4444" }
                } else { "422 HQ" };
                let sound = if audio.is_some() { "PCM 16-bit" } else { "音声なし" };
                format!("QuickTime MOV   ·   ProRes {profile}   ·   {sound}")
            }
            Format::Avi => {
                let packet = audio.unwrap_or(0);
                let split = job.frames_for_packet(s, u64::from(packet));
                ensure!(split > 0, "1フレームが AVI の容量上限を超えています");
                let parts = count.div_ceil(split);
                let (header, frame) = Self::avi_size(job.width, job.height, u64::from(packet));
                let mb = (header as f64 * f64::from(parts) + frame as f64 * f64::from(count))
                    / 1_048_576.;
                let size = if mb > 1024. {
                    format!("{:.2} GiB", mb / 1024.)
                } else {
                    format!("{mb:.1} MiB")
                };
                if parts > 1 {
                    matte_dir = "mattes";
                    format!("非圧縮 AVI   約 {size}   ·   {split} 枚ごとに {parts} ファイルに分割")
                } else {
                    let sound = if audio.is_some() {
                        "PCM"
                    } else {
                        "音声なし"
                    };
                    format!("非圧縮 AVI   ·   {sound}   ·   約 {size}")
                }
            }
            _ if job.script_only() => "After Effects用 JSX（映像なし）".to_string(),
            _ if job.ae => {
                let sound = if audio.is_some() {
                    "   +   WAV 音声"
                } else {
                    ""
                };
                format!("PNG 連番   +   M3WE.jsx{sound}")
            }
            _ => {
                let mut result = if job.sequence {
                    let first = job.start;
                    let last = first.saturating_add(count.saturating_sub(1));
                    let digits = last.to_string().len().max(6);
                    let ext = job.format.ext();
                    format!("新規フォルダー   {first:0digits$}.{ext} ～ {last:0digits$}.{ext}")
                } else {
                    let bg = if job.use_plate {
                        "シーン背景"
                    } else if job.transparent && job.format.alpha() {
                        "背景透過"
                    } else {
                        "白背景"
                    };
                    format!("{}   ·   {bg}", job.format.ext().to_uppercase())
                };
                if job.format == Format::Exr {
                    result.push_str("   ·   8 bit → リニア RGBA 16F");
                }
                result
            }
        };
        if !job.still() && job.mattes.iter().any(|(_, m)| *m != MatteMode::None) {
            desc.push_str(&format!("   ·   マットは {matte_dir} に PNG 連番で保存"));
        }
        if !job.shadow_mattes.layers(s).is_empty() {
            desc.push_str("   ·   シャドウマットは白黒の PNG で保存");
        }
        if !job.maps.passes.is_empty(){
            desc.push_str("   ·   データマップは種類ごとに保存");
        }
        Ok(desc)
    }
}

#[derive(serde::Serialize, PartialEq)]
pub(crate) struct SampleDevice {
    gpu: String,
    backend: String,
    samples: u32,
    mipmaps: bool,
}

pub struct PreviewFrame {
    pub time: f32,
    pub pixels: RgbaImage,
    pub(crate) devices: Vec<SampleDevice>,
}

impl PreviewFrame {
    pub fn compare(&self, path: &Path) -> Result<(RgbaImage, f64)> {
        let reference = Plate::still_image(&crate::project::local(path, false)?)?;
        let (w, h) = self.pixels.dimensions();
        ensure!(
            reference.dimensions() == (w, h),
            "比較画像は {} × {} px です。出力と同じ {w} × {h} px を選んでください",
            reference.width(),
            reference.height()
        );
        // Compare at full resolution on white, independent of viewer zoom
        // and transparency grid. Both inputs are premultiplied.
        let sum: u64 = reference
            .as_raw()
            .chunks_exact(4)
            .zip(self.pixels.as_raw().chunks_exact(4))
            .map(|(a, b)| {
                let delta = i16::from(b[3]) - i16::from(a[3]);
                (0..3)
                    .map(|i| u64::from((i16::from(a[i]) - i16::from(b[i]) + delta).unsigned_abs()))
                    .sum::<u64>()
            })
            .sum();
        Ok((reference, sum as f64 / (3. * f64::from(w) * f64::from(h))))
    }
}

/// Pass the same cache clone as write_cached. The solver advances every
/// integer pose internally. Intermediate fractional samples are transient.
pub fn preview(
    s: &Scene,
    settings: &Job,
    cache: &mut Cache,
    index: u32,
    target: Option<usize>,
    progress: impl FnMut(u32) -> bool,
) -> Result<PreviewFrame> {
    preview_layer(s,settings,cache,index,target,None,None,progress)
}
pub fn preview_layer(
    s: &Scene,
    settings: &Job,
    cache: &mut Cache,
    index: u32,
    target: Option<usize>,
    shadow: Option<super::ShadowPass>,
    map: Option<super::RenderMap>,
    progress: impl FnMut(u32) -> bool,
) -> Result<PreviewFrame> {
    Ok(sample_layer(s, settings, cache, index, target, shadow, map, false, progress)?.0)
}

fn sample_layer(
    s: &Scene,
    settings: &Job,
    cache: &mut Cache,
    index: u32,
    target: Option<usize>,
    shadow: Option<super::ShadowPass>,
    map: Option<super::RenderMap>,
    png: bool,
    mut progress: impl FnMut(u32) -> bool,
) -> Result<(PreviewFrame, PixelLayout)> {
    let mut job = settings.clone();
    (job.width, job.height) = job.size(s);
    job.check(s)?;
    ensure!(index < job.count(), "プレビューが出力範囲を超えています");
    ensure!(map.is_none_or(|m|target.is_none()&&shadow.is_none()&&job.maps.passes.contains(&m)),
        "プレビューするマップを選び直してください");
    ensure!(shadow.is_none_or(|ch|target.is_none() && job.shadow_mattes.layers(s).contains(&ch)),
        "プレビューするシャドウマットを選び直してください");
    let matte = target
        .map(|n| {
            job.mattes
                .iter()
                .copied()
                .find(|&(i, m)| i == n && m != MatteMode::None)
                .context("プレビューのマットを設定してください")
        })
        .transpose()?;
    let time = job.at(s, index);
    let simulate = !job.still() || job.simulate_still;
    if job.physics.runs(false, simulate) && s.actors.iter().any(|a| !a.model.bodies.is_empty()) {
        for f in (0..time.ceil() as u32).step_by(12) {
            ensure!(progress(f), "プレビューを中止しました");
            cache.rigs(s, f as f32, job.version, &job.physics, false, simulate);
        }
    }
    ensure!(progress(time.ceil() as u32), "プレビューを中止しました");
    let pose = cache.pose(s, time, job.version, &job.physics, false, simulate);
    let cam = scene::view_with_pose(s, time, &pose);
    let mut output = Surface::new(s, &job)?;
    output.prepare_shot(s,&pose,time);
    ensure!(progress(time.ceil() as u32), "プレビューを中止しました");
    let layout = if png && shadow.is_none() && map.is_none() && matte.is_none() {
        output.file_layout(Format::Png)
    } else {
        PixelLayout::Premultiplied
    };
    let data = if let Some(ch)=shadow {
        output.shadow_masks(&pose,&cam,&[ch],true)?.take_shadow()?
    }else if let Some(layer)=map{
        output.render(&pose,&cam,None,true,time)?;
        super::map_output::MapCache::default().read(&mut output,&pose,&job.maps,layer)?.preview()
    }else if matte.is_some(){output.render(&pose, &cam, matte, true, time)?}
    else{output.color_frame(s,&pose,&cam,true,time,layout)?};
    let pixels = RgbaImage::from_raw(job.width, job.height, data)
        .context("プレビューの画素数が一致しません")?;
    // Read the devices used by this sample, including both sides of a dissolve.
    // The adapter requested by the interactive viewport may be different.
    let mut devices=Vec::new();
    for renderer in output.renderer.iter().chain(output.assembly.iter().flat_map(|p|p.player.sample_renderers())) {
        let info=SampleDevice {gpu:renderer.adapter_name.clone(),backend:format!("{:?}",renderer.backend),
            samples:renderer.sample_count(),mipmaps:renderer.style.mipmaps};
        if !devices.contains(&info){devices.push(info);}
    }
    Ok((PreviewFrame { time, pixels, devices }, layout))
}
/// CLI companion to the dialog. Always stores lossless PNG of the pre-codec
/// result, even for video settings. Never touches the source project.
pub fn preview_file(
    s: &Scene,
    path: &Path,
    job: &Job,
    cache: &mut Cache,
    index: u32,
    target: Option<usize>,
    shadow: Option<super::ShadowPass>,
    map: Option<super::RenderMap>,
) -> Result<()> {
    ensure!(
        super::matching_extension(path, Format::Png),
        "プレビューの拡張子は .png を指定してください"
    );
    ensure!(!path.try_exists()?, "プレビューの保存先が既にあります");
    let (frame, layout) = sample_layer(s, job, cache, index, target, shadow, map, true, |_| true)?;
    let (w, h) = frame.pixels.dimensions();
    let pending = super::Pending::new(path, "png")?;
    super::media_image::save_frame(
        &pending.path,
        Format::Png,
        w,
        h,
        frame.pixels.into_raw(),
        target.is_some(),
        layout,
    )?;
    pending.publish()?;
    println!("Preview {:.3} F  {w} x {h}", frame.time);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn avi_estimate_and_encoder_share_the_audio_budget() -> Result<()> {
        use std::{fs, io::Write};
        let dir = std::env::temp_dir().join(format!("M3WE-avi-estimate-{}", std::process::id()));
        fs::create_dir(&dir)?;
        let path = dir.join("stereo.wav");
        let mut wav = fs::File::create_new(&path)?;
        wav.write_all(b"RIFF\x28\0\0\0WAVEfmt \x10\0\0\0\x01\0\x02\0")?;
        wav.write_all(&48000u32.to_le_bytes())?;
        wav.write_all(&192000u32.to_le_bytes())?;
        wav.write_all(b"\x04\0\x10\0data\x04\0\0\0\0\0\0\0")?;
        drop(wav);
        let mut scene = scene::blank();
        scene.end = 500;
        let mut job = Job {
            format: Format::Avi, start: 0, end: scene.end, width: 1920, height: 1080,
            audio: Some(path.clone()), ..Default::default()
        };
        let mut probe = AudioProbe::default();
        let run = (|| -> Result<()> {
            for fps in [30, 60] {
                job.fps = fps;
                let bytes = media_audio::Pcm::new(&path, &job)?.packet();
                ensure!(probe.packet(&path, fps)? == bytes && bytes == 192000 / fps);
                let per_part = job.frames_for_packet(&scene, u64::from(bytes));
                ensure!(job.describe(&scene, &mut probe)?.contains(&format!("{per_part} 枚ごと")));
            }
            Ok(())
        })();
        fs::remove_file(&path)?;
        fs::remove_dir(&dir)?;
        run?;
        assert!(job.describe(&scene, &mut probe).is_err());
        Ok(())
    }

    #[test]
    fn preview_time_matches_fractional_export_grid() {
        let mut s = scene::blank();
        s.end = 60;
        let mut j = Job {
            start: 30,
            end: 60,
            fps: 24,
            sequence: true,
            ..Default::default()
        };
        assert_eq!(j.count(), 25);
        assert_eq!(j.nearest(20), 0);
        assert_eq!(j.at(&s, j.nearest(31)), 31.25);
        assert_eq!(j.at(&s, j.nearest(80)), 60.);
        j.fps = 60;
        assert_eq!(j.count(), 62);
        assert_eq!(j.at(&s, 1), 30.5);
        assert_eq!(j.at(&s, 61), 60.);
    }
}
