//! VMD camera baking shares the export panel and cancellation mechanism.
//! Simple tracks and local-space exports use the file queue without baking.
use crate::{

    edit::Document,
    export::progress::Event,
    motion::{self, Motion, Scene},
    parenting, physics, project,

    transfer,
};
use anyhow::{Context, Result, ensure};
use std::{
    io::Write,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

// The full export carries no key filter. Only a selection passes authored
// camera keys into the sampler. Both forms preserve the supplied lighting.
fn full_motion(scene: &Scene) -> Result<Motion> {
    if !scene.lights.is_empty() { scene.require_vmd_light()?; }
    ensure!(
        crate::target_camera::active(scene,scene.rig.camera) || !scene.camera.is_empty() || !scene.lights.is_empty() || !scene.shadows.is_empty(),
        "カメラ、ライトまたはセルフ影のキーを登録してください"
    );
    Ok(Motion {
        name: "カメラ・照明".into(),
        lights: scene.lights.clone(),
        shadows: scene.shadows.clone(),
        ..Default::default()
    })
}

pub(crate) fn dissolve_notice(scene: &Scene, en: bool) -> Option<&'static str> {
    scene.rig.dissolves.keys().any(|&f| scene.rig.dissolve_span(f, scene.end) > 0).then_some(
        if en { "A VMD camera track cannot blend two views. Each dissolve will become a cut at the camera switch frame." }
        else { "VMDでは2台のカメラの映像を重ねられません。ディゾルブの箇所は、カメラの切り替えフレームで次の構図に切り替わります。" })
}

pub(crate) struct CameraSnapshot {
    data:Motion, scene:Scene, physics:physics::Options, cache:physics::Cache, version:u64, origin:Option<u32>,
    output: bool,
}

impl CameraSnapshot {
    pub(crate) fn output(d: &Document) -> Result<Self> {
        ensure!(!d.is_sequence(), if d.english_ui { "Open a scene to export its cameras." }
            else { "カメラを書き出すシーンを開いてください。" });
        ensure!(d.scene.end <= 180_000, if d.english_ui { "Combined camera export supports up to frame 180,000." }
            else { "カメラを統合して書き出せるのは180,000 Fまでです。" });
        let data = Motion { name: "カメラ・照明".into(), ..Default::default() };
        Ok(Self::capture(d, data, None, true))
    }

    fn capture(d: &Document, data: Motion, origin: Option<u32>, output: bool) -> Self {
        Self { data, origin, output, scene: parenting::camera_snapshot(&d.scene),
            physics: d.physics.clone(), cache: d.cache.clone(), version: d.version }
    }

    pub(crate) fn new(d:&Document,selection:bool)->Result<Option<Self>>{
        let rigged=crate::target_camera::active(&d.scene,d.scene.rig.camera);
        if d.camera_vmd_local(selection)||(!rigged&&!d.scene.camera.iter().any(parenting::hooked)){return Ok(None)}
        let from_zero=if selection {
            let (scene,reset,_)=transfer::selection_options(d)?;
            if !scene{return Ok(None)}
            reset
        } else {false};
        let data=if selection{
            let keys=transfer::selected(d,true,false,false)?;
            if keys.camera.is_empty()||(!rigged&&!keys.camera.iter().any(parenting::hooked)){return Ok(None)}
            keys
        }else{ full_motion(&d.scene)? };
        let origin=if from_zero{transfer::first_key(&data)}else{None};
        Ok(Some(Self::capture(d, data, origin, false)))
    }
    pub(crate) fn write(self,dest:&Path,stop:&AtomicBool,mut publish:impl FnMut(u32,u32))->Result<()>{
        CameraSource{scene:&self.scene,cache:self.cache,version:self.version,physics:&self.physics,output:self.output}
            .write(self.data,self.origin,dest,stop,|i,total,event|if matches!(event,Event::Pose){publish(i,total)})
    }
}

struct CameraSource<'a> {
    scene: &'a Scene,
    cache: physics::Cache,
    version: u64,
    physics: &'a physics::Options,
    output: bool,
}

impl<'a> From<&'a Document> for CameraSource<'a> {
    fn from(d: &'a Document) -> Self {
        Self {
            scene: &d.scene,
            cache: d.cache.clone(),
            version: d.version,
            physics: &d.physics,
            output: false,
        }
    }
}

