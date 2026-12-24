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

fn main() {
    build_dxr();
    println!("cargo:rerun-if-changed=assets/M3WE.svg");
    println!("cargo:rerun-if-changed=assets/M3WE-small.svg");
    println!("cargo:rerun-if-changed=build.rs");
    if env::var_os("CARGO_CFG_WINDOWS").is_none() {
        return;
    }
    let out = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("assets");
    let options = usvg::Options::default();
    let regular = usvg::Tree::from_data(include_bytes!("assets/M3WE.svg"), &options).unwrap();
    let small = usvg::Tree::from_data(include_bytes!("assets/M3WE-small.svg"), &options).unwrap();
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
