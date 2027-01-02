//! Integration test for the real FX compiler and the live, in-memory render path.
//! The source PMM and its files remain read-only. The caller supplies a new
//! directory for the local effect files and a private copy of the PMD.
use super::*;
use crate::motion::{AccessoryKey, FaceKey, ShadowKey};

fn sjis(file: &Path, text: &str) -> Result<()> {
    let (bytes, _, errors) = encoding_rs::SHIFT_JIS.encode(text);
    ensure!(!errors, "Select a Japanese PMM");
    fs::write(file, bytes)?;
    Ok(())
}

const OFFSCREEN: &str = r#"
float Script:STANDARDSGLOBAL<string ScriptClass="scene";string ScriptOrder="postprocess";> = 0.8;
texture src:RENDERCOLORTARGET;
texture layerA:OFFSCREENRENDERTARGET<
  string Description="材質の割り当て";
  int Width=256; int Height=192;
  float4 ClearColor={0,0,0,0};
  string DefaultEffect="self=hide;" "monitor*.x=hide;" "検査.pmd=main_default;" "*=hide;";
>;
sampler resultMap=sampler_state{Texture=<layerA>;AddressU=CLAMP;AddressV=CLAMP;MinFilter=POINT;MagFilter=POINT;MipFilter=NONE;};
float2 dim:VIEWPORTPIXELSIZE;
float2 mouse:MOUSEPOSITION;
float4 held:LEFTMOUSEDOWN;
float3 jointPos:CONTROLOBJECT<string name="検査.pmd";string item="$BONE";>;
float faceValue:CONTROLOBJECT<string name="検査.pmd";string item="$FACE";>;
bool shown:CONTROLOBJECT<string name="(self)";>;
float rads:CONTROLOBJECT<string name="(self)";string item="Rx";>;
float previous:CONTROLOBJECT<string name="monitor.x";string item="Si";>;
static float angle = rads * 180.0 / 3.14159265;
bool parthf;
struct V {float4 pos:POSITION; float2 uv:TEXCOORD0;};
V VS(float4 p:POSITION,float2 uv:TEXCOORD0){V o;o.pos=p;o.uv=uv+0.5/dim;return o;}
float4 PS(float2 uv:TEXCOORD0):COLOR0 {
    float4 c=tex2D(resultMap,uv);
    if (!shown || abs(angle-30)>0.001 || abs(previous-12.5)>0.001) return float4(1,0,0,1);
    if (any(abs(jointPos-float3($POS))>0.002) || abs(faceValue-0.375)>0.001) return float4(0,0,1,1);
    if (any(held.xy!=float2(-1,-1)) || abs(held.w-1)>0.0001) return float4(1,1,0,1);
    if (parthf!=(mouse.x>0) || mouse.x!=mouse.y || (held.z>0)!=(mouse.x<0)) return float4(1,0,1,1);
    return c;
}
technique Show<string Script="RenderColorTarget0=src;ScriptExternal=Color;RenderColorTarget0=;Pass=P;";>{
    pass P<string Script="Draw=Buffer;";>{
        AlphaBlendEnable=false; CullMode=None;
        VertexShader=compile vs_3_0 VS(); PixelShader=compile ps_3_0 PS();
    }
}
"#;

const MATERIAL: &str = r#"
float4x4 Wvp:WORLDVIEWPROJECTION;
texture BaseMap:MATERIALTEXTURE;
texture Environment:MATERIALSPHEREMAP;
sampler surfaceMap=sampler_state{
  Texture=<BaseMap>;MinFilter=LINEAR;MagFilter=LINEAR;MipFilter=LINEAR;AddressU=WRAP;AddressV=WRAP;};
sampler sphereMap=sampler_state{
  Texture=<Environment>;MinFilter=LINEAR;MagFilter=LINEAR;MipFilter=LINEAR;AddressU=WRAP;AddressV=WRAP;};
