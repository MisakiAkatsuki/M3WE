use resvg::{tiny_skia, usvg};
use std::{env, fs, path::PathBuf};

fn build_dxr() {
    println!("cargo:rustc-check-cfg=cfg(m3we_dxr)");
    println!("cargo:rerun-if-env-changed=M3WE_DXC");
    println!("cargo:rerun-if-changed=src/dxr.hlsl");
    println!("cargo:rerun-if-changed=src/dxr.cpp");
    if env::var_os("CARGO_CFG_WINDOWS").is_none() || env::var("CARGO_CFG_TARGET_ENV").as_deref()!=Ok("msvc") {
        return;
    }
    let dxc=env::var_os("M3WE_DXC").map(PathBuf::from).or_else(||{
        let bin=PathBuf::from(env::var_os("ProgramFiles(x86)")?).join("Windows Kits/10/bin");
        fs::read_dir(bin).ok()?.flatten().filter_map(|e|{
            let n=e.file_name().to_str()?.strip_prefix("10.0.")?.split('.').next()?.parse::<u32>().ok()?;
            let exe=e.path().join("x64/dxc.exe");
            (n>=19041 && exe.is_file()).then_some((n,exe))
        }).max_by_key(|(n,_)|*n).map(|(_,p)|p)
    });
    let Some(dxc)=dxc else {
        println!("cargo:warning=DXR requires a Windows SDK with dxc.exe. Set M3WE_DXC to its path.");
        return
    };
    let output=PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("dxr.dxil");
    let status=std::process::Command::new(dxc).args(["-T","cs_6_5","-E","trace","-O3","-WX","-Fo"]).arg(output)
        .arg("src/dxr.hlsl").status().expect("Cannot launch dxc.exe");
    assert!(status.success(),"Cannot compile DXR ray queries");
    // The optional ray tracer owns its C++ allocations. Do not require the
    // Visual C++ redistributable just to launch the editor or the MMD worker.
    cc::Build::new().cpp(true).static_crt(true).std("c++17").flag("/EHsc")
        .file("src/dxr.cpp").compile("m3we_dxr");
    println!("cargo:rustc-link-lib=d3d12");
    println!("cargo:rustc-cfg=m3we_dxr");
}

fn dev_revision() -> Option<String> {
    if env::var("PROFILE").as_deref() != Ok("debug") || !PathBuf::from("../.git").exists() {
        return None;
    }
    // In a linked worktree HEAD is local, but the branch ref is shared.
    let result = std::process::Command::new("git")
        .args(["rev-parse", "--git-path", "HEAD", "--git-common-dir", "--short=7", "HEAD"])
        .output().ok()?;
    if !result.status.success() { return None; }
    let output = String::from_utf8(result.stdout).ok()?;
    let mut lines = output.lines();
    let head = lines.next()?;
    let common = PathBuf::from(lines.next()?);
    let id = lines.next()?;
    if !(7..=64).contains(&id.len()) || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    println!("cargo:rerun-if-changed={head}");
    if let Ok(text) = fs::read_to_string(head)
        && let Some(branch) = text.trim().strip_prefix("ref: ")
    {
        let reference = common.join(branch);
        if reference.is_file() {
            println!("cargo:rerun-if-changed={}", reference.display());
        } else {
            // A packed branch gets a loose ref on the next commit.
            println!("cargo:rerun-if-changed={}", common.join("refs/heads").display());
            println!("cargo:rerun-if-changed={}", common.join("packed-refs").display());
        }
    }
    Some(id.to_owned())
}

