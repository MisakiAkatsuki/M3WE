#![windows_subsystem = "windows"]
#![recursion_limit="512"]
mod app;
mod assembly;
mod asset_path;
mod compositing;
mod title;
mod desktop;
mod camera_follow;
mod clips;
#[cfg(test)]
mod test_scene;
mod edit;
mod export;
mod express;
#[cfg_attr(target_os = "macos", path = "macos/expression_capture.rs")]
mod expression_capture;
mod expression_catalog;
mod expression_check;
mod expression_roundtrip;
mod expression_studio;
#[cfg_attr(target_os = "macos", path = "macos/clipboard.rs")]
mod frame_clipboard;
mod frame_png;
mod preset_catalog;
mod focus;
mod gaze;
mod graph;
mod language;
mod lip;
mod locations;
mod mcp;
#[cfg(all(mme_d3d9_compare, debug_assertions))]
mod mme_runtime;
#[cfg(all(feature="mme-runtime", any(windows, target_os="macos")))]
mod mme_portable;
mod model;
mod motion;
mod motion_path;
mod parenting;
mod physics;
#[cfg(windows)]
mod playback_priority;
mod playback_report;
mod pmm_out;
mod pose_clipboard;
mod pose_edit;
mod preset_revision;
mod presets;
mod project;
mod relink;
mod render;
mod rig;
mod scene;
mod sheet;
mod sound;
mod studio;
mod target_camera;
mod camera_rig;
mod track;
mod transfer;
mod ui;
mod vac;
mod viewport;
mod corrections;
mod vsq;
use anyhow::{Context, Result, ensure};
use std::io::Write;
use std::{path::Path, time::Instant};
use frame_png::save_png;
fn cli_arguments<T>(args: Result<T>) -> T {
    match args {
        Ok(value) => value,
        Err(e) => {
            eprintln!("{e:#}\nM3WE --help");
            std::process::exit(2)
        }
    }
}
fn sequence_options(job: &mut export::Job, options: &[String]) -> Result<()> {
    let (ae, wav) = match options {
        [] => (false, false),
        [flag] if flag == "--ae" => (true, false),
        [flag, audio] if flag == "--ae" && audio == "--with-wav" => (true, true),
        _ => anyhow::bail!("--sequence SCENE NEW_DIR START END [--ae [--with-wav]]"),
    };
    ensure!(!wav || job.audio.is_some(), "シーンに WAV が設定されていません");
    if ae && !job.ae {
        job.transparent = true;
        job.use_plate = false;
    }
    job.ae = ae;
    if !wav {
        job.audio = None;
        job.offset = 0;
    }
    Ok(())
}

#[test]
fn sequence_ae_audio_requires_an_explicit_copy_request() -> Result<()> {
    let base = export::Job {
        audio: Some("music.wav".into()), offset: -12, use_plate: true, ..Default::default()
    };
    let mut job = base.clone();
    sequence_options(&mut job, &["--ae".into()])?;
    assert!(job.ae && job.transparent && !job.use_plate && job.audio.is_none());
    let flags = ["--ae".into(), "--with-wav".into()];
    assert!(sequence_options(&mut job, &flags).is_err());
    let mut with_wav = base.clone();
    sequence_options(&mut with_wav, &flags)?;
    assert_eq!((with_wav.audio, with_wav.offset), (base.audio, -12));
    assert!(sequence_options(&mut job, &["--with-wav".into()]).is_err());
    Ok(())
}

