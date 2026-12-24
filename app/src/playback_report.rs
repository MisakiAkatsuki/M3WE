//! Command-line playback measurements made by the editor's live preview.
use crate::{app::Stats, project};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    fs::File,
    io::{BufWriter, Write},
    path::{Path, PathBuf},
};

const DEFAULT_FRAMES: u32 = 300;

pub(crate) fn fresh_folder(parent: Option<&str>, kind: &str) -> Result<PathBuf> {
    let parent = parent.map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    if project::local(&parent.join("result.json"), true).is_err() {
        let target = project::local(&parent, true)?;
        ensure!(
            !target.try_exists()?,
            "保存先にはフォルダーを指定してください"
        );
        std::fs::create_dir(target)?;
    }
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_nanos();
    let folder = project::local(
        &parent.join(format!("M3WE-{kind}-{}-{nonce:x}", std::process::id())),
        true,
    )?;
    std::fs::create_dir(&folder)?;
    Ok(folder)
}

/// System-wide load in the benchmark only. Keep a short list of busy
/// intervals so an idle run isn't mistaken for a scheduling improvement.
#[derive(Default)]
struct CpuSamples {
    last: Option<(f64, u64, u64)>,
    busy: Vec<[f64; 3]>,
}

impl CpuSamples {
    #[cfg(windows)]
    fn observe(&mut self, at: f64) {
        use windows::Win32::{Foundation::FILETIME, System::Threading::GetSystemTimes};
        if self.last.is_some_and(|(s, _, _)| at - s < 0.040) {
            return;
        }
        let (mut idle, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
        // SAFETY: the three independent output slots are live for this call.
        if unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) }.is_err() {
            return;
        }
        let ticks = |t: FILETIME| u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime);
        let total = ticks(kernel) + ticks(user); // kernel includes idle
        let idle = ticks(idle);
        if let Some((start, base, rest)) = self.last.replace((at, total, idle))
            && total > base && idle >= rest && idle - rest <= total - base
        {
            let fraction = 1. - (idle - rest) as f64 / (total - base) as f64;
            if fraction >= 0.7 && self.busy.len() < 32 {
                self.busy.push([start, at, fraction]);
            }
        }
    }
}

/// Timed only by a live benchmark. Split scheduling delays from time in
/// the solver and vertex passes. These are wall times, including preemption.
#[derive(Clone, Copy, Debug, Default, serde::Serialize)]
pub(crate) struct PoseTiming {
    pub(crate) dispatch_ms: f64,
    pub(crate) rig_ms: f64,
    pub(crate) skin_ms: f64,
    pub(crate) return_ms: f64,
}

impl PoseTiming {
    fn elapsed(&self) -> f64 {
        self.dispatch_ms + self.rig_ms + self.skin_ms + self.return_ms
    }
}

/// Capture only the longest gap between two distinct viewport images. A held
/// video frame may span several editor callbacks. Keep their costs together.
#[derive(Default)]
pub(crate) struct PreviewIntervals {
    pub(crate) first_s: Option<f64>,
    pub(crate) updates: usize,
    frame: Option<f32>,
    last_s: f64,
    draw_at_last: (f64, f64),
    current: Gap,
    worst: Option<Gap>,
    over_budget: usize,
    refresh_s: Option<f64>,
    observed_refresh_s: Option<f64>,
    paced_callbacks: usize,
    deferred_callbacks: usize,
    callbacks_s: Vec<f64>,
    system: CpuSamples,
    pub(crate) priority_frames: usize,
    slow_poses: Vec<(f32, PoseTiming)>,
}

#[derive(Default)]
struct Gap {
    from: f32,
    to: f32,
    ms: f64,
    callbacks: usize,
    editor_ms: f64,
    advance_ms: f64,
    draw_ms: f64,
    wait_ms: f64,
    pose: Option<PoseTiming>,
}

impl PreviewIntervals {
    pub(crate) fn new(initial: Option<f32>) -> Self {
        Self {
            frame: initial,
            ..Default::default()
        }
    }

    pub(crate) fn observe_refresh(
        &mut self, at: f64, refresh: Option<f64>, measured: Option<f64>, changed: bool,
    ) {
        self.refresh_s = refresh;
        self.observed_refresh_s = measured;
        self.paced_callbacks += usize::from(measured.is_some());
        self.deferred_callbacks += usize::from(changed);
        if self.callbacks_s.len() < 720 {
            self.callbacks_s.push(at);
        }
    }