bool use_texture;
bool use_spheremap;
bool spadd;
int SubsetIndex;
float4 VS(float4 p:POSITION):POSITION{return mul(p,Wvp);}
float4 PS(uniform bool high):COLOR0 {
    bool a=all(abs(tex2D(surfaceMap,float2(1.25,-0.75)).rgb-float3(1,0,0))<0.006);
    bool b=all(abs(tex2Dlod(surfaceMap,float4(0.25,0.25,0,1)).rgb-float3(0.5,0.5,0.5))<0.006);
    bool c=all(abs(tex2D(sphereMap,float2(-0.25,1.25)).rgb-float3(0,0,1))<0.006);
    bool d=all(abs(tex2Dlod(sphereMap,float4(0,0,0,1)).rgb-float3(0.25,0.25,0.5))<0.006);
    if (!use_texture || !use_spheremap || spadd!=((SubsetIndex%2)==1)) return float4(1,0.5,0,1);
    if (!a || !b || !c || !d) return float4(a?0.25:0.75,b?0.25:0.75,c?0.25:(d?0.5:0.75),1);
    if(high!=(SubsetIndex==7 || SubsetIndex>=9))return float4(0,0.5,1,1);
    return $COLOR;
}
$RULES
technique Cast<string MMDPass="zplot";>{}
technique Edge<string MMDPass="edge";>{}
technique Ground<string MMDPass="shadow";>{}
"#;

fn material(color: &str) -> String {
    let mut rules = String::new();
    for role in ["object_ss", "object"] {
        for (label, slots, high) in [("Low", "0-6,8", false), ("High", "7,9-", true)] {
            rules += &format!(
                r#"
technique {role}{label}<string MMDPass="{role}"; string Subset="{slots}";>{{
    pass Paint{{CullMode=None;AlphaBlendEnable=false;VertexShader=compile vs_3_0 VS();PixelShader=compile ps_3_0 PS({high});}}
}}"#
            );
        }
    }
    MATERIAL.replace("$COLOR", color).replace("$RULES", &rules)
}