impl CameraSource<'_> {
    fn write(
        self,
        mut data: Motion,
        origin: Option<u32>,
        path: &Path,
        stop: &AtomicBool,
        mut publish: impl FnMut(u32, u32, Event<'_>),
    ) -> Result<()> {
        let running = || !stop.load(Ordering::Relaxed);
        ensure!(running(), "カメラの追従変換を中止しました");
        let selected = (!data.camera.is_empty()).then_some(data.camera.as_slice());
        let source = selected.unwrap_or(&self.scene.camera);
        let mut total = 1;
        if self.output || crate::target_camera::active(self.scene,self.scene.rig.camera) || source.iter().any(parenting::hooked) {
            let to = data.camera.last().map_or(self.scene.end, |key| key.frame);
            ensure!(
                to <= self.scene.end && to <= 180_000,
                "カメラの追従を変換できるのは180,000 Fまでです"
            );
            total = to + 1;
            let mut prior = None;
            data.camera = parenting::sample_camera(
                self.scene,
                self.cache,
                self.version,
                self.physics,
                0..=to,
                if self.output { parenting::CameraSamples::Output } else { parenting::CameraSamples::Edited(selected) },
                |frame| {
                    if !running() {
                        return false;
                    }
                    let percent = frame * 100 / total;
                    if prior != Some(percent) || frame == to {
                        publish(frame, total, Event::Pose);
                        prior = Some(percent);
                    }
                    running()
                },
            )?;
        } else {
            // An unmounted camera keeps authored curves even on a long scene.
            publish(0, total, Event::Pose);
            if selected.is_none() {
                data.camera.clone_from(&self.scene.camera);
            }
        }
        if let Some(at) = origin {
            transfer::rebase(&mut data, at);
        }
        ensure!(running(), "カメラの追従変換を中止しました");
        let bytes = motion::encode_vmd(&data)?;
        publish(total, total, Event::Finishing);
        save_new(path, &bytes, stop)?;
        publish(total, total, Event::Complete);
        Ok(())
    }
}

impl Document {
    pub(crate) fn export_camera_cli(&self, path: &Path, stop: &AtomicBool) -> Result<()> {
        let mut last = None;
        CameraSource::from(self).write(
            full_motion(&self.scene)?,
            None,
            path,
            stop,
            |i, total, event| {
                let percent = match event {
                    Event::Pose => i * 100 / total,
                    Event::Complete => 100,
                    _ => return,
                };
                if last != Some(percent / 10) {
                    let _ = writeln!(
                        std::io::stderr().lock(),
                        "Camera VMD  {percent:>3}%  ({i}/{total})"
                    );
                    last = Some(percent / 10);
                }
            },
        )
    }
}