    pub(crate) fn record_pose(&mut self, frame: f32, timing: PoseTiming) {
        if self.current.pose.is_none_or(|p| timing.elapsed() > p.elapsed()) {
            self.current.pose = Some(timing);
        }
        // Retain the first few slow samples so that a stall on the next
        // callback isn't mistaken for the original delay.
        if timing.elapsed() > 1000. / 60. && self.slow_poses.len() < 8 {
            self.slow_poses.push((frame, timing));
        }
    }

    pub(crate) fn observe(
        &mut self,
        frame: Option<f32>,
        elapsed_s: f64,
        editor_ms: f64,
        advance_ms: f64,
        draw_totals_ms: (f64, f64),
    ) {
        #[cfg(windows)]
        self.system.observe(elapsed_s);
        self.current.callbacks += 1;
        self.current.editor_ms += editor_ms;
        self.current.advance_ms += advance_ms;
        let Some(frame) = frame else { return };
        if self.frame == Some(frame) {
            return;
        }
        let mut gap = std::mem::take(&mut self.current);
        if let Some(previous) = self.frame
            && self.updates > 0
        {
            gap.ms = (elapsed_s - self.last_s) * 1000.;
            self.over_budget += usize::from(gap.ms > 1000. / 30.);
            if self.worst.as_ref().is_none_or(|worst| gap.ms > worst.ms) {
                gap.from = previous;
                gap.to = frame;
                gap.draw_ms = draw_totals_ms.0 - self.draw_at_last.0;
                gap.wait_ms = draw_totals_ms.1 - self.draw_at_last.1;
                self.worst = Some(gap);
            }
        }
        self.first_s.get_or_insert(elapsed_s);
        self.updates += 1;
        self.frame = Some(frame);
        self.last_s = elapsed_s;
        self.draw_at_last = draw_totals_ms;
    }

    pub(crate) fn report(&self) -> Value {
        json!({
            "over_33ms": self.over_budget,
            "refresh_s": self.refresh_s, "observed_refresh_s": self.observed_refresh_s,
            "paced_callbacks": self.paced_callbacks, "deferred_callbacks": self.deferred_callbacks,
            "callbacks_s": self.callbacks_s,
            "busy_cpu": self.system.busy,
            "priority_frames": self.priority_frames,
            "slow_poses": self.slow_poses.iter().map(|(frame, pose)| {
                json!({"frame": frame, "timing": pose})
            }).collect::<Vec<_>>(),
            "longest": self.worst.as_ref().map(|gap| json!({
                "from_frame": gap.from, "to_frame": gap.to, "gap_ms": gap.ms,
                "callbacks": gap.callbacks, "editor_ms": gap.editor_ms,
                "advance_ms": gap.advance_ms, "draw_ms": gap.draw_ms,
                "wait_for_map_ms": gap.wait_ms, "longest_pose": gap.pose,
            })),
        })
    }
}

#[test]
fn preview_intervals_exclude_startup_and_count_held_frames_once() {
    let mut tracker = PreviewIntervals::new(Some(0.));
    tracker.observe(Some(0.), 0.1, 2., 1., (3., 2.));
    tracker.observe(Some(0.5), 0.2, 8., 1., (9., 4.));
    assert_eq!(tracker.updates, 1);
    assert!(tracker.report()["longest"].is_null());
    tracker.observe(None, 0.21, 1., 0., (9., 4.));
    tracker.record_pose(0.5, PoseTiming { rig_ms: 1., ..Default::default() });
    tracker.observe(Some(0.5), 0.24, 2., 1., (9., 4.));
    tracker.record_pose(2., PoseTiming { skin_ms: 2., ..Default::default() });
    tracker.observe(Some(2.), 0.25, 8., 1., (15., 7.));
    tracker.observe(Some(2.5), 0.266, 6., 1., (19., 8.));
    let data = tracker.report();
    assert_eq!(tracker.updates, 3);
    assert_eq!(data["over_33ms"], 1);
    let worst = &data["longest"];
    assert_eq!(worst["callbacks"], 3);
    assert_eq!(worst["from_frame"], 0.5);
    assert_eq!(worst["to_frame"], 2.);
    assert_eq!(worst["editor_ms"], 11.);
    assert_eq!(worst["draw_ms"], 6.);
    assert_eq!(worst["wait_for_map_ms"], 3.);
    assert_eq!(worst["longest_pose"]["skin_ms"], 2.);
    assert_eq!(data["slow_poses"], json!([]));
    for i in 1..=12 {
        tracker.record_pose(i as f32, PoseTiming { dispatch_ms: 21., ..Default::default() });
    }
    let report = tracker.report();
    let slow = report["slow_poses"].as_array().unwrap();
    assert_eq!(slow.len(), 8);
    assert_eq!(slow[0]["frame"], 1.);
}
#[cfg(test)]
fn hash_pose(poses: &[crate::scene::Pose], hash: &mut impl std::hash::Hasher) {
    for p in poses {
        for xyz in p.positions.iter().chain(&p.normals).chain(&p.joints) {
            for v in xyz.to_array() { hash.write_u32(v.to_bits()); }
        }
        hash.write_u32(p.opacity.to_bits());
    }
}