#[test]
#[ignore = "Set M3WE_MME_TEST_SCENE and a new M3WE_MME_TEST_DIR"]
fn pmmspec_live_inputs() -> Result<()> {
    let input = std::env::var_os("M3WE_MME_TEST_SCENE").context("PMM")?;
    let root = PathBuf::from(std::env::var_os("M3WE_MME_TEST_DIR").context("new directory")?);
    fs::create_dir(&root)?;
    let root = local(&root)?;
    let (mut scene, cfg) = project::open(Path::new(&input))?;
    let body = scene
        .actors
        .iter()
        .position(|a| {
            a.accessory.is_empty() && !a.model.vertices.is_empty() && !a.model.morphs.is_empty()
        })
        .context("body")?;
    let model = &mut scene.actors[body];
    let bone = model
        .model
        .bones
        .iter()
        .position(|b| !b.name.is_ascii() && b.pos.length() > 0.1)
        .context("bone")?;
    let face = model
        .model
        .morphs
        .iter()
        .find(|m| !m.name.is_ascii())
        .context("expression")?
        .name
        .clone();
    let part = root.join("検査.pmd");
    fs::copy(&model.model.path, &part)?;
    model.model.path = part.clone();
    model.motion.hidden_all = false;
    model.motion.switches.clear();
    model.motion.faces.insert(
        face.clone(),
        vec![FaceKey {
            frame: 30,
            value: 0.375,
        }],
    );
    let tex = root.join("tex.bmp");
    let sphere = root.join("sphere.bmp");
    for (file, colors) in [
        (
            &tex,
            [[255u8, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 255]],
        ),
        (
            &sphere,
            [[0, 0, 255], [0, 0, 255], [255, 0, 0], [0, 255, 0]],
        ),
    ] {
        image::RgbImage::from_fn(2, 2, |x, y| image::Rgb(colors[(2 * y + x) as usize]))
            .save(file)?;
    }
    for (i, m) in model.model.materials.iter_mut().enumerate() {
        m.texture = Some(tex.clone());
        m.sphere = Some(sphere.clone());
        m.sphere_add = i % 2 == 1;
        m.sphere_mode = if m.sphere_add { 2 } else { 1 };
    }
    let props: Vec<_> = scene
        .actors
        .iter()
        .enumerate()
        .filter(|(_, a)| !a.accessory.is_empty())
        .map(|(i, _)| i)
        .take(2)
        .collect();
    ensure!(props.len() == 2, "two accessories");
    scene.draw_order.retain(|i| !props.contains(i));
    scene.draw_order.extend_from_slice(&props);
    for (i, &id) in props.iter().enumerate() {
        let prop = &mut scene.actors[id];
        prop.model.path = root.join("monitor.x");
        prop.motion.hidden_all = false;
        prop.accessory = vec![AccessoryKey {
            rotation: Vec3::new(if i == 0 { 0. } else { 30f32.to_radians() }, 0., 0.),
            scale: if i == 0 { 1.25 } else { 0.5 },
            ..Default::default()
        }];
    }
    let fx = root.join("monitor.fx");
    let comp = compiler::Slang::new(None)?;
    let list = geometry::resolve(
        &fx,
        "self=hide;monitor.x=none;*=hide;",
        &scene,
        control_target(&scene, "monitor.x", None),
        &root,
        &comp,
        "",
        &[],
    )?;
    assert_eq!(list.len(), 1);
    assert!(list[0].1[props[0]].contains(0));
    assert!(!list[0].1[props[1]].contains(0));
    let poses = scene::pose(&scene, 30.);
    let xyz = poses[body].joints[bone];
    ensure!(xyz.length() > 0.01, "nonzero joint");
    sjis(
        &fx,
        &OFFSCREEN
            .replace("$BONE", &scene.actors[body].model.bones[bone].name)
            .replace("$FACE", &face)
            .replace("$POS", &format!("{:.7},{:.7},{:.7}", xyz.x, xyz.y, xyz.z)),
    )?;
    let mut gpu = Renderer::new()?;
    gpu.style = cfg.job.style.clone();
    let ramps = cfg.job.toon_source();
    gpu.shared_toon = ramps.clone();
    gpu.upload(&scene.actors.iter().map(|a| &a.model).collect::<Vec<_>>())?;
    let (device, queue) = gpu.fx_context();
    let (w, h) = (scene.width, scene.height);
    fs::write(part.with_extension("fx"), material("float4(0,1,0,1)"))?;
    for use_emd in [false, true] {
        if use_emd {
            fs::write(root.join("slot.fx"), material("float4(0,1,1,1)"))?;
            fs::write(
                part.with_extension("emd"),
                b"[Info]\r\nVersion=3\r\n[Effect]\r\nObj=slot.fx\r\n",
            )?;
        }
        let live = Live::compile(
            &scene,
            fx.to_str().context("FX path")?,
            &[],
            &[],
            w,
            h,
            device.clone(),
            queue.clone(),
            &ramps,
            None,
            false,
            &Cancellation::default(),
        )?;
        assert_eq!(live.0.effect.scenes[0].description, "材質の割り当て");
        assert!(live.0.opt.skipped.lock().unwrap().is_empty());
        for p in [-1., 0., 1.] {
            if !use_emd && p != -1. {
                continue;
            }
            scene.shadows = vec![ShadowKey {
                mode: if p > 0. { 2 } else { 1 },
                distance: 0.01,
                ..Default::default()
            }];
            let mut cam = scene::view_with_pose(&scene, 30., &poses);
            cam.aspect = w as f32 / h as f32;
            live.viewer_tick(30., true);
            assert!(live.viewer_pointer([p, p], u8::from(p < 0.)));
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
                30.,
            )?;
            let frame = live
                .last()
                .render
                .read_pixels(encoder, vec![0; w as usize * h as usize * 4])?;
            let expected = if use_emd { [255, 255, 0] } else { [0, 255, 0] };
            let mut samples = 0usize;
            for pixel in frame.chunks_exact(4) {
                if pixel[..3] == [0, 0, 0] {
                    continue;
                }
                assert_eq!(pixel[..3], expected, "emd={use_emd} cursor={p}");
                samples += 1;
            }
            ensure!(samples > 0, "expected a non-empty offscreen drawing");
        }
    }
    Ok(())
}

