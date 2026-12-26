use super::*;
use crate::project::collect::render_input;

fn plan() -> Plan {
    Plan {
        version: 1,
        first: 3,
        last: 13,
        chunk: 4,
        fps: 30,
        width: 480,
        height: 270,
    }
}

#[test]
fn split_is_inclusive_and_does_not_resample_saved_movie_rates() -> Result<()> {
    let p = plan();
    p.check()?;
    assert_eq!(p.tasks(), 3);
    assert_eq!(p.range(3, None)?, (3, 6));
    assert_eq!(p.range(7, None)?, (7, 10));
    assert_eq!(p.range(11, None)?, (11, 13));
    assert_eq!(p.range(13, Some(13))?, (13, 13));
    for (a, b) in [
        (2, None),
        (4, None),
        (14, None),
        (8, Some(7)),
        (7, Some(14)),
    ] {
        assert!(p.range(a, b).is_err());
    }
    assert!(Plan { chunk: 0, ..p }.check().is_err());
    let mut doc = Document::new(crate::scene::new_project(), None);
    for fps in [24, 60] {
        doc.output.fps = fps;
        let j = output(&doc, 3, 6)?;
        assert_eq!((j.fps, j.count(), j.at(&doc.scene, 3)), (30, 4, 6.0));
        assert_eq!(doc.output.fps, fps);
    }
    Ok(())
}

#[test]
fn portable_sequence_keeps_used_scenes_but_excludes_private_data() -> Result<()> {
    let mut doc = Document::new(crate::scene::new_project(), None);
    doc.output.audio = Some("not-on-worker.wav".into());
    doc.output_state.work_background.layer = Some(export::PlateLayer {
        path: "trace.png".into(),
        ..Default::default()
    });
    doc.credit_sheet[2] = "private note".to_owned();
    doc.ensure_book();
    let book = doc.book.as_mut().unwrap();
    book.meta.names.insert(2, "Unused".to_owned());
    let mut other = Document::new(crate::scene::new_project(), None);
    other.output.use_plate = true;
    other.output.plate = Some("unused.mp4".into());
    book.parked.insert(2, Box::new(other));
    let root = tempfile::tempdir()?;
    let file = root.path().join(package::NAME);
    doc.switch_slot(0)?;
    assert_eq!(package::write(&file, &doc, plan())?, 0);
    let (input, _) = package::Input::open(&file)?;
    let staged = input.stage(root.path())?;
    assert!(staged.is_sequence());
    let source = staged.scene_slot(1).unwrap();
    assert!(source.output.audio.is_none());
    assert!(source.output_state.work_background.layer.is_none());
    assert!(source.credit_sheet[2].is_empty());
    assert!(staged.scene_slot(2).is_none());
    assert!(doc.scene_slot(2).is_some());
    assert_eq!(doc.scene_slot(1).unwrap().credit_sheet[2], "private note");
    Ok(())
}

#[test]
fn output_retry_is_idempotent_and_protects_unrelated_files() -> Result<()> {
    let src = tempfile::tempdir()?;
    let dest = tempfile::tempdir()?;
    let file = |root: &tempfile::TempDir, i| root.path().join(format!("{i:06}.png"));
    for i in 3..=4 {
        fs::write(file(&src, i), [i])?;
    }
    fs::write(file(&dest, 4), b"other data")?;
    assert!(publish(src.path(), dest.path(), plan(), 3, 4).is_err());
    assert!(!file(&dest, 3).exists());
    assert_eq!(fs::read(file(&dest, 4))?, b"other data");
    let clean = tempfile::tempdir()?;
    fs::write(file(&clean, 4), [4])?;
    publish(src.path(), clean.path(), plan(), 3, 4)?;
    assert_eq!(fs::read(file(&clean, 3))?, [3]);
    assert!(file(&src, 4).exists());
    Ok(())
}

#[test]
fn jobs_use_deferred_submission_and_exclude_executable_from_attachments() -> Result<()> {
    for (exe, dir, os, cpu) in [
        (
            r"C:\Render tools\M3WE.exe",
            r"\\farm\jobs\shot 01",
            "windows",
            "x86_64",
        ),
        (
            "/Applications/M3WE.app/Contents/MacOS/M3WE",
            "/Volumes/Jobs/shot 01",
            "macos",
            "arm64",
        ),
    ] {
        let target = jobs::Workers {
            executable: exe.into(),
            root: dir.into(),
        };
        target.check()?;
        let tmp = tempfile::tempdir()?;
        let path = tmp.path();
        target.generate(path, path, plan())?;
        let classic = fs::read_to_string(path.join("deadline10/job_info.job"))?;
        assert!(classic.contains("InitialStatus=Suspended"));
        assert!(classic.contains("Frames=3-13\nChunkSize=4"));
        let plugin = fs::read_to_string(path.join("deadline10/plugin_info.job"))?;
        assert!(plugin.contains("<STARTFRAME> <ENDFRAME>") && plugin.contains(dir));
        let read = |name: &str| -> Result<serde_json::Value> {
            Ok(serde_json::from_slice(&fs::read(
                path.join("deadline-cloud").join(name),
            )?)?)
        };
        let cloud = read("template.json")?;
        let step = &cloud["steps"][0];
        let host = &step["hostRequirements"]["attributes"];
        assert_eq!(host[0]["anyOf"][0], os);
        assert_eq!(host[1]["anyOf"][0], cpu);
        assert_eq!(
            step["parameterSpace"]["taskParameterDefinitions"][0]["range"],
            "3-11:4"
        );
        let assets = read("asset_references.json")?;
        let inputs = &assets["assetReferences"]["inputs"];
        assert_eq!(inputs["filenames"].as_array().unwrap().len(), 1);
        assert_eq!(
            inputs["filenames"][0],
            jobs::text(&path.join(package::NAME))?
        );
        assert!(inputs["directories"].as_array().unwrap().is_empty());
    }
    Ok(())
}

#[test]
fn reject_escaping_paths_and_multiline_job_options() {
    for path in [
        "Models/../x",
        "Videos/C:/x",
        "/Models/x",
        "Models/a\\b",
        "Models//x",
        "Other/x",
    ] {
        assert!(render_input::relative(path).is_err(), "{path}");
    }
    for path in ["/root\nExtra=1", "/path/<STARTFRAME>", "/path/{{Param.X}}"] {
        assert!(
            jobs::Workers {
                executable: "/tool".into(),
                root: path.into()
            }
            .check()
            .is_err()
        );
    }
}