/// A fixed sequence, independent of the desktop refresh rate. Hash samples
/// outside the timed region to catch a faster but incomplete pose evaluation.
#[cfg(test)]
#[test]
#[ignore = "set M3WE_TEST_SCENE to a local animated scene"]
fn profile_pose_stages() -> Result<()> {
    use std::{hash::{Hasher, DefaultHasher}, time::Instant};
    let file = PathBuf::from(std::env::var_os("M3WE_TEST_SCENE").context("M3WE_TEST_SCENE")?);
    let (s, options) = project::open(&file)?;
    let count = s.end.min(120) * 2;
    ensure!(count > 0 && !s.actors.is_empty(), "計測する動きがありません");
    let models = s.actors.iter().filter(|a| a.accessory.is_empty());
    println!("models (vertices, bodies): {:?}", models.map(|a| (a.model.vertices.len(), a.model.bodies.len())).collect::<Vec<_>>());
    let mut digest = None;
    // Compare the two scheduling paths in the same process. Alternate
    // order to avoid systematically giving one path the warmer cache.
    let multi = crate::scene::parallel_meshes(&s);
    for (pass, grouped) in [(1, true), (1, false), (2, false), (2, true), (3, true), (3, false)] {
        if !grouped && !multi {
            continue;
        }
        let mut hash = DefaultHasher::new();
        let mut cache = options.cache.clone();
        let mut times = Vec::with_capacity(count as usize);
        for h in 0..=count {
            let f = h as f32 * 0.5;
            let t = Instant::now();
            cache.prepare_viewport(&s, f, 1, &options.job.physics, true);
            let mut evaluate = || {
                let rig = cache.rigs(&s, f, 1, &options.job.physics, true, false);
                (Instant::now(), cache.playback_meshes.skin(&s, f, rig, 1))
            };
            let (skin_started, mut meshes) = if grouped {
                crate::scene::evaluate_frame(&s, evaluate)
            } else {
                evaluate()
            };
            let end = Instant::now();
            if h > 0 {
                times.push([skin_started - t, end - skin_started, end - t]);
            }
            if h % 29 == 0 || h == count {
                hash_pose(&meshes, &mut hash);
            }
            cache.playback_meshes.recycle(1, &mut meshes);
        }
        let result = hash.finish();
        assert_eq!(*digest.get_or_insert(result), result);
        let metrics = [0, 1, 2].map(|i| {
            times.sort_unstable_by_key(|v| v[i]);
            let mean = times.iter().map(|v| v[i].as_nanos()).sum::<u128>() / times.len() as u128;
            (mean / 1000, times[(times.len()-1)*95/100][i].as_micros())
        });
        println!("run {pass} grouped={grouped}: {count} poses, (mean, p95) us rig/skin/total {metrics:?}, hash {result:016x}");
    }
    Ok(())
}