// A direct D3D9 run determines what legacy ps_3_0 reads for components
// missing from the render target, independently of wgpu's texture views.
#[cfg(all(mme_d3d9_compare, debug_assertions))]
#[test]
#[ignore = "Set M3WE_MME_TEST_SCENE and a new M3WE_MME_TEST_DIR"]
fn d3d9_float_defaults() -> Result<()> {
    let input = std::env::var_os("M3WE_MME_TEST_SCENE").context("PMM")?;
    let root = PathBuf::from(std::env::var_os("M3WE_MME_TEST_DIR").context("new directory")?);
    fs::create_dir(&root)?;
    let effect = root.join("defaults.fx");
    fs::write(
        &effect,
        r#"
float Script:STANDARDSGLOBAL<string ScriptClass="scene";string ScriptOrder="postprocess";> = 0.8;
texture src:RENDERCOLORTARGET;
texture singleMap:RENDERCOLORTARGET<string Format="FMT_R16F";>;
texture doubleMap:RENDERCOLORTARGET<string Format="D3DFMT_G16R16F";>;
texture explicitDepth:RENDERDEPTHSTENCILTARGET<string Format="FMT_D32F_LOCKABLE";>;
sampler readR=sampler_state{Texture=<singleMap>;MinFilter=Point;MagFilter=Point;MipFilter=None;};
sampler readRG=sampler_state{Texture=<doubleMap>;MinFilter=Point;MagFilter=Point;MipFilter=None;};
float4 VS(float4 p:POSITION):POSITION{return p;}
float4 Fill():COLOR0{return float4(.25,.5,.75,0);}
float4 SampleChannels():COLOR0 {
    float4 r = tex2D(readR,float2(.5,.5));
    float4 rg = tex2D(readRG,float2(.5,.5));
    return float4(r.g,r.b,rg.b,(r.r==.25 && rg.r==.25 && rg.g==.5 && r.a==1 && rg.a==1) ? 1 : 0);
}
technique Main<string Script="RenderColorTarget0=src;ScriptExternal=Color;RenderColorTarget0=singleMap;RenderDepthStencilTarget=explicitDepth;Clear=Depth;Pass=FillRT;"
    "RenderColorTarget0=doubleMap;Pass=FillRT;RenderColorTarget0=;Pass=Readback;";>{
    pass FillRT<string Script="Draw=Buffer;";> {
        ZEnable=false;CullMode=None;AlphaBlendEnable=false;
        VertexShader=compile vs_3_0 VS(); PixelShader=compile ps_3_0 Fill();
    }
    pass Readback<string Script="Draw=Buffer;";> {
        ZEnable=false;CullMode=None;AlphaBlendEnable=false;
        VertexShader=compile vs_3_0 VS(); PixelShader=compile ps_3_0 SampleChannels();
    }
}
"#,
    )?;
    let mut hit = false;
    crate::mme_runtime::render(
        project::open(Path::new(&input))?,
        effect.to_str().context("path")?,
        30,
        30,
        &[],
        |_, pixels, width, height| {
            let at = 4 * ((height / 2) * width + width / 2) as usize;
            let center = &pixels[at..at + 4];
            println!("D3D9 R.g R.b RG.b checks = {center:?}");
            ensure!(
                center == [255, 255, 255, 255],
                "D3D9 float channel defaults: {center:?}"
            );
            hit = true;
            Ok(())
        },
    )?;
    ensure!(hit, "missing D3D9 frame");
    Ok(())
}