fn main() {
    println!("cargo:rustc-env=M3WE_DEV_REVISION={}", dev_revision().unwrap_or_default());
    println!("cargo:rustc-check-cfg=cfg(m3we_ui_check)");
    println!("cargo:rustc-check-cfg=cfg(mme_d3d9_compare)");
    build_dxr();
    // Never link the legacy comparison host into a product build. The
    // normal Windows and macOS editors use the same effect compiler.
    if env::var_os("CARGO_FEATURE_MME_D3D9_COMPARE").is_some()
        && env::var_os("CARGO_CFG_WINDOWS").is_some()
        && env::var("PROFILE").as_deref() == Ok("debug")
    {
        println!("cargo:rustc-cfg=mme_d3d9_compare");
        let sdk = PathBuf::from(env::var_os("M3WE_D3DX9").expect("Set M3WE_D3DX9 to the D3DX9 headers and x64 import library"));
        println!("cargo:rerun-if-env-changed=M3WE_D3DX9");
        println!("cargo:rerun-if-changed=src/mme_runtime.cpp");
        cc::Build::new().cpp(true).std("c++17").static_crt(true).flag("/EHsc")
            .flag("/utf-8").include(&sdk).file("src/mme_runtime.cpp").compile("mme_runtime");
        println!("cargo:rustc-link-search=native={}", sdk.display());
        // The shared Slang renderer and the rest of the editor must start even
        // when the optional legacy DirectX runtime has never been installed.
        for lib in ["d3d9", "d3dx9", "user32", "delayimp"] { println!("cargo:rustc-link-lib={lib}"); }
        println!("cargo:rustc-link-arg-bin=M3WE=/DELAYLOAD:d3dx9_43.dll");
    }
    println!("cargo:rerun-if-changed=assets/M3WE.svg");
    println!("cargo:rerun-if-changed=assets/M3WE-small.svg");
    println!("cargo:rerun-if-changed=build.rs");
    let mac = env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos");
    if !mac && env::var_os("CARGO_CFG_WINDOWS").is_none() { return; }
    let out = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("assets");
    let options = usvg::Options::default();
    let regular = usvg::Tree::from_data(include_bytes!("assets/M3WE.svg"), &options).unwrap();
    let small = usvg::Tree::from_data(include_bytes!("assets/M3WE-small.svg"), &options).unwrap();
    if mac {
        // PNG-backed ICNS representations, including 2x Retina sizes.
        let mut icns = b"icns\0\0\0\0".to_vec();
        for (kind, n) in [
            (b"icp4", 16), (b"ic11", 32), (b"icp5", 32), (b"ic12", 64),
            (b"ic07", 128), (b"ic13", 256), (b"ic08", 256), (b"ic14", 512),
            (b"ic09", 512), (b"ic10", 1024),
        ] {
            let svg = if kind == b"icp4" || kind == b"ic11" { &small } else { &regular };
            let scale = n as f32 / svg.size().width();
            let mut bitmap = tiny_skia::Pixmap::new(n, n).unwrap();
            resvg::render(svg, tiny_skia::Transform::from_scale(scale, scale), &mut bitmap.as_mut());
            let png = bitmap.encode_png().unwrap();
            icns.extend_from_slice(kind);
            icns.extend_from_slice(&((png.len() + 8) as u32).to_be_bytes());
            icns.extend_from_slice(&png);
            if kind == b"ic09" { write_changed(out.join("M3WE.png"), &png); }
        }
        let size = (icns.len() as u32).to_be_bytes();
        icns[4..8].copy_from_slice(&size);
        write_changed(out.join("M3WE.icns"), &icns);
        build_mac();
        tauri_build::build();
        return;
    }
    // Keep the title-bar artwork at the same proportions as the full-size mark.
    const SIZES: [u32; 10] = [16, 20, 24, 28, 32, 40, 48, 64, 128, 256];
    let mut ico = vec![0, 0, 1, 0, SIZES.len() as u8, 0];
    ico.resize(6 + 16 * SIZES.len(), 0);
    for (i, n) in SIZES.into_iter().enumerate() {
        let svg = if n <= 20 { &small } else { &regular };
        let scale = n as f32 / svg.size().width();
        let mut bitmap = tiny_skia::Pixmap::new(n, n).unwrap();
        resvg::render(
            svg,
            tiny_skia::Transform::from_scale(scale, scale),
            &mut bitmap.as_mut(),
        );
        let png = bitmap.encode_png().unwrap();
        let offset = ico.len() as u32;
        let pos = 6 + i * 16;
        // 256 is represented by a zero byte in an ICO directory.
        ico[pos..pos + 8].copy_from_slice(&[n as u8, n as u8, 0, 0, 1, 0, 32, 0]);
        ico[pos + 8..pos + 12].copy_from_slice(&(png.len() as u32).to_le_bytes());
        ico[pos + 12..pos + 16].copy_from_slice(&offset.to_le_bytes());
        ico.extend(png);
    }
    let icon = out.join("M3WE.ico");
    if fs::read(&icon).as_deref().ok() != Some(ico.as_slice()) {
        fs::write(&icon, ico).unwrap();
    }
    // Keep Tauri's Windows manifest. The file picker and shell dialogs
    // import TaskDialogIndirect from Common Controls v6.
    tauri_build::build();
}

fn write_changed(path: PathBuf, bytes: &[u8]) {
    if fs::read(&path).as_deref().ok() != Some(bytes) { fs::write(path, bytes).unwrap(); }
}

fn build_mac() {
    println!("cargo:rerun-if-changed=src/macos");
    let mut build = cc::Build::new();
    build.flag("-fobjc-arc").flag("-fblocks").flag("-mmacosx-version-min=13.0");
    for name in ["platform", "media", "metal"] {
        build.file(format!("src/macos/{name}.m"));
    }
    build.compile("m3we_macos");
    for framework in ["AppKit", "AVFoundation", "AudioToolbox", "CoreMedia", "CoreVideo",
                      "CoreText", "CoreGraphics", "QuartzCore", "Foundation", "Metal", "ScreenCaptureKit"] {
        println!("cargo:rustc-link-lib=framework={framework}");
    }
}