/// Simulate a ruler drag with physics visible while the transport is paused.
/// Time the first visit, then seeking both ways over the last three seconds.
#[cfg(test)]
#[test]
#[ignore = "set M3WE_TEST_SCENE to a model or scene with live physics"]
fn profile_ruler_seeks() -> Result<()> {
    use std::{hash::{DefaultHasher, Hasher}, time::Instant};
    let file = PathBuf::from(std::env::var_os("M3WE_TEST_SCENE").context("M3WE_TEST_SCENE")?);
    let mut d = crate::edit::Document::open(&file)?;
    ensure!(d.scene.end >= 150 && !d.scene.actors.is_empty());
    d.physics.mode = crate::physics::Mode::Always;
    let mut previous = None;
    for _ in 0..3 {
        d.cache.reset();
        let mut hash = DefaultHasher::new();
        let mut sample = |frame| {
            let begin = Instant::now();
            d.ruler_seek(frame);
            let mut pose = d.viewport_pose(frame as f32, false, "", 1.);
            let elapsed = begin.elapsed().as_micros();
            if frame % 11 == 0 || frame == 149 {
                hash_pose(&pose, &mut hash);
            }
            d.cache.playback_meshes.recycle(d.version, &mut pose);
            elapsed
        };
        sample(0);
        let jump = sample(150);
        let mut back: Vec<_> = (60..150).rev().map(&mut sample).collect();
        let mut next: Vec<_> = (61..=150).map(&mut sample).collect();
        back.sort_unstable();
        next.sort_unstable();
        let digest = hash.finish();
        assert_eq!(*previous.get_or_insert(digest), digest);
        let stats = |v: &[u128]| (v.iter().sum::<u128>() / 90, v[84], v[89]);
        println!("jump {jump} us, (mean,p95,max) us back {:?} forward {:?}, hash {digest:016x}",
            stats(&back), stats(&next));
    }
    Ok(())
}

pub(crate) struct Options {
    pub preview_hz: u32,
    pub composite: Option<bool>,
    pub scene: PathBuf,
    pub directory: PathBuf,
    pub frames: u32,
    pub start: u32,
    pub soft_shadows: bool,
    pub reflections:bool,
    pub dxr_shadows:bool,
    pub capture_last: bool,
    pub explicit_frames: bool,
    pub toon: Option<PathBuf>,
}

fn argument(value: &str) -> bool {
    !value.trim().is_empty() && !value.starts_with("--")
}

