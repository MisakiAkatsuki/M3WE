//! Command-line expression checks use the same document, morph evaluator and renderer as the editor.
use crate::{
    edit::Document,
    expression_capture, expression_catalog, model,
    motion::{CameraKey, LightKey},
    project,
    render::Renderer,
    scene,
    track::Target,
};
use anyhow::{Context, Result, bail, ensure};
use glam::Vec3;
use serde_json::{Value, json};
use std::{
    fs::File,
    io::{Read, Write},
    path::{Path, PathBuf},
};

const LIST_USAGE: &str = "M3WE --list-expressions <model.pmd|model.pmx>";

fn input(args: &[String]) -> Result<PathBuf> {
    let path = Path::new(
        args.get(1)
            .context("PMD または PMX ファイルを指定してください")?,
    );
    ensure!(
        path.extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("pmd") || e.eq_ignore_ascii_case("pmx")),
        "PMD または PMX ファイルを指定してください"
    );
    project::local(path, false)
}

pub(crate) fn ascii_json(item: Value) -> String {
    use std::fmt::Write;
    let mut line = String::new();
    for ch in item.to_string().encode_utf16() {
        if ch < 128 {
            line.push(ch as u8 as char)
        } else {
            let _ = write!(line, "\\u{ch:04x}");
        }
    }
    line
}
fn list(args: &[String]) -> Result<()> {
    let source = input(args).and_then(|p| {
        ensure!(args.len() == 2, "モデルを1つ指定してください");
        Ok(p)
    });
    let code = if source.is_err() { 2 } else { 1 };
    let (response, failed) = match source.and_then(|p| model::load(&p)) {
        Ok(m) => (expression_catalog::catalog(&m), false),
        Err(err) => (json!({"error":format!("{err:#}"),"usage":LIST_USAGE}), true),
    };
    // PowerShell can close a GUI executable's output pipe before it exits.
    // Propagate the write error through the CLI rather than panicking.
    let mut stdout = std::io::stdout().lock();
    writeln!(stdout, "{}", ascii_json(response))?;
    stdout.flush()?;
    if failed {
        std::process::exit(code)
    }
    Ok(())
}

fn digest(path: &Path) -> Result<[u8; 32]> {
    let mut buffer = Vec::new();
    File::open(path)?
        .take(model::MAX_BYTES as u64 + 1)
        .read_to_end(&mut buffer)?;
    ensure!(buffer.len() <= model::MAX_BYTES, "モデルが大きすぎます");
    model::pmd_digest(&buffer).context("モデルのSHA-256を取得できません")
}

pub(crate) use crate::playback_report::fresh_folder;

fn face_camera(m: &model::Model, slots: [usize; 5], studio: bool) -> Result<CameraKey> {
    morph_camera(m, slots.to_vec(), if studio { 2.06 } else { 1.52 })
}

pub(crate) fn morph_camera(
    m: &model::Model,
    mut todo: Vec<usize>,
    margin: f32,
) -> Result<CameraKey> {
    let (mut lo, mut hi) = (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
    let mut seen = vec![false; m.morphs.len()];
    while let Some(i) = todo.pop() {
        if i >= seen.len() || std::mem::replace(&mut seen[i], true) {
            continue;
        }
        let morph = &m.morphs[i];
        todo.extend(
            morph
                .members
                .iter()
                .filter_map(|&(n, w)| (w != 0.).then_some(n)),
        );
        for &(j, offset) in &morph.offsets {
            if offset.length_squared() < 1e-10 {
                continue;
            }
            let point = m.vertices.get(j).context("表情の頂点番号が無効です")?.pos;
            lo = lo.min(point.min(point + offset));
            hi = hi.max(point.max(point + offset));
        }
    }
    let span = (hi.x - lo.x).max(hi.y - lo.y);
    ensure!(
        span.is_finite() && span > 1e-4,
        "顔の範囲を決められません。頂点を動かすモーフを指定してください"
    );
    let target = (hi + lo) * 0.5;
    Ok(CameraKey {
        target,
        fov: 26.,
        perspective: true,
        distance: -(target.z - lo.z + span * margin / (2. * 13f32.to_radians().tan())),
        curves: [scene::LINE; 6],
        ..Default::default()
    })
}

const SHOTS: [(&str, [f32; 5]); 7] = [
    ("neutral", [0.; 5]),
    ("open", [1., 0., 0., 0., 0.]),
    ("round", [0., 1., 0., 0., 0.]),
    ("blink", [0., 0., 1., 0., 0.]),
    ("brow", [0., 0., 0., 0., 1.]),
    ("smile", [0.65, 0., 0., 1., 0.]),
    ("return", [0.; 5]),
];

fn record(d: &mut Document, names: &[String; 5]) -> Result<()> {
    for (step, (_, weights)) in SHOTS.iter().enumerate() {
        d.seek(step as u32 * 10);
        for (name, &v) in names.iter().zip(weights) {
            d.choose(Target::Face(0, name.clone()));
            d.stage_face(v);
        }
        d.record_pose();
        ensure!(!d.has_drafts(), "{}F に未登録の表情があります", d.frame);
    }
    Ok(())
}
fn pictures(d: &Document, slots: [usize; 5], dir: &Path, log: &mut File) -> Result<Vec<Value>> {
    let scene = &d.scene;
    let actor = &scene.actors[0];
    let model = &actor.model;
    let mut renderer = Renderer::new()?;
    renderer.style = d.output.style.clone();
    renderer.shared_toon = d.output.shared_toon.clone();
    renderer.upload(&[model])?;
    let mut images = Vec::<image::RgbaImage>::new();
    let mut results = vec![];
    for (step, (name, expected)) in SHOTS.iter().enumerate() {
        let frame = (step * 10) as u32;
        let at = frame as f32;
        let weights = scene::morph_weights(actor, at);
        let values = slots.map(|i| weights[i]);
        for (&v, &want) in values.iter().zip(expected) {
            ensure!(
                (v - want).abs() < 1e-5,
                "{frame}F の表情が登録値と異なります"
            );
        }
        let poses = scene::pose(scene, at);
        let mut camera = scene::view_with_pose(scene, at, &poses);
        camera.aspect = 1.;
        const SIDE: u32 = 512;
        let mut bytes = renderer.draw(&poses, &camera, SIDE, SIDE)?;
        for pixel in bytes.chunks_exact_mut(4) {
            pixel.swap(0, 2);
        }
        let image =
            image::RgbaImage::from_raw(SIDE, SIDE, bytes).context("描画サイズが不正です")?;
        let changed = images.first().map_or(0, |base| {
            base.pixels()
                .zip(image.pixels())
                .filter(|(a, b)| (0..3).map(|i| a[i].abs_diff(b[i]) as u32).sum::<u32>() > 12)
                .count()
        });
        let file = format!("{name}.png");
        image.write_to(
            &mut File::create_new(dir.join(&file))?,
            image::ImageFormat::Png,
        )?;
        writeln!(log, "{frame} F  {name}   {values:?}   {changed} px")?;
        ensure!(
            (step == 0 || step == SHOTS.len() - 1) == (changed == 0),
            "{frame}F {name} 表情の基準画像との差が想定外です（{changed} px）"
        );
        results.push(json!({"frame":frame,"image":file,"values":values,"changedPixels":changed}));
        images.push(image);
    }
    let [a, o, blink, smile, brow] = slots.map(|i| model.face_source(i).to_owned());
    let mix = format!("{smile} ＋ {a} 65%");
    expression_capture::comparison(
        &images[..6],
        &["基準".to_owned(), a, o, blink, brow, mix],
        &model.name,
        &dir.join("comparison.png"),
    )?;
    Ok(results)
}

struct CheckOptions<'a> {
    path: PathBuf,
    parent: Option<&'a str>,
    indices: Option<[usize; 5]>,
}

