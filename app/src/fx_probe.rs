//! Full-resolution readback for the single-project CLI and the read-only MCP tools.
//! A session holds the compiled GPU programs and cannot load a new FX via a call.
use super::{Format, Job, PixelLayout, Surface, straight_alpha};
use crate::{edit::Document, mme_portable::output::Access, motion::Scene, physics::Cache, scene};
use anyhow::{Context as _, Result, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use image::{ExtendedColorType, ImageEncoder, RgbaImage, codecs::png::PngEncoder};
use serde_json::{Value, json};
use std::path::Path;

pub(crate) struct Input {
    pub scene: Scene,
    pub job: Job,
    cache: Cache,
    pub frame: u32,
    pub id: String,
    pub slot: u32,
}
impl Input {
    pub fn capture(d: &Document, slot: u32) -> Result<Self> {
        ensure!(
            !d.is_sequence() && slot > 0,
            "元のシーンを指定してください / Select a source scene."
        );
        let mut job = d.job(&crate::app::Cmd::Png);
        (job.width, job.height) = (d.scene.width, d.scene.height);
        job.simulate_still = true;
        job.start = d.frame;
        job.end = d.frame;
        Ok(Self {
            scene: d.scene.clone(),
            cache: d.cache.clone(),
            job,
            frame: d.frame,
            id: crate::mcp::project_id(d),
            slot,
        })
    }
    pub fn info(&self) -> Value {
        let mut layers = Vec::new();
        let name = |s: &str| {
            Path::new(s)
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        };
        if let Some(fx) = &self.job.scene_fx {
            for layer in std::iter::once(&fx.first).chain(&fx.after) {
                layers.push(json!({"index":layers.len()+1,"file":name(&layer.file),
                    "material":name(&layer.material),"scale":layer.scale,
                    "opacity":layer.opacity,"params":layer.params}));
            }
        }
        let allowed = !layers.is_empty() && !matches!(self.job.fx_access, Access::Off);
        json!({"projectId":self.id,"sceneId":self.slot,"frame":self.frame,"lastFrame":self.scene.end,
          "width":self.job.width,"height":self.job.height,"layers":layers,"authorized":allowed,
          "status":if layers.is_empty(){"no_effects"}else if allowed{"authorized"}else{"permission_required"}})
    }
}
pub(crate) struct Probe {
    pub input: Input,
    surface: Option<Surface>,
}

pub(crate) fn encode(pixels: &RgbaImage) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    PngEncoder::new(&mut out).write_image(
        pixels,
        pixels.width(),
        pixels.height(),
        ExtendedColorType::Rgba8,
    )?;
    Ok(out)
}
fn png_preview(pixels: &RgbaImage, limit: u32, kind: &str) -> Result<Value> {
    let scaled;
    let img = if pixels.width().max(pixels.height()) > limit {
        let factor = limit as f64 / pixels.width().max(pixels.height()) as f64;
        let size = |n| ((n as f64 * factor).round() as u32).max(1);
        scaled = image::imageops::resize(
            pixels,
            size(pixels.width()),
            size(pixels.height()),
            image::imageops::FilterType::Triangle,
        );
        &scaled
    } else {
        pixels
    };
    Ok(
        json!({"kind":kind,"width":img.width(),"height":img.height(),"data":STANDARD.encode(encode(img)?)}),
    )
}
fn rgba(mut pixels: Vec<u8>, w: u32, h: u32, layout: PixelLayout) -> Result<RgbaImage> {
    if layout == PixelLayout::Premultiplied {
        straight_alpha(&mut pixels);
    }
    for p in pixels.chunks_exact_mut(4) {
        p.swap(0, 2);
    }
    RgbaImage::from_raw(w, h, pixels).context("Unexpected FX frame size")
}
fn metrics(a: &RgbaImage, b: &RgbaImage) -> Value {
    let mut sum = 0u64;
    let mut peak = 0;
    let mut changed = 0;
    let mut alpha = 0;
    for (s, t) in a.pixels().zip(b.pixels()) {
        let dr = s[0].abs_diff(t[0]);
        let dg = s[1].abs_diff(t[1]);
        let db = s[2].abs_diff(t[2]);
        let m = dr.max(dg).max(db);
        sum += dr as u64 + dg as u64 + db as u64;
        peak = peak.max(m);
        changed += u32::from(m != 0);
        alpha += u32::from(s[3] != t[3]);
    }
    json!({"changedRgbPixels":changed,"changedAlphaPixels":alpha,"maxRgbDelta":peak,
        "meanAbsoluteRgbDelta":sum as f64/(3.*a.width() as f64*a.height() as f64)})
}
impl Probe {
    pub fn new(input: Input) -> Self {
        Self {
            input,
            surface: None,
        }
    }
    pub fn prepare(&mut self) -> Result<()> {
        if self.surface.is_none() {
            let i = &self.input;
            i.job.check(&i.scene)?;
            self.surface = Some(Surface::new(&i.scene, &i.job)?);
        }
        Ok(())
    }
    pub fn info(&self) -> Value {
        let mut report = self.input.info();
        if let Some(surface) = &self.surface {
            if let Some(r) = &surface.renderer {
                report["device"] =
                    json!({"gpu":r.adapter_name,"backend":format!("{:?}",r.backend)});
            }
            if let Some(fx) = &surface.fx {
                report["programs"] = fx.trace();
                report["status"] = json!("compiled");
            }
        }
        report
    }
    pub fn sample(
        &mut self,
        frame: u32,
        mode: &str,
        edge: Option<u32>,
    ) -> Result<(Value, RgbaImage)> {
        ensure!(
            frame <= self.input.scene.end,
            "範囲外のフレームです / Frame out of range."
        );
        let apply = mode != "bypass";
        let compare = mode == "compare";
        if apply {
            ensure!(
                self.input.job.scene_fx.is_some(),
                "FX がありません / No effects."
            );
            ensure!(
                !matches!(self.input.job.fx_access, Access::Off),
                "FX の実行許可がありません / FX execution was not authorized."
            );
        }
        self.prepare()?;
        let mut report = self.info();
        let i = &mut self.input;
        let s = &i.scene;
        let job = &i.job;
        let t = frame as f32;
        let (w, h) = (job.width, job.height);
        let surface = self.surface.as_mut().context("No surface")?;
        ensure!(!apply || surface.fx.is_some(), "No compiled effect");
        let pose = i
            .cache
            .pose(s, t, job.version, &job.physics, false, job.simulate_still);
        let camera = scene::view_with_pose(s, t, &pose);
        surface.prepare_shot(s, &pose, t);
        let before = if compare {
            Some(rgba(surface.render(&pose, &camera, None, true, t)?, w, h, PixelLayout::Premultiplied)?)
        } else {
            None
        };
        let layout = if apply { surface.file_layout(Format::Png) } else { PixelLayout::Premultiplied };
        let pixels = rgba(
            if apply {
                surface.color_frame(s, &pose, &camera, true, t, layout)?
            } else {
                surface.render(&pose, &camera, None, true, t)?
            },
            w,
            h,
            layout,
        )?;
        let sha = crate::model::pmd_digest(pixels.as_raw()).context("Frame checksum")?;
        report["rgbaSha256"] = json!(sha.iter().map(|b| format!("{b:02x}")).collect::<String>());
        report["frame"] = json!(frame);
        report["applied"] = json!(apply);
        report["status"] = json!(if apply { "rendered" } else { "bypassed" });
        if let Some(a) = &before {
            report["difference"] = metrics(a, &pixels);
        }
        if let Some(edge) = edge {
            let limit = edge;
            let mut pictures = Vec::new();
            if let Some(a) = before {
                pictures.push(png_preview(&a, limit, "before")?);
            }
            pictures.push(png_preview(
                &pixels,
                limit,
                if apply { "after" } else { "before" },
            )?);
            report["previews"] = Value::Array(
                pictures
                    .iter()
                    .map(|v| json!({"kind":v["kind"],"width":v["width"],"height":v["height"]}))
                    .collect(),
            );
            report["images"] = Value::Array(pictures);
        }
        Ok((report, pixels))
    }
}