pub(crate) fn options(args: &[String]) -> Result<Options> {
    let [command, source, rest @ ..] = args else {
        bail!("--benchmark に計測する .m3we または .pmm ファイルを指定してください")
    };
    let source = Path::new(source);
    ensure!(
        command.eq_ignore_ascii_case("--benchmark")
            && source
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("pmm") || e.eq_ignore_ascii_case("m3we")),
        "--benchmark に計測する .m3we または .pmm ファイルを指定してください"
    );
    let scene = project::local(source, false)?;
    let mut parent = None;
    let mut count = None;
    let mut start = None;
    let mut preview_hz = None;
    let mut composite = None;
    let mut soft_shadows = false;
    let mut reflections=false;
    let mut dxr_shadows=false;
    let mut capture_last = false;
    let mut toon = None;
    let mut remaining = rest.iter().map(String::as_str);
    while let Some(option) = remaining.next() {
        if option.eq_ignore_ascii_case("--frames") {
            ensure!(count.is_none(), "--frames の指定が重複しています");
            let n = remaining
                .next()
                .and_then(|s| s.trim().parse::<i32>().ok())
                .filter(|n| *n > 0)
                .context("--frames は1以上の整数で指定してください")?;
            count = Some(n as u32);
        } else if option.eq_ignore_ascii_case("--start") {
            ensure!(start.is_none(), "--start の指定が重複しています");
            start = Some(remaining.next().and_then(|s| s.trim().parse::<u32>().ok())
                .context("--start は0以上の整数で指定してください")?);
        } else if option.eq_ignore_ascii_case("--preview-fps") {
            ensure!(preview_hz.is_none(), "--preview-fps の指定が重複しています");
            preview_hz = Some(match remaining.next() {
                Some("sync") => crate::edit::MONITOR_SYNC,
                Some("24") => 24, Some("30") => 30, Some("60") => 60, Some("120") => 120,
                _ => bail!("--preview-fps は 24、30、60、120、sync から指定してください"),
            });
        } else if option.eq_ignore_ascii_case("--composite") {
            ensure!(composite.is_none(), "--composite の指定が重複しています");
            ensure!(source.extension().is_some_and(|e| e.eq_ignore_ascii_case("m3we")),
                "--composite には調整レイヤーを保存した .m3we ファイルを指定してください");
            composite = Some(match remaining.next() {
                Some("on") => true,
                Some("off") => false,
                _ => bail!("--composite は on または off を指定してください"),
            });
        } else if option.eq_ignore_ascii_case("--dxr-shadows") {
            ensure!(!dxr_shadows,"--dxr-shadows の指定が重複しています");
            dxr_shadows=true;
        } else if option.eq_ignore_ascii_case("--reflections") {
            ensure!(!reflections,"--reflections の指定が重複しています");
            reflections=true;
        } else if option.eq_ignore_ascii_case("--soft-shadows") {
            ensure!(!soft_shadows, "--soft-shadows の指定が重複しています");
            soft_shadows = true;
        } else if option.eq_ignore_ascii_case("--capture-last") {
            ensure!(!capture_last, "--capture-last の指定が重複しています");
            capture_last = true;
        } else if option.eq_ignore_ascii_case("--toon") {
            ensure!(toon.is_none(), "--toon の指定が重複しています");
            let raw = remaining
                .next()
                .filter(|s| argument(s))
                .context("--toon に共通トゥーンのフォルダーを指定してください")?;
            toon = Some(project::toon_dir(&std::path::absolute(raw)?)?);
        } else if parent.is_none() && argument(option) {
            parent = Some(option);
        } else {
            bail!("--benchmark の追加引数を確認してください「{option}」");
        }
    }
    // Validate before fresh_folder probes existence. A path for an output file
    // checks all parent components, including reparse points and drive type.
    if let Some(raw) = parent {
        let path = Path::new(raw);
        if project::local(&path.join("result.json"), true).is_err() {
            let new_dir = project::local(path, true)?;
            ensure!(
                !new_dir.try_exists()?,
                "出力先にはフォルダーを指定してください"
            );
        }
    }
    ensure!(!soft_shadows||!dxr_shadows,"影の方式は1つだけ指定してください");
    Ok(Options {
        composite,
        dxr_shadows,
        preview_hz: preview_hz.unwrap_or(crate::edit::MONITOR_SYNC),
        scene,
        directory: fresh_folder(parent, "benchmark")?,
        frames: count.unwrap_or(DEFAULT_FRAMES),
        explicit_frames: count.is_some(),
        start: start.unwrap_or(0),
        soft_shadows,
        reflections,
        capture_last,
        toon,
    })
}

struct Playback {
    shown: usize,
    seconds: Vec<usize>,
    duration_ms: f64,
    fps: f64,
    max_interval_ms: f64,
    over_budget: usize,
    first_motion_ms: Option<f64>,
    passed: bool,
}

fn summarize(stats: &Stats) -> Result<Playback> {
    let times = &stats.timestamps;
    let frames = &stats.sample_frames;
    ensure!(
        !times.is_empty() && times.len() == frames.len() && times.len() == stats.sample_costs.len(),
        "表示フレームと計測時刻を対応付けられません"
    );
    ensure!(
        times.iter().all(|&t| t.is_finite() && t >= 0.)
            && times.windows(2).all(|w| w[0] <= w[1])
            && frames.iter().all(|&f| f.is_finite() && f >= 0.),
        "計測時刻または表示フレームが不正です"
    );
    let duration = times[times.len() - 1];
    ensure!(duration > 0., "再生時間を取得できません");
    let mut seconds = vec![0usize; duration.floor() as usize];
    let mut shown = 0;
    let mut first_motion_ms = None;
    // The initial pose (also when starting mid-scene) contributes a timing
    // sample but is not a moving frame.
    for (&frame, &time) in frames.iter().zip(times) {
        if frame > frames[0] {
            first_motion_ms.get_or_insert(time * 1000.);
            shown += 1;
            if let Some(count) = seconds.get_mut(time.floor() as usize) {
                *count += 1;
            }
        }
    }
    let mut max_interval_ms = 0.0f64;
    let mut over_budget = 0;
    // The button-to-first-sample delay is not an inter-frame interval.
    for pair in times.windows(2) {
        let ms = (pair[1] - pair[0]) * 1000.;
        max_interval_ms = max_interval_ms.max(ms);
        if ms > 1000. / 30. {
            over_budget += 1;
        }
    }
    let fps = shown as f64 / duration;
    let passed = frames[frames.len() - 1] >= frames[0] + stats.frames as f32
        && fps >= 30.
        && seconds.iter().all(|&count| count >= 30);
    Ok(Playback {
        shown,
        seconds,
        duration_ms: duration * 1000.,
        fps,
        max_interval_ms,
        over_budget,
        first_motion_ms,
        passed,
    })
}