pub(crate) fn save_new(path: &Path, data: &[u8], stop: &AtomicBool) -> Result<()> {
    let cancelled = || stop.load(Ordering::Relaxed);
    ensure!(!cancelled(), "VMDの書き出しを中止しました");
    let path = project::local(path, true)?;
    // No output is opened during simulation. An existing or newly occupied
    // destination must never be truncated or enter this writer's cleanup.
    let mut file = std::fs::File::create_new(&path)
        .context("新規 VMD を作成できません。別の名前を指定してください")?;
    let result = (|| -> Result<()> {
        for chunk in data.chunks(1024 * 1024) {
            ensure!(!cancelled(), "VMDの書き出しを中止しました");
            file.write_all(chunk)?;
        }
        file.sync_all()?;
        ensure!(!cancelled(), "VMDの書き出しを中止しました");
        Ok(())
    })();
    drop(file);
    if result.is_err() {
        std::fs::remove_file(&path).with_context(|| {
            format!("未完了の VMD を削除できませんでした（{}）", path.display())
        })?;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        time::{SystemTime, UNIX_EPOCH},
    };

    #[test]
    fn camera_vmd_output_switches_tracks_with_mounts_targets_and_legacy_views() -> Result<()> {
        use crate::{focus::Focus, scene, target_camera::TargetCamera};
        use glam::Vec3;
        let mut s = crate::test_scene::scene();
        let wrist = s.actors[0].model.bones.iter().position(|b| b.name == "左手首").unwrap();
        let mut mounted = s.camera[0].clone();
        mounted.parent = Some((0, wrist));
        mounted.mount.offset = Vec3::X;
        mounted.fov = 26.75;
        let mut parallel = s.camera[0].clone();
        parallel.perspective = false;
        parallel.mmd_ortho = false;
        s.rig.cameras.extend([vec![mounted], s.camera.clone(), vec![parallel]]);
        s.rig.targets.insert(2, TargetCamera {
            enabled: true,
            focus: Focus::Bone { actor: 0, bone: "左手首".into() },
            offset: [0., 1., 0.],
        });
        s.rig.cuts.extend([(15, 1), (32, 2), (60, 3), (100, 0)]);
        s.rig.dissolves.insert(32, 8);
        s.activate_camera(2);
        let mut d = Document::new(s, None);
        d.follow.vmd_local = true;
        assert!(dissolve_notice(&d.scene, false).is_some());
        let path = std::env::temp_dir().join(format!("M3WE-output-{}.vmd", project::guid()?));
        let stop = AtomicBool::new(false);
        let job = CameraSnapshot::output(&d)?;
        let mut progress = Vec::new();
        job.write(&path, &stop, |f, n| progress.push((f, n)))?;
        let result = motion::load_vmd(&path)?;
        fs::remove_file(&path)?;
        assert_eq!(progress.last(), Some(&(120, 121)));
        assert_eq!(result.camera.len(), 121);
        assert!(result.lights.is_empty() && result.shadows.is_empty());
        for (f, k) in result.camera.iter().enumerate() {
            let pose = scene::pose(&d.scene, f as f32);
            let c = scene::view_with_pose(&d.scene, f as f32, &pose);
            assert_eq!(k.frame, f as u32);
            assert_eq!(k.perspective, c.perspective);
            assert_eq!(k.fov, c.fov.round());
            assert!(k.target.abs_diff_eq(c.target, 1e-4), "target at {f}");
            assert!(scene::rotate(k.rotation).dot(scene::rotate(c.rotation)).abs() > 0.99999, "rotation at {f}");
            let distance = if c.perspective { c.distance } else {
                c.distance * c.aspect * 2. * (c.fov.to_radians() / 2.).tan()
            };
            assert!((distance - k.distance).abs() < 1e-4, "distance at {f}");
        }
        assert_ne!(result.camera[15].target, result.camera[31].target);
        assert_ne!(result.camera[32].target, result.camera[59].target);
        assert_eq!(d.scene.rig.camera, 2);
        assert_eq!(d.scene.rig.cuts.len(), 4);
        Ok(())
    }

    #[test]
    fn camera_vmd_output_cancels_before_publish_and_obeys_current_ortho_width() -> Result<()> {
        let mut d = Document::new(crate::test_scene::scene(), None);
        d.scene.camera[0].perspective = false;
        d.scene.camera[0].mmd_ortho = true;
        d.scene.end = 5;
        assert!(dissolve_notice(&d.scene, true).is_none());
        let path = std::env::temp_dir().join(format!("M3WE-output-{}.vmd", project::guid()?));
        let stop = AtomicBool::new(false);
        let job = CameraSnapshot::output(&d)?;
        let result = job.write(&path, &stop, |frame, _| {
            if frame == 2 { stop.store(true, Ordering::Relaxed); }
        });
        assert!(result.is_err() && !path.try_exists()?);
        stop.store(false, Ordering::Relaxed);
        let job = CameraSnapshot::output(&d)?;
        let width = d.scene.camera[0].distance;
        d.scene.camera[0].distance = -1.;
        job.write(&path, &stop, |_, _| {})?;
        let result = motion::load_vmd(&path)?;
        fs::remove_file(&path)?;
        assert_eq!(result.camera.len(), 6);
        assert!(result.camera.iter().all(|k| k.distance == width && !k.perspective));
        d.scene.end = 180_001;
        assert!(CameraSnapshot::output(&d).is_err());
        Ok(())
    }

    #[test]
    fn camera_vmd_cancellation_and_exclusive_cli_save() -> Result<()> {
        let dir = std::env::temp_dir().join(format!(
            "M3WE-camera-vmd-{}-{}",
            std::process::id(),
            SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
        ));
        fs::create_dir(&dir)?;
        let path = dir.join("camera.vmd");
        let mut scene = crate::scene::blank();
        scene.end = 3;
        scene.camera.push(motion::CameraKey {
            target: glam::Vec3::X,
            distance: -32.,
            fov: 40.,
            mount: motion::CameraMount {
                offset: glam::Vec3::X * 2.,
                ..Default::default()
            },
            curves: [crate::scene::LINE; 6],
            ..Default::default()
        });
        let mut d = Document::new(scene, None);
        let stop = AtomicBool::new(false);
        let mut seen = vec![];
        let stopped = CameraSource::from(&d).write(
            full_motion(&d.scene)?,
            None,
            &path,
            &stop,
            |f, _, event| {
                if matches!(event, Event::Pose) {
                    seen.push(f);
                    if f == 1 {
                        stop.store(true, Ordering::Relaxed)
                    }
                }
            },
        );
        assert!(stopped.is_err() && !path.try_exists()?);
        assert_eq!(seen, [0, 1]);
        stop.store(false, Ordering::Relaxed);
        // The CLI always exports evaluated positions, even if the editor
        // requested local-space values in this tab.
        d.follow.vmd_local = true;
        d.export_camera_cli(&path, &stop)?;
        let output = motion::load_vmd(&path)?;
        assert_eq!(output.camera.len(), 4);
        assert!(output.camera.iter().all(|k| k.target.x == 3.));
        let bytes = fs::read(&path)?;
        assert!(save_new(&path, b"replacement", &stop).is_err());
        assert_eq!(fs::read(&path)?, bytes);
        fs::remove_file(path)?;
        fs::remove_dir(dir)?;
        Ok(())
    }
}
