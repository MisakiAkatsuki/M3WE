//! The local caller fixes the scene and optional layers at process startup.
//! Neither the MCP schema nor a project file can grant execution or choose output files.
use super::*;
use crate::{
    edit::Document,
    export::{
        FxLayer, SceneFx,
        fx_probe::{Input, Probe, encode},
    },
    mcp,
};
use serde_json::{Value, json};
use std::{io::Write, sync::Arc};

pub(crate) const USAGE: &str = "--mme-check PROJECT [--scene ID] [--fx PATH [--set NAME=VALUE] [--scale N] [--opacity N] [--root DIR] [--material PATH] [--assign TARGET[SUBSETS]:MODEL:FX]... [--controller REFERENCE:SCENE_FILE]...]... [--trust-fx] [--from F] [--frame F] [--compare | --bypass] [--png NEW.png]\n--mcp --project PROJECT [--scene ID] [--fx PATH ...] [--trust-fx]";
const TOOLS: [&str; 3] = ["list_projects", "inspect_mme", "preview_mme"];
pub(crate) fn allowed(name: &str) -> bool {
    TOOLS.contains(&name)
}

#[derive(Default)]
struct Options {
    slot: Option<u32>,
    from: Option<u32>,
    frame: Option<u32>,
    trusted: bool,
    compare: bool,
    bypass: bool,
    png: Option<PathBuf>,
    layers: Vec<FxLayer>,
}
fn absolute(path: &str) -> Result<String> {
    ensure!(!path.is_empty(), "空のパスです");
    Ok(std::path::absolute(path)?
        .to_str()
        .context("Invalid path")?
        .to_owned())
}
impl Options {
    fn parse(args: &[String], server: bool) -> Result<Self> {
        let mut o = Self::default();
        let mut it = args.iter();
        while let Some(k) = it.next() {
            match k.as_str() {
                "--trust-fx" => o.trusted = true,
                "--compare" if !server => o.compare = true,
                "--bypass" if !server => o.bypass = true,
                _ => {
                    let v = it.next().context(USAGE)?;
                    match k.as_str() {
                        "--frame" if !server && o.frame.is_none() => o.frame = Some(v.parse()?),
                        "--from" if !server && o.from.is_none() => o.from = Some(v.parse()?),
                        "--scene" if o.slot.is_none() => o.slot = Some(v.parse()?),
                        "--png" if !server && o.png.is_none() => {
                            let dest = crate::project::local(Path::new(v), true)?;
                            ensure!(
                                crate::project::extension(&dest) == "png" && !dest.try_exists()?,
                                "新しい PNG ファイル名を指定してください / Expected a new PNG path."
                            );
                            o.png = Some(dest);
                        }
                        "--fx" => {
                            o.layers.push(FxLayer {
                                file: absolute(v)?,
                                material: String::new(),
                                assignments: Vec::new(),
                                controllers: Default::default(),
                                root: String::new(),
                                scale: 1.,
                                opacity: 1.,
                                params: String::new(),
                                legacy_native: false,
                            });
                        }
                        "--scale" | "--opacity" | "--root" | "--material" | "--set"
                        | "--assign" | "--controller" => {
                            let layer = o
                                .layers
                                .last_mut()
                                .context("先に --fx を指定してください / Specify --fx first.")?;
                            match k.as_str() {
                                "--scale" => layer.scale = v.parse()?,
                                "--opacity" => layer.opacity = v.parse()?,
                                "--root" => layer.root = absolute(v)?,
                                "--material" => layer.material = absolute(v)?,
                                "--controller" => super::assignment::map_controller(&mut layer.controllers, v)?,
                                "--assign" => {
                                    layer.assignments.push(super::assignment::parse_mapping(v)?)
                                }
                                _ => {
                                    ensure!(
                                        !v.is_empty() && !v.chars().any(char::is_whitespace),
                                        "--set NAME=VALUE"
                                    );
                                    if !layer.params.is_empty() {
                                        layer.params.push(' ');
                                    }
                                    layer.params.push_str(v);
                                }
                            }
                        }
                        _ => bail!("Unknown or repeated option {k}\n{USAGE}"),
                    }
                }
            }
        }
        ensure!(
            !(o.compare && o.bypass),
            "--compare and --bypass are mutually exclusive"
        );
        for layer in &o.layers {
            ensure!(
                layer.scale.is_finite() && layer.opacity.is_finite(),
                "Non-finite FX value"
            );
            layer.arguments()?;
        }
        Ok(o)
    }
    fn load(&self, path: &Path) -> Result<Input> {
        let doc = Document::open(path)?;
        let slot = self
            .slot
            .unwrap_or_else(|| doc.book.as_ref().map_or(1, |b| b.meta.last_scene));
        let d = doc
            .scene_slot(slot)
            .context("シーンがありません / Unknown scene.")?;
        let mut input = Input::capture(d, slot)?;
        if let Some((first, after)) = self.layers.split_first() {
            input.job.scene_fx = Some(Arc::new(SceneFx {
                first: first.clone(),
                after: after.to_vec(),
            }));
        }
        if self.trusted && !self.bypass {
            input.job.fx_access = output::Access::Explicit;
        }
        Ok(input)
    }
}