/// The CLI reads 'passed' after the window closes. A missed frame budget is
/// a valid measurement and must not prevent the results from being saved.
pub(crate) fn write(dir: &Path, stats: &Stats, metrics: &Value) -> Result<()> {
    let data = summarize(stats)?;
    let first = stats.sample_frames[0];
    let last = stats.sample_frames[stats.sample_frames.len() - 1];
    let result = json!({
        "frames": stats.frames,
        "startFrame": first,
        "endFrame": last,
        "shown": data.shown,
        "fps": data.fps,
        "perSecond": data.seconds,
        "durationMs": data.duration_ms,
        "maxIntervalMs": data.max_interval_ms,
        "overBudgetCount": data.over_budget,
        "playHandlerMs": stats.handler_ms,
        "firstMotionMs": data.first_motion_ms,
        "stopHandlerMs": metrics["stopHandlerMs"],
        "pixelWidth": metrics["image_pixels"][0],
        "pixelHeight": metrics["image_pixels"][1],
        "rate": metrics["preview_hz"],
        "modernShadows": metrics["modernShadows"],
        "modernDynamics": metrics["modern"],
        "meanCpuMs": stats.sample_costs.iter().sum::<f64>() / stats.sample_costs.len() as f64,
        "passed": data.passed,
        "m3we": metrics,
    });
    let json_bytes = serde_json::to_vec_pretty(&result)?;
    let summary = project::local(&dir.join("result.json"), true)?;
    let timing = project::local(&dir.join("timing.csv"), true)?;
    let log = project::local(&dir.join("check.txt"), true)?;
    for path in [&summary, &timing, &log] {
        ensure!(
            !path.try_exists()?,
            "既存の計測結果は上書きしません。別の出力先を指定してください ({})",
            path.display()
        );
    }
    let mut csv = BufWriter::new(File::create_new(timing)?);
    writeln!(csv, "frame,ms,cpu")?;
    for ((&frame, &seconds), &cost) in stats
        .sample_frames
        .iter()
        .zip(&stats.timestamps)
        .zip(&stats.sample_costs)
    {
        writeln!(csv, "{frame},{:.3},{cost:.3}", seconds * 1000.)?;
    }
    csv.flush()?;
    csv.get_ref().sync_all()?;
    let mut check = File::create_new(log)?;
    writeln!(
        check,
        "M3WE preview, frames={}, rate={}, preview={}x{}",
        stats.frames, result["rate"], result["pixelWidth"], result["pixelHeight"]
    )?;
    writeln!(
        check,
        "shown={}, first={first}, last={last}, duration={:.2}ms, fps={:.2}, per second={}",
        data.shown,
        data.duration_ms,
        data.fps,
        data.seconds
            .iter()
            .map(usize::to_string)
            .collect::<Vec<_>>()
            .join(",")
    )?;
    writeln!(
        check,
        "Play handler {:.2} ms, first moving preview {} ms, stop handler {} ms",
        stats.handler_ms, result["firstMotionMs"], result["stopHandlerMs"]
    )?;
    writeln!(
        check,
        "maxIntervalMs={:.3}, overBudgetCount={}, passed={}",
        data.max_interval_ms, data.over_budget, data.passed
    )?;
    writeln!(
        check,
        "Timing starts at Play and records preview submissions to the native display. \
         CPU measures host elapsed time up to submission, including animation and rendering commands. Display scanout and GPU completion are not measured. \
         M3WE callback statistics are included in result.json under m3we."
    )?;
    check.sync_all()?;
    // Write the completion artifact last, after the detailed files succeeded.
    let mut output = File::create_new(summary)?;
    output.write_all(&json_bytes)?;
    output.sync_all()?;
    Ok(())
}
