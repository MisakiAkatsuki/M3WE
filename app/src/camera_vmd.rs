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

pub(crate) struct CameraSnapshot {
    data:Motion, scene:Scene, physics:physics::Options, cache:physics::Cache, version:u64, origin:Option<u32>,
}

impl CameraSnapshot {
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
        Ok(Some(Self{data,origin,scene:parenting::camera_snapshot(&d.scene),physics:d.physics.clone(),cache:d.cache.clone(),version:d.version}))
    }
    pub(crate) fn write(self,dest:&Path,stop:&AtomicBool,mut publish:impl FnMut(u32,u32))->Result<()>{
        CameraSource{scene:&self.scene,cache:self.cache,version:self.version,physics:&self.physics}
            .write(self.data,self.origin,dest,stop,|i,total,event|if matches!(event,Event::Pose){publish(i,total)})
    }
}

struct CameraSource<'a> {
    scene: &'a Scene,
    cache: physics::Cache,
    version: u64,
    physics: &'a physics::Options,
}

impl<'a> From<&'a Document> for CameraSource<'a> {
    fn from(d: &'a Document) -> Self {
        Self {
            scene: &d.scene,
            cache: d.cache.clone(),
            version: d.version,
            physics: &d.physics,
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
        if crate::target_camera::active(self.scene,self.scene.rig.camera) || source.iter().any(parenting::hooked) {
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
                selected,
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