fn publish(path: &Path, image: &image::RgbaImage) -> Result<()> {
    let mut f = tempfile::NamedTempFile::new_in(path.parent().context("PNG folder")?)?;
    f.write_all(&encode(image)?)?;
    f.as_file().sync_all()?;
    f.persist_noclobber(path)?;
    Ok(())
}
pub(crate) fn cli(args: &[String]) -> Result<()> {
    let mut stage = "arguments";
    let run = (|| -> Result<Value> {
        let (path, args) = args.split_first().context(USAGE)?;
        let opt = Options::parse(args, false)?;
        stage = "project";
        let input = opt.load(Path::new(path))?;
        let frame = opt.frame.unwrap_or(input.frame);
        let render = opt.frame.is_some() || opt.from.is_some() || opt.png.is_some() || opt.compare || opt.bypass;
        let mut probe = Probe::new(input);
        if !render {
            return Ok(probe.info());
        }
        stage = "frame";
        ensure!(
            opt.from.unwrap_or(frame) <= frame && frame <= probe.input.scene.end,
            "範囲外のフレームです / Frame out of range."
        );
        if !opt.bypass {
            stage = "permission";
            ensure!(
                probe.input.job.scene_fx.is_some(),
                "FX がありません / No effects."
            );
            ensure!(
                opt.trusted,
                "FX を確認後 --trust-fx を指定してください / Review the FX and pass --trust-fx."
            );
        }
        stage = "prepare";
        probe.prepare()?;
        stage = "render";
        let mode = if opt.bypass {
            "bypass"
        } else if opt.compare {
            "compare"
        } else {
            "applied"
        };
        let (mut report, pixels) = probe.sample(frame, opt.from, mode, None)?;
        if let Some(p) = opt.png {
            stage = "png";
            publish(&p, &pixels)?;
            report["png"] = json!(p);
        }
        Ok(report)
    })();
    let mut stdout = std::io::stdout().lock();
    match run {
        Ok(mut data) => {
            data["ok"] = json!(true);
            writeln!(stdout, "{data}")?;
            Ok(())
        }
        Err(err) => {
            writeln!(
                stdout,
                "{}",
                json!({"ok":false,"error":{"stage":stage,"message":format!("{err:#}")}})
            )?;
            Err(err)
        }
    }
}

pub(crate) fn server(args: &[String]) -> Result<()> {
    let (path, options) = args.split_first().context(USAGE)?;
    let opt = Options::parse(options, true)?;
    let mut probe = Probe::new(opt.load(Path::new(path))?);
    // Pin the chosen source at launch. No later tool call can replace a shader on disk.
    if opt.trusted && probe.input.job.scene_fx.is_some() {
        probe.prepare()?;
    }
    mcp::project_stdio(probe)
}
pub(crate) fn preview(probe: &mut Probe, args: &Value) -> Result<Value> {
    let frame = mcp::number(args, "frame", probe.input.frame);
    let mode = args["mode"].as_str().unwrap_or("applied");
    let edge = mcp::number(args, "maxEdge", 960);
    let from = args.get("fromFrame").map(|v| {
        v.as_u64().and_then(|n| u32::try_from(n).ok()).context("Invalid fromFrame")
    }).transpose()?;
    let (report, _) = probe.sample(frame, from, mode, Some(edge))?;
    Ok(report)
}
pub(crate) fn invoke(probe: &mut Probe, name: &str, args: &Value) -> Result<Value> {
    ensure!(allowed(name), "Read-only project session");
    ensure!(
        mcp::access(name, args, mcp::Mode::Read)?,
        "Read-only tool required"
    );
    if name == "list_projects" {
        let id = &probe.input.id;
        return Ok(json!({"mode":"read","headless":true,"renderAllowed":false,
            "activeProjectId":id,"projects":[{"projectId":id,"sceneId":probe.input.slot}]}));
    }
    ensure!(
        mcp::text_field(args, "projectId")? == probe.input.id,
        "Unknown projectId"
    );
    if name == "inspect_mme" {
        return Ok(probe.info());
    }
    preview(probe, args)
}