fn cli(args: &[String]) -> Result<()> {
    #[cfg(feature="mme-runtime")]
    if args.first().is_some_and(|x|x=="--mme-check"){
        return mme_portable::check::cli(&args[1..]);
    }
    #[cfg(feature="mme-runtime")]
    if args.starts_with(&["--mcp".into(),"--project".into()]){
        return mme_portable::check::server(&args[2..]);
    }
    #[cfg(feature="mme-runtime")]
    if args.first().is_some_and(|x|x=="--mme-link"){
        return mme_portable::output::link_command(&args[1..])
    }
    #[cfg(feature="mme-runtime")]
    let trust_fx=args.len()>=4 && matches!(args[0].as_str(),"--export"|"--render"|"--sequence"|"--preview")
        && args.last().is_some_and(|v|v=="--trust-fx");
    #[cfg(feature="mme-runtime")]
    let args=if trust_fx{&args[..args.len()-1]}else{args};

    #[cfg(all(mme_d3d9_compare, debug_assertions))]
    if args.first().is_some_and(|s| s == "--mme-d3d9-compare") {
        return mme_runtime::run(&args[1..]);
    }
    // Keep older Windows scripts working without offering an engine choice.
    #[cfg(all(any(windows, target_os="macos"), feature = "mme-runtime"))]
    if matches!(args.first().map(String::as_str), Some("--mme-render" | "--mme-portable")) {
        return mme_portable::run(&args[1..]);
    }
    if args == ["--version"] {
        println!("{}", desktop::product_version());
        return Ok(())
    }
    if args == ["--ae-worker"] {
        return export::ae_link::serve();
    }
    #[cfg(windows)]
    if args.first().is_some_and(|a|a=="--new-window") {
        ensure!(args.len()==2 && project::extension(Path::new(&args[1]))=="m3we",
            "M3WE --new-window PROJECT.m3we");
        return desktop::run(vec![args[1].clone().into()],0,false,None);
    }
    #[cfg(all(windows,not(m3we_ui_check)))]
    if args.len()==1 && desktop::explorer::forward(&args[0]) {
        return Ok(());
    }
    let mut opts = args;
    let mut theme = 0;
    let mut windowed = false;
    while let Some(arg) = opts.first() {
        match arg.as_str() {
            "--windowed" => windowed = true,
            "--dark" => theme = 1,
            "--light" => theme = 2,
            _ => break,
        }
        opts = &opts[1..];
    }
    let args = opts;
    if args.first().is_some_and(|s| s == "--toon") {
        ensure!(args.len() == 3, "M3WE --toon DIRECTORY SCENE");
        return desktop::run(vec![args[2].clone().into()], theme, windowed, Some(args[1].clone().into()));
    }
    if args.first().is_none_or(|s| !s.starts_with("--")) {
        return desktop::run(args.iter().map(Into::into).collect(), theme, windowed, None);
    }
    if args[0] == "--blank" {
        ensure!(args.len() == 2, "M3WE --blank NEW_FILE.m3we");
        let dest = Path::new(&args[1]);
        ensure!(
            !dest.try_exists()?,
            "新規の .m3we ファイル名を指定してください"
        );
        let scene = scene::new_project();
        return project::save(dest,&scene,Default::default());
    }
    if args[0] == "--mcp" {
        if args.len() != 1 {
            eprintln!("M3WE --mcp は単独で指定してください");
            std::process::exit(2);
        }
        return mcp::stdio();
    }
    if args[0] == "--inspect-preset" {
        ensure!(args.len() == 2, "M3WE --inspect-preset FILE");
        let report = presets::inspect_import(Path::new(&args[1]))?;
        let mut stdout = std::io::stdout().lock();
        writeln!(stdout, "{}", expression_check::ascii_json(report))?;
        return Ok(stdout.flush()?);
    }
    if args[0].eq_ignore_ascii_case("--help") {
        println!("M3WE --inspect-preset FILE.vmd|FILE.vpd|FILE.m3preset|presets.json");
        println!("M3WE --compare-skin SCENE FRAME");
        println!("M3WE --copy-pmd MODEL.pmd NEW.pmd ENGLISH_SLOT TEXT\nM3WE --credits SCENE NEW.txt");
        println!("ライブラリに保存せず、登録できる内容と対象外のトラックを JSON で表示します。");
        println!("M3WE [--dark | --light] [--windowed] --toon DIRECTORY SCENE");
        println!("M3WE --benchmark SCENE [DIRECTORY] [--start F] [--frames N] [--preview-fps 24|30|60|120|sync] [--composite on|off] [--soft-shadows|--dxr-shadows] [--reflections] [--capture-last] [--toon DIRECTORY]");
        println!("--capture-last を付けると計測終了時のプレビューを last-frame.png に保存します。画像の取得と保存は再生時間に含めません。");
        println!(
            "M3WE --list-expressions MODEL.pmd|MODEL.pmx\nM3WE --check-expressions MODEL [DIRECTORY] [--morph-indices A,O,BLINK,SMILE,BROW]\nM3WE --check-studiofaces MODEL [DIRECTORY] [--morph-indices A,O,BLINK,SMILE,BROW]"
        );
        println!(
            "--list-expressions は0始まりの番号を JSON で返します。--morph-indices は あ、お、まばたき、笑い、眉 の順に重複しない番号を5個指定してください。"
        );
        println!("表情の検証結果は result.json と check.txt、編集画面は expressions.png に保存します。--check-expressions では comparison.png も作成します。");
        println!("--benchmark は .m3we または .pmm を --start で指定した位置（既定は0 F）から再生し、result.json と timing.csv に記録します。--frames は長さを指定します。省略時は300 Fまたはシーン末尾までです。");
        println!("--composite で .m3we をコンポジット画面で計測します（描画は1920×1080）。on は保存した状態、off は全調整レイヤーを非表示にします。作品は変更しません。");
        println!("--soft-shadows は計測中だけ柔らかい影と地面の影を有効にします。");
        println!(
            "比較・計測結果は指定先または一時フォルダーの下に毎回新しいフォルダーを作って保存します。--benchmark は平均と各秒が30fps以上なら終了コード0、未達または実行失敗は1、引数の誤りは2です。"
        );
        println!(
            "M3WE --mcp\nM3WE --blank NEW_FILE.m3we\nM3WE --vmd SCENE NEW.vmd ACTOR_NUMBER|camera|output-camera [--assigned-only]\nM3WE --vpd SCENE NEW.vpd ACTOR_NUMBER FRAME\nM3WE --import-motion SCENE MOTION.vmd|POSE.vpd NEW.m3we ACTOR_NUMBER FRAME\nM3WE --pmm SCENE NEW.pmm\nM3WE --vac SCENE NEW.vac ACTOR_NUMBER FRAME"
        );
        println!("M3WE --pmm-copy SCENE ORIGINAL.pmm NEW.pmm");
        println!("M3WE --bake-gpu SCENE NEW_FILE.m3we START END");
        println!("--mcp は標準入出力で接続します。あらかじめ編集画面で接続を許可してください。");
        println!(
            "M3WE [--dark | --light] [--windowed] [SCENE ...]\n--inspect SCENE\n--dialogue SCENE NEW_FILE.m3we MODEL START DURATION READING\n--list-dialogue SCENE MODEL\n--export SCENE CONFIG.json DEST\n--preview SCENE CONFIG.json NEW.png [SAMPLE_INDEX] [MATTE_ACTOR | ground | ground-N | stage | models | shadow-N | map-NAME]\n--save-as SCENE NEW_FILE.m3we [--thumbnail]\n--render SCENE IMAGE.png [FRAME]\n--sequence SCENE NEW_DIR START END [--ae [--with-wav]]\n--bench SCENE [FRAMES]\n--ui-bench SCENE NEW_FILE.json [FRAMES] [--full-hd]"
        );
        #[cfg(all(any(windows, target_os="macos"), feature = "mme-runtime"))]
        {
            println!("{}", mme_portable::USAGE);
            #[cfg(all(mme_d3d9_compare, debug_assertions))]
            println!("{}", mme_runtime::USAGE);
            println!("--render、--sequence、--export、--preview の末尾に --trust-fx を付けると、確認済みの作品の FX を今回だけ実行します。");
            println!("{}",mme_portable::check::USAGE);
            println!("--mme-link PROJECT.m3we allow|revoke [SCENE_ID]  このコンピューターで AE からの FX 実行を許可・解除します。");
        }
        println!("--sequence の AE 連携で元の WAV をコピーする場合は --ae --with-wav を指定してください。");
        println!("--export で JSX のみを保存する場合は設定の ae と ae_data.scriptOnly を true にし、出力先に .jsx を指定してください。");
        if args.len() != 1 {
            std::process::exit(2);
        }
        return Ok(());
    }
    if matches!(
        args[0].to_ascii_lowercase().as_str(),
        "--check-expressions" | "--check-studiofaces" | "--list-expressions"
    ) {
        return expression_check::run(args);
    }
    if args[0].eq_ignore_ascii_case("--benchmark") {
        return desktop::benchmark(cli_arguments(playback_report::options(args)));
    }
    ensure!(args.len() >= 2, "M3WE --help");
    if args[0]=="--compare-skin"{
        ensure!(args.len()==3,"M3WE --compare-skin SCENE FRAME");
        return render::skin::compare(Path::new(&args[1]),args[2].parse()?)
    }
    if args[0]=="--credits"{
        ensure!(args.len()==3,"M3WE --credits SCENE NEW.txt");
        let doc=edit::Document::open(Path::new(&args[1]))?;
        return doc.write_credit(Path::new(&args[2]))
    }
    if args[0]=="--copy-pmd"{
        ensure!(args.len()==5,"M3WE --copy-pmd MODEL.pmd NEW.pmd ENGLISH_SLOT TEXT");
        use ui::pmd_panel::extension::Draft;
        let model=model::load(&project::local(Path::new(&args[1]),false)?)?;
        let mut copy=Draft::new(&model)?;
        let index=args[3].parse::<usize>()?;
        copy.set_english(index,args[4].clone())?;
        let path=copy.snapshot(&model)?.save(Path::new(&args[2]))?;
        let check=model::load(&path)?;
        let reread=Draft::new(&check)?;
        ensure!(reread.english.get(index).is_some_and(|label|label.text==args[4]),"英語表記を読み戻せませんでした");
        println!("PMD  {index}  {}   {} bodies   {} joints",reread.english[index].text,check.bodies.len(),check.joints.len());
        return Ok(())
    }
    if args[0] == "--ui-bench" {
        ensure!(
            args.len() >= 3
                && args[2].to_lowercase().ends_with(".json")
                && !Path::new(&args[2]).exists(),
            "計測結果の保存先に新しい.jsonを指定してください"
        );
        return desktop::measure_ui(
            args[1].clone().into(),args[2].clone().into(),
            args.get(3).filter(|s|s.as_str()!="--full-hd").map(|x|x.parse::<u32>())
                .transpose()?.unwrap_or(90).clamp(2,3600),
            args.iter().any(|arg| arg=="--full-hd"),
            theme,
        );
    }
    let file = Path::new(&args[1]);
    if matches!(args[0].as_str(), "--vmd" | "--vpd" | "--import-motion") {
        let add = args[0] == "--import-motion";
        let vmd = args[0] == "--vmd";
        let assigned = vmd && args.len() == 5 && args[4] == "--assigned-only";
        ensure!(
            args.len()
                == if add {
                    6
                } else if vmd {
                    4 + usize::from(assigned)
                } else {
                    5
                },
            "引数を確認してください。M3WE --help"
        );
        let dest = project::local(Path::new(&args[2 + usize::from(add)]), true)?;
        ensure!(
            !dest.try_exists()?,
            "出力先には新規ファイル名を指定してください"
        );
        let which = &args[3 + usize::from(add)];
        if vmd && matches!(which.as_str(), "camera" | "output-camera") {
            ensure!(!assigned, "--assigned-only はモデルの書き出し専用です");
            ensure!(
                dest.extension()
                    .is_some_and(|v| v.eq_ignore_ascii_case("vmd")),
                ".vmd を指定してください"
            );
            let d = edit::Document::open(file)?;
            if which == "output-camera" {
                if let Some(message) = camera_follow::vmd::dissolve_notice(&d.scene, d.english_ui) {
                    eprintln!("{message}");
                }
                let camera = camera_follow::vmd::CameraSnapshot::output(&d)?;
                return camera.write(&dest, &std::sync::atomic::AtomicBool::new(false), |_, _| {});
            }
            return d.export_camera_cli(&dest, &std::sync::atomic::AtomicBool::new(false));
        }
        let n = which.parse::<usize>()?;
        if vmd {
            use ui::assign::model_export::{Choice, Review};
            let mut d = edit::Document::open(file)?;
            ensure!((1..=d.scene.actors.len()).contains(&n), "モデル番号は 1 から指定してください");
            d.actor = n - 1;
            ensure!(project::extension(&dest) == "vmd", "モーションは .vmd 形式で保存してください");
            let reviewed = if assigned && let Some(mut review) = Review::open(&d)? {
                review.choose(Choice::All(false));
                Some(review.snapshot(&d)?)
            } else { None };
            if d.scene.actors[d.actor].accessory.iter().any(|k| k.parent.is_some()) {
                eprintln!("{}", crate::track::accessory_vmd_note(d.english_ui));
            }
            return app::file_queue::FileOutput::model_vmd(&d, reviewed)?.write(&dest);
        }
        let (mut scene, mut settings) = project::open(file)?;
        ensure!(
            (1..=scene.actors.len()).contains(&n),
            "モデル番号は 1 から指定してください"
        );
        let f = args.last().unwrap().parse::<u32>()?;
        if !add {
            ensure!(f <= scene.end, "フレームが範囲外です");
            return project::export_pose(&scene, n - 1, &dest, f);
        }
        let src = Path::new(&args[2]);
        ensure!(
            src.extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("vmd") || x.eq_ignore_ascii_case("vpd")),
            "VMD か VPD を指定してください"
        );
        let old = scene.end;
        project::import_at(&mut scene, n - 1, src, f)?;
        if let Some((_, end)) = settings.range.as_mut()
            && *end == old
        {
            *end = scene.end;
        }
        settings.cache = Default::default();
        settings.frame = f.min(scene.end);
        return project::save(&dest, &scene, settings);
    }
    if args[0] == "--vac" {
        ensure!(args.len() == 5, "--vac SCENE NEW.vac ACTOR_NUMBER FRAME");
        let (scene, _) = project::open(file)?;
        let n = args[3].parse::<usize>()?;
        ensure!(
            n > 0 && n <= scene.actors.len(),
            "1 から始まるオブジェクト番号を指定してください"
        );
        let f = args[4].parse::<u32>()?;
        ensure!(f <= scene.end, "フレームが範囲外です");
        return vac::save(Path::new(&args[2]), &scene, n - 1, f);
    }
    if args[0] == "--pmm-copy" || args[0] == "--pmm" {
        let copy = args[0] == "--pmm-copy";
        if copy {
            ensure!(args.len() == 4, "--pmm-copy SCENE ORIGINAL.pmm NEW.pmm");
        } else {
            ensure!(args.len() == 3, "--pmm SCENE NEW.pmm");
        }
        let mut doc = edit::Document::open(file)?;
        doc.english_ui = desktop::prefers_english();
        pmm_out::check_scene(&doc)?;
        let omitted = pmm_out::omissions(&doc);
        if let Some(note) = pmm_out::encoding_notice(&doc) {
            eprintln!("{note}");
        }
        if !omitted.is_empty() {
            if doc.english_ui {
                eprintln!("Changes on PMM export\n{}\nSave the project as .m3we to keep all settings.", omitted.join("\n"));
            } else {
                eprintln!("PMM に含まれない項目　{}。これらは .m3we で保存してください。", omitted.join("、"));
            }
        }
        return if copy {
            app::file_queue::FileOutput::copy_of(&doc, Path::new(&args[2]).to_owned())?.write(Path::new(&args[3]))
        } else {
            app::file_queue::FileOutput::snapshot(&doc, &app::Cmd::Pmm)?.write(Path::new(&args[2]))
        };
    }
    ensure!(matches!(args[0].as_str(), "--inspect" | "--export" | "--preview" | "--dialogue"
        | "--list-dialogue" | "--bake-gpu" | "--save-as" | "--sequence" | "--render" | "--bench"),
        "不明なコマンドです。M3WE --help で使えるコマンドを確認してください");
    let start = Instant::now();
    let (mut s, mut settings) = project::open(file)?;
    if matches!(args[0].as_str(),"--export"|"--preview"|"--render"|"--sequence") &&
       settings.book.as_ref().is_some_and(|b|b.meta.active==0) {
        let doc=edit::Document::from_open(file,s,settings)?;
        s=doc.scene;
        settings=project::Settings{job:doc.output,cache:doc.cache,work_ranges:doc.work_ranges,..Default::default()};
    }
    #[cfg(feature="mme-runtime")]
    if trust_fx {
        mme_portable::output::assign(&mut settings.job,|_|mme_portable::output::Access::Explicit);
    }
    let mut cache = settings.cache.clone();
    cache.validate(&s)?;
    println!(
        "{} actors, {} camera keys, {} F, {}x{}, read in {:.2?}",
        s.actors.len(),
        s.camera.len(),
        s.end,
        s.width,
        s.height,
        start.elapsed()
    );
    println!("shadow: {:?}", s.shadows.first());
    println!(
        "casters: {:?}",
        s.actors
            .iter()
            .filter(|a| a.accessory.first().is_some_and(|k| k.shadow))
            .map(|a| &a.model.name)
            .collect::<Vec<_>>()
    );
    for a in &s.actors {
        println!(
            "{}  vertices={}  bones={}  morphs={}  accessories={}  keys={}",
            a.model.name,
            a.model.vertices.len(),
            a.model.bones.len(),
            a.model.morphs.len(),
            a.accessory.len(),
            a.motion.bones.values().map(Vec::len).sum::<usize>()
        )
    }
    if args[0] == "--inspect" {
        if let Some(b)=&settings.book{
            let current=b.meta.names.get(&b.meta.active).unwrap_or(&b.meta.sequence);
            println!("Project: {} scenes, {} cuts, sequence={}, active={}",b.meta.names.len(),b.meta.edit.cuts.len(),b.meta.sequence,current);
            let spans=assembly::arrange(&b.meta.edit.cuts,|id|{
                if id==b.meta.active{Some(s.end)}else{b.parked.iter().find(|(k,_,_)|*k==id).map(|(_,d,_)|d.end)}
            })?;
            for span in spans{
                println!("  {}-{} F  {}  source={} F  length={}  dissolve={}  layers={}",
                    span.start,span.end(),b.meta.names[&span.cut.scene],span.offset,span.len,span.blend,span.cut.effects.layers.len());
            }
        }
        if let Some((a, b)) = cache.frozen() {
            println!("Physics bake: {} {}-{} F", if cache.gpu_frozen() {"GPU"} else {"CPU"}, a, b);
        }
        println!(
            "Editing: {} clips, {} lyric ranges, {} markers, {} model notes, {} source motions",
            settings.clips.len(),
            settings.lyrics.len(),
            settings.markers.len(),
            settings.credits.len(),
            settings.credit_sheet[2].lines().count()
        );
        for (i, actor) in s.actors.iter().enumerate() {
            if let Some(message) = actor.model.import_notice(false) {
                println!("Model {}   {message}", i + 1);
            }
            if !actor.model.comment.is_empty() || !actor.model.english_comment.is_empty() {
                println!(
                    "Model {} comments: {} JP chars, {} EN chars",
                    i + 1,
                    actor.model.comment.chars().count(),
                    actor.model.english_comment.chars().count()
                );
            }
        }
        return Ok(());
    }
    if matches!(args[0].as_str(), "--export" | "--preview") {
        ensure!(
            args.len() == 4 || args[0] == "--preview" && (5..=6).contains(&args.len()),
            "--export SCENE CONFIG.json DEST / --preview SCENE CONFIG.json NEW.png [SAMPLE_INDEX] [MATTE_ACTOR | ground | ground-N | stage | models | shadow-N | map-NAME]"
        );
        // CLI configurations override the authored project settings by field.
        // An explicit null clears an optional path. Arrays replace the whole list.
        fn merge(target: &mut serde_json::Value, from: serde_json::Value) {
            if let Some(a) = target.as_object_mut()
                && from.is_object()
            {
                if let serde_json::Value::Object(map) = from {
                    for (k, v) in map {
                        merge(a.entry(k).or_insert(serde_json::Value::Null), v);
                    }
                }
            } else {
                *target = from;
            }
        }
        let overrides: serde_json::Value = serde_json::from_slice(&std::fs::read(&args[2])?)?;
        ensure!(
            overrides.is_object(),
            "書き出し設定は JSON オブジェクトで指定してください"
        );
        let mut config = serde_json::to_value(&settings.job)?;
        let mute=overrides.get("audio").is_some_and(serde_json::Value::is_null);
        merge(&mut config, overrides);
        let mut job: export::Job = serde_json::from_value(config)?;
        job.reel=settings.job.reel.clone();
        #[cfg(feature="mme-runtime")]
        if trust_fx {job.fx_access=mme_portable::output::Access::Explicit;}
        job.detected_toon=settings.job.detected_toon.clone();
        job.omit_scene_audio=mute;
        if job.ae { job.ae_ranges = settings.work_ranges; }
        job.version = 0;
        if args[0] == "--preview" {
            let index = args
                .get(4)
                .map(|v| v.parse::<u32>())
                .transpose()?
                .unwrap_or(0);
            let layer=args.get(5).map(String::as_str);
            let map=layer.and_then(|v|v.strip_prefix("map-")).map(|name|job.maps.passes.iter().copied()
                .find(|m|m.name()==name).context("出力するマップが設定されていません")).transpose()?;
            let (matte,shadow) = match layer.filter(|_|map.is_none()){
                Some("ground")=>(None,Some(export::ShadowPass::Ground)),
                Some("stage")=>(None,Some(export::ShadowPass::Stage)),
                Some(value) if value.starts_with("ground-")=>{
                    let n=value[7..].parse::<usize>()?;
                    ensure!((1..=s.actors.len()).contains(&n),"モデル番号が範囲外です");
                    (None,Some(export::ShadowPass::GroundBy(n-1)))
                }
                Some("models")=>(None,Some(export::ShadowPass::Models)),
                Some(value) if value.starts_with("shadow-")=>{
                    let n=value[7..].parse::<usize>()?;
                    ensure!((1..=s.actors.len()).contains(&n),"モデル番号が範囲外です");
                    (None,Some(export::ShadowPass::Model(n-1)))
                }
                value=>(value.map(str::parse::<usize>).transpose()?,None)
            };
            ensure!(
                matte.is_none_or(|i| (1..=s.actors.len()).contains(&i)) && index < job.count(),
                "サンプル番号またはモデル番号が範囲外です"
            );
            return export::preview_file(
                &s,
                Path::new(&args[3]),
                &job,
                &mut cache,
                index,
                matte.map(|i| i - 1),
                shadow,map,
            );
        }
        return export::write_cached(&s, Path::new(&args[3]), &job, &mut cache, |i, n| {
            if i == n {
                println!("Exported {n} frames")
            }
            true
        });
    }
    if args[0] == "--dialogue" || args[0]=="--list-dialogue" {
        let mut d=edit::Document::from_open(file,s,settings)?;
        let listing=args[0]=="--list-dialogue";
        ensure!(args.len()==if listing{3}else{7},"M3WE --dialogue SCENE NEW_FILE.m3we MODEL START DURATION READING / --list-dialogue SCENE MODEL");
        let actor=args[if listing{2}else{3}].parse::<usize>()?;
        ensure!((1..=d.scene.actors.len()).contains(&actor),"モデル番号を1から指定してください");
        d.actor=actor-1;
        if !listing{
            let start=args[4].parse::<u32>()?;
            let end=start.saturating_add(args[5].parse()?);
            lip::studio::edit(&mut d,None,lip::studio::Control::Reading{text:args[6].clone(),start,end},[0,0])?;
            let dest=Path::new(&args[2]);
            ensure!(dest.extension().is_some_and(|e|e.eq_ignore_ascii_case("m3we")),"新しい .m3we ファイルを指定してください");
            d.save_snapshot_at((d.start,d.last),start)?.write_to(dest,project::SaveTarget::New)?;
        }
        println!("{}",lip::studio::data(&d));
        return Ok(())
    }
    if args[0] == "--bake-gpu" {
        ensure!(args.len() == 5, "--bake-gpu SCENE NEW_FILE.m3we START END");
        let dest = Path::new(&args[2]);
        ensure!(dest.extension().is_some_and(|e| e.eq_ignore_ascii_case("m3we")) && !dest.try_exists()?,
            "新しい .m3we ファイルを指定してください");
        let (first, last) = (args[3].parse()?, args[4].parse()?);
        let gpu = render::Renderer::new()?;
        let mut output = settings;
        let scene = ui::dynamics_panel::freeze_task::animation(&s);
        output.cache = gpu.gpu_baker().freeze(&scene, first, last, &output.job.physics, |_| true)?;
        project::snapshot(&s, output)?.write_to(dest, project::SaveTarget::New)?;
        println!("GPU physics {:?}: {first}-{last} F", gpu.backend);
        return Ok(());
    }
    if args[0] == "--save-as" {
        let thumbnail = args.len() == 4 && args[3] == "--thumbnail";
        ensure!(args.len() == 3 || thumbnail, "--save-as SCENE NEW_FILE.m3we [--thumbnail]");
        let dest = Path::new(&args[2]);
        ensure!(
            !dest.try_exists()?,
            "新しいプロジェクト名を指定してください"
        );
        if thumbnail {
            let mut doc = edit::Document::from_open(file, s, settings)?;
            let mut save = doc.save_snapshot()?;
            let image = project::thumbnail::render(&doc.scene, doc.output.clone(), &mut doc.cache, doc.frame)?;
            save.set_thumbnail(image);
            return save.write_to(dest,project::SaveTarget::New);
        }
        return project::save(dest, &s, settings);
    }
    if args[0] == "--sequence" {
        ensure!(args.len() >= 5, "--sequence SCENE NEW_DIR START END [--ae [--with-wav]]");
        let mut job = settings.job;
        job.version = 0;
        job.width = s.width;
        job.height = s.height;
        job.start = args[3].parse()?;
        job.end = args[4].parse()?;
        job.sequence = true;
        job.format = export::Format::Png;
        cli_arguments(sequence_options(&mut job, &args[5..]));
        if job.ae { job.ae_ranges = settings.work_ranges; }
        return export::write_cached(&s, Path::new(&args[2]), &job, &mut cache, |_, _| true);
    }
    ensure!(
        export::valid_output_size(u64::from(s.width), u64::from(s.height)),
        "出力サイズが大きすぎます"
    );
    if args[0] == "--render" {
        let path = Path::new(
            args.get(2)
                .ok_or_else(|| anyhow::anyhow!("PNGの保存先を指定してください"))?,
        );
        let f = args
            .get(3)
            .map(|x| x.parse::<u32>())
            .transpose()?
            .unwrap_or(0);
        let mut job = settings.job;
        job.version = 0;
        job.format = export::Format::Png;
        job.width = s.width;
        job.height = s.height;
        job.simulate_still = true;
        job.sequence = false;
        job.ae = false;
        job.start = f;
        job.end = f;
        job.mattes.clear();
        job.shadow_mattes=Default::default();
        job.maps=Default::default();
        return export::write_cached(&s, path, &job, &mut cache, |_, _| true);
    }
    let started = Instant::now();
    let mut r = render::Renderer::new()?;
    let ready = Instant::now();
    r.style = settings.job.style.clone();
    r.shared_toon = settings.job.toon_source();
    r.surfaces.clone_from(&settings.job.surfaces);
    r.draw_order.clone_from(&s.draw_order);
    r.upload(&s.actors.iter().map(|a| &a.model).collect::<Vec<_>>())?;
    ensure!(args[0] == "--bench", "コマンドを確認してください");
    println!("Renderer startup {:.2} ms ({:?} adapter {:.2}, device {:.2}), scene upload submitted {:.2} ms",
        (ready - started).as_secs_f64() * 1000., r.backend, r.adapter_time.as_secs_f64() * 1000.,
        r.device_time.as_secs_f64() * 1000., ready.elapsed().as_secs_f64() * 1000.);
    let count = args
        .get(2)
        .map(|x| x.parse::<u32>())
        .transpose()?
        .unwrap_or(90)
        .clamp(1, 10000);
    let mut t = Instant::now();
    for i in 0..=count {
        let at = (i % (s.end + 1)) as f32;
        let poses = cache.pose(&s, at, 0, &settings.job.physics, true, true);
        let _ = r.draw(
            &poses,
            &scene::view_with_pose(&s, at, &poses),
            s.width,
            s.height,
        )?;
        if i == 0 {
            println!("First render {:?}", t.elapsed());
            t = Instant::now();
        }
    }
    println!(
        "{} frames, {:.1} fps offscreen",
        count,
        count as f64 / t.elapsed().as_secs_f64()
    );
    Ok(())
}
fn main() {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    if let Err(e) = cli(&args) {
        eprintln!("{e:#}");
        std::process::exit(1)
    }
}
