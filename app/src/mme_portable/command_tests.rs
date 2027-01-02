//! Numeric checks with a real PMM. The draw scripts and animation generator
//! are local test inputs. No project, image or video is exported.
use super::*;
use crate::export::FxLayer;

const RED: [u8; 3] = [255, 0, 0];
const GREEN: [u8; 3] = [0, 255, 0];
const BLUE: [u8; 3] = [0, 0, 255];
const PINK: [u8; 3] = [255, 0, 255];

fn columns(frame: &[u8], width: u32, colors: &[[u8; 3]], name: &str) -> Result<()> {
    let w = width as usize;
    for (i, p) in frame.chunks_exact(4).enumerate() {
        let color = colors[i % w * colors.len() / w];
        ensure!(
            p[..3] == color && p[3] == 255,
            "{name} ({},{}) {p:?}, expected {color:?}",
            i % w,
            i / w
        );
    }
    Ok(())
}

#[test]
#[ignore = "Set M3WE_MME_TEST_SCENE and M3WE_MME_CLOCK_DIR (generated with scripts/mme-time.mjs)"]
fn pmmspec_commands() -> Result<()> {
    let source = std::env::var_os("M3WE_MME_TEST_SCENE").context("PMM")?;
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts");
    let clock = PathBuf::from(std::env::var_os("M3WE_MME_CLOCK_DIR").context("clock")?);
    let (mut scene, cfg) = project::open(Path::new(&source))?;
    let (w, h) = (scene.width, scene.height);
    ensure!(w > 0 && h > 0 && w % 8 == 0, "width must be divisible by 8");
    let body = scene
        .actors
        .iter()
        .position(|a| a.accessory.is_empty() && !a.model.morphs.is_empty())
        .context("PMD")?;
    // Enable each optional role on the same mesh, regardless of its stored flags.
    for m in scene.actors[body].model.materials.iter_mut() {
        m.receive_shadow = true;
        m.cast_shadow = true;
        m.cast_ground = true;
        m.edge = true;
        m.edge_color.w = 1.;
        m.edge_size = 1.;
    }
    let mut gpu = Renderer::new()?;
    let ramps = cfg.job.toon_source();
    gpu.shared_toon = ramps.clone();
    gpu.style = cfg.job.style.clone();
    gpu.style.edges = true;
    gpu.style.ground = true;
    gpu.style.ground_opacity = 1.;
    gpu.style.shadows = crate::render::Shadows::Scene;
    gpu.upload(&scene.actors.iter().map(|a| &a.model).collect::<Vec<_>>())?;
    let (device, queue) = gpu.fx_context();
    let compile = |file: &Path, opts: &[String], after: &[FxLayer]| -> Result<Live> {
        let live = Live::compile(
            &scene,
            file.to_str().context("FX file")?,
            opts,
            after,
            w,
            h,
            device.clone(),
            queue.clone(),
            &ramps,
            None,
            false,
            &Cancellation::default(),
        )
        .with_context(|| format!("compile {}", file.display()))?;
        for p in live.programs() {
            let skipped = p.opt.skipped.lock().unwrap();
            ensure!(skipped.is_empty(), "{} {skipped:?}", file.display());
        }
        Ok(live)
    };
    let mut render = |live: &Live, frame: u32, shadow: Option<u8>| -> Result<Vec<u8>> {
        let time = frame as f32;
        let mut poses = scene::pose(&scene, time);
        let mut cam = scene::view_with_pose(&scene, time, &poses);
        if let Some(value) = shadow {
            cam.shadow_mode = value;
            for (i, p) in poses.iter_mut().enumerate() {
                p.opacity = if i == body { 1. } else { 0. };
            }
        }
        cam.aspect = w as f32 / h as f32;
        live.viewer_tick(time, true);
        let mut encoder = device.create_command_encoder(&Default::default());
        live.encode(
            &mut gpu,
            &[],
            &mut encoder,
            None,
            None,
            false,
            &scene,
            &poses,
            &cam,
            &cam,
            (w, h),
            time,
        )?;
        let target = &live.last().render;
        assert_eq!(target.texture("").format(), wgpu::TextureFormat::Bgra8Unorm);
        let mut rgba = target.read_pixels(encoder, vec![0; w as usize * h as usize * 4])?;
        for pixel in rgba.chunks_exact_mut(4) {
            pixel.swap(0, 2);
        }
        Ok(rgba)
    };

    // Exercise distinct depth targets, stencil, explicit order and four MRTs.
    for (name, options, expected) in [
        ("mme-script.fx", vec![], vec![RED, BLUE, GREEN, PINK]),
        (
            "mme-four.fx",
            vec!["--set".to_owned(), "Mode=1".to_owned()],
            vec![[0; 3], RED, GREEN, GREEN, BLUE, BLUE, PINK, PINK],
        ),
    ] {
        let live = compile(&fixtures.join(name), &options, &[])?;
        columns(&render(&live, 30, None)?, w, &expected, name)?;
    }
    {
        let live = compile(&fixtures.join("mme-geometry.fx"), &[], &[])?;
        let data = render(&live, 30, Some(1))?;
        let mut occupied = 0;
        for p in data.chunks_exact(4) {
            match p {
                [0, 255, 255, 255] => occupied += 1,
                [255, 128, 0, 255] => (),
                _ => bail!("geometry output {p:?}"),
            }
        }
        ensure!(
            occupied > 0 && occupied < w * h,
            "geometry coverage {occupied}"
        );
    }
    {
        // A TEXTUREVALUE fetch sees the previous frame, not the just-written RT.
        let name = fixtures.join("mme-history.fx");
        let live = compile(&name, &[], &[])?;
        for (n, color) in [(24, GREEN), (30, [255, 255, 204]), (31, [255, 255, 255])] {
            columns(&render(&live, n, None)?, w, &[color], "previous frame")?;
        }
        drop(live);
        let second = FxLayer {
            file: fixtures
                .join("mme-inherit.fx")
                .to_str()
                .context("second")?
                .to_string(),
            root: String::new(),
            material: String::new(),
            assignments: Vec::new(),
            controllers: Default::default(),
            scale: 1.,
            opacity: 1.,
            params: String::new(),
            legacy_native: false,
        };
        let stack = compile(&name, &[], &[second])?;
        let tiny = stack.last().render.texture("Tiny");
        ensure!(
            tiny.width() == 2
                && tiny.height() == 2
                && tiny.format() == wgpu::TextureFormat::Rgba16Float,
            "shared texture layout"
        );
        columns(
            &render(&stack, 30, None)?,
            w,
            &[[255, 255, 0]],
            "inherited texture",
        )?;
    }
    {
        // Seek with gaps and then backwards, across GIF and APNG boundaries.
        let live = compile(&clock.join("timing.fx"), &[], &[])?;
        for (n, a, b) in [
            (0, RED, RED),
            (4, GREEN, RED),
            (10, BLUE, BLUE),
            (15, RED, BLUE),
            (18, GREEN, RED),
            (7, GREEN, GREEN),
        ] {
            columns(&render(&live, n, None)?, w, &[a, b], &format!("time {n}"))?;
        }
    }
    {
        let live = compile(&fixtures.join("mme-pass-bands.fx"), &[], &[])?;
        for shadow in [0, 1] {
            let data = render(&live, 30, Some(shadow))?;
            let mut count = [0u32; 4];
            // The green/blue marker measures full body coverage. Red is
            // the filtered depth. Values near clear texels may round to 64
            // or above. Hash both masks to compare locations across GPUs.
            let mut body = Vec::new();
            let mut matches = Vec::new();
            for (i, p) in data.chunks_exact(4).enumerate() {
                let band = (i % w as usize) * 4 / w as usize;
                if band == 1 {
                    let inside = p[1..3] == [255, 0];
                    body.push(u8::from(inside));
                    if inside {
                        ensure!(p[0] >= 64, "shadow depth below zplot at pixel {i}");
                        matches.push(u8::from(p[0] == 64));
                    }
                }
                if p[..3] == [RED, [64, 255, 0], BLUE, PINK][band] {
                    count[band] += 1;
                }
            }
            ensure!(
                count.map(|n| n > 0) == [shadow == 0, shadow == 1, true, true],
                "shadow mode {shadow}: {count:?}"
            );
            eprintln!("roles shadow={shadow}: {count:?}");
            let covered = matches.len();
            ensure!(
                (covered > 0) == (shadow == 1),
                "object_ss coverage {covered}"
            );
            if shadow == 1 {
                let digest = |mask: &[u8]| -> Result<String> {
                    let hash = crate::model::pmd_digest(mask).context("shadow mask digest")?;
                    Ok(hash.iter().map(|b| format!("{b:02x}")).collect())
                };
                eprintln!(
                    "object_ss coverage={covered} body={} matches={}",
                    digest(&body)?,
                    digest(&matches)?
                );
            }
        }
    }
    Ok(())
}