fn options(args: &[String]) -> Result<CheckOptions<'_>> {
    let path = input(args)?;
    let (mut parent, mut indices) = (None, None);
    let mut it = args[2..].iter();
    while let Some(item) = it.next() {
        if item.eq_ignore_ascii_case("--morph-indices") {
            ensure!(indices.is_none(), "--morph-indices の指定は1回までです");
            indices = Some(
                it.next()
                    .context("表情の番号を5つ指定してください")?
                    .as_str(),
            );
        } else if parent.is_none() && !item.starts_with("--") && !item.trim().is_empty() {
            parent = Some(item.as_str());
        } else {
            bail!("不明な引数です。{item}")
        }
    }
    Ok(CheckOptions {
        path,
        parent,
        indices: indices.map(expression_catalog::parse_indices).transpose()?,
    })
}

pub(crate) fn run(args: &[String]) -> Result<()> {
    if args[0].eq_ignore_ascii_case("--list-expressions") {
        return list(args);
    }
    let studio = args[0].eq_ignore_ascii_case("--check-studiofaces");
    let CheckOptions {
        path,
        parent,
        indices,
    } = crate::cli_arguments(options(args));
    let before = digest(&path)?;
    let mut scene = project::read(&path)?;
    let model = &scene.actors[0].model;
    let slots = expression_catalog::select(model, indices)?;
    let names = slots.map(|index| model.morphs[index].name.clone());
    let morphs=slots.map(|index|json!({"index":index,"name":model.face_source(index),"panel":model.morphs[index].panel}));
    let mut data = json!({"model":model.name,"morphs":morphs,"editorImage":"expressions.png"});
    scene.camera.push(face_camera(model, slots, studio)?);
    scene.lights.push(LightKey {
        frame: 0,
        color: Vec3::splat(0.602),
        direction: Vec3::new(-0.5, -1., 0.5),
    });
    scene.end = if studio { 240 } else { 60 };
    scene.width = 1280;
    scene.height = 720;
    let mut d = Document::new(scene, Some(path.clone()));
    d.physics.mode = crate::physics::Mode::Off;
    d.output.physics.mode = crate::physics::Mode::Off;
    let dir = fresh_folder(parent, if studio { "studiofaces" } else { "expressions" })?;
    println!("{}", dir.display());
    let mut log = File::create_new(dir.join("check.txt"))?;
    writeln!(&mut log, "{}\n{:?}\n{:?}", path.display(), slots, names)?;
    if studio {
        data["studio"] = crate::expression_studio::compose(&mut d, &dir, &names)?;
        writeln!(&mut log, "{}", data["studio"])?;
    } else {
        record(&mut d, &names)?;
        data["samples"] = Value::Array(pictures(&d, slots, &dir, &mut log)?);
        data["baselineFrame"] = json!(0);
        data["rgbSumThreshold"] = json!(12);
        data["comparisonImage"] = json!("comparison.png");
        d.seek(50);
        d.choose(Target::Face(0, names[3].clone()));
    }
    data["roundTrip"] = crate::expression_roundtrip::verify(&d, &dir, &names)?;
    writeln!(log, "{}", data["roundTrip"])?;
    crate::desktop::capture_expressions(d, dir.join("expressions.png"), studio)?;
    ensure!(digest(&path)? == before, "モデルのSHA-256が一致しません");
    data["roundTrip"]["modelSha256Matches"] = json!(true);
    writeln!(log, "モデルの SHA-256 一致")?;
    let pending = dir.join("result.pending");
    File::create_new(&pending)?.write_all(&serde_json::to_vec_pretty(&data)?)?;
    project::publish_new(&pending, &dir.join("result.json"))?;
    Ok(())
}
