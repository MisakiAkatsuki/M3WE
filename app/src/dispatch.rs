//! Offline render jobs for Deadline 10, AWS Deadline Cloud and other schedulers.
mod jobs;
mod package;
#[cfg(test)]
mod tests;

use crate::{edit::Document, export, project};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::Read,
    path::Path,
};

pub(crate) const USAGE: &str = "\
M3WE --dispatch SCENE NEW_DIR FIRST LAST [--chunk-size N] [--executable FILE] [--worker-root DIR]
M3WE --render-task SCENE.m3job OUTPUT_DIR FIRST [LAST]
PNG, 30 fps. Both frame numbers are inclusive. Default chunk size: 10.
Creates local job files only. No submission or upload.";

#[derive(Clone, Copy, Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
struct Plan {
    version: u32,
    first: u32,
    last: u32,
    chunk: u32,
    fps: u32,
    width: u32,
    height: u32,
}

impl Plan {
    fn check(self) -> Result<()> {
        ensure!(
            self.version == 1 && self.fps == 30,
            "Unsupported M3WE render job"
        );
        ensure!(
            self.first <= self.last && self.last <= crate::assembly::LIMIT,
            "The range must be inclusive and within 0..=1000000"
        );
        ensure!(
            (1..=crate::assembly::LIMIT + 1).contains(&self.chunk),
            "Invalid chunk size"
        );
        ensure!(
            export::valid_output_size(self.width.into(), self.height.into()),
            "Invalid output size"
        );
        Ok(())
    }
    fn tasks(self) -> u32 {
        (self.last - self.first + 1).div_ceil(self.chunk)
    }
    fn digits(self) -> usize {
        self.last.to_string().len().max(6)
    }

    fn range(self, first: u32, last: Option<u32>) -> Result<(u32, u32)> {
        ensure!(
            (self.first..=self.last).contains(&first),
            "Task starts outside the job"
        );
        let last = if let Some(last) = last {
            ensure!(
                (first..=self.last).contains(&last),
                "Task ends outside the job"
            );
            last
        } else {
            ensure!(
                (first - self.first) % self.chunk == 0,
                "Expected the first frame of a chunk, or specify both endpoints"
            );
            (first + self.chunk - 1).min(self.last)
        };
        Ok((first, last))
    }
}

// Keep the animation clock in scene frames. Movie settings such as 24/60 fps
// must not change frame numbering between two independently scheduled tasks.
fn output(doc: &Document, first: u32, last: u32) -> Result<export::Job> {
    let mut job = doc.output.clone();
    job.width = doc.scene.width;
    job.height = doc.scene.height;
    job.version = 0;
    job.start = first;
    job.end = last;
    job.fps = 30;
    job.sequence = true;
    job.format = export::Format::Png;
    job.ae = false;
    job.audio = None;
    job.offset = 0;
    job.mattes.clear();
    job.shadow_mattes = Default::default();
    job.maps = Default::default();
    job.check(&doc.scene)?;
    Ok(job)
}

fn prepare(args: &[String]) -> Result<()> {
    ensure!(args.len() >= 5 && args[5..].len() % 2 == 0, "{USAGE}");
    let src = Path::new(&args[1]);
    ensure!(
        matches!(project::extension(src).as_str(), "m3we" | "pmm"),
        "Expected a saved M3WE or PMM project"
    );
    let dir = std::path::absolute(&args[2])?;
    ensure!(
        !dir.try_exists()?,
        "Choose a new job folder: {}",
        dir.display()
    );
    let parent = dir.parent().context("Choose a new job folder")?;
    let (first, last) = (args[3].parse()?, args[4].parse()?);
    let mut chunk = 10;
    let mut workers = jobs::Workers {
        executable: jobs::text(&std::env::current_exe()?)?.to_owned(),
        root: jobs::text(&dir)?.to_owned(),
    };
    let mut seen = std::collections::HashSet::new();
    for pair in args[5..].chunks_exact(2) {
        ensure!(seen.insert(&pair[0]), "Duplicate option: {}", pair[0]);
        match pair[0].as_str() {
            "--chunk-size" => chunk = pair[1].parse()?,
            "--executable" => workers.executable = pair[1].clone(),
            "--worker-root" => workers.root = pair[1].clone(),
            other => bail!("Unknown option: {other}\n{USAGE}"),
        }
    }
    workers.check()?;
    let doc = Document::open(src)?;
    let plan = Plan {
        version: 1,
        first,
        last,
        chunk,
        fps: 30,
        width: doc.scene.width,
        height: doc.scene.height,
    };
    plan.check()?;
    output(&doc, first, last)?;
    let scratch = tempfile::Builder::new()
        .prefix(".m3we-job-")
        .tempdir_in(parent)?;
    fs::create_dir(scratch.path().join("frames"))?;
    workers.generate(scratch.path(), &dir, plan)?;
    let count = package::write(&scratch.path().join(package::NAME), &doc, plan)?;
    project::publish_new(scratch.path(), &dir)?;
    println!(
        "Created {} tasks for frames {first}-{last}, {}x{}, {count} assets: {}",
        plan.tasks(),
        plan.width,
        plan.height,
        dir.display()
    );
    Ok(())
}

fn identical(src: &Path, dest: &Path) -> Result<bool> {
    let meta = fs::symlink_metadata(dest)?;
    let size = src.metadata()?.len();
    if !meta.is_file() || meta.len() != size {
        return Ok(false);
    }
    let mut a = File::open(src)?;
    let mut b = File::open(dest)?;
    let (mut x, mut y) = (vec![0; 65536], vec![0; 65536]);
    let mut left = size;
    while left > 0 {
        let n = left.min(x.len() as u64) as usize;
        a.read_exact(&mut x[..n])?;
        b.read_exact(&mut y[..n])?;
        if x[..n] != y[..n] {
            return Ok(false);
        }
        left -= n as u64;
    }
    Ok(true)
}

fn publish(path: &Path, root: &Path, plan: Plan, first: u32, last: u32) -> Result<()> {
    let src_digits = last.to_string().len().max(6);
    let digits = plan.digits();
    let mut pending = Vec::new();
    // Preflight every destination before publishing the first image. A task
    // retry can accept its identical completed frames, never a different image.
    for n in first..=last {
        let src = path.join(format!("{n:0src_digits$}.png"));
        let dest = root.join(format!("{n:0digits$}.png"));
        ensure!(src.is_file(), "Missing frame {n}");
        if dest.try_exists()? {
            ensure!(
                identical(&src, &dest)?,
                "Conflicting output: {}",
                dest.display()
            );
        } else {
            pending.push((src, dest));
        }
    }
    for (src, dest) in pending {
        if let Err(e) = project::publish_new(&src, &dest) {
            // Another worker may have finished the same frame in the meantime.
            if !dest.try_exists()? || !identical(&src, &dest)? {
                return Err(e).with_context(|| format!("Cannot publish {}", dest.display()));
            }
        }
    }
    Ok(())
}

fn task(args: &[String]) -> Result<()> {
    ensure!((4..=5).contains(&args.len()), "{USAGE}");
    let (input, plan) = package::Input::open(Path::new(&args[1]))?;
    let (first, last) = plan.range(
        args[3].parse()?,
        args.get(4).map(|s| s.parse()).transpose()?,
    )?;
    let dest = std::path::absolute(&args[2])?;
    ensure!(
        !dest.try_exists()? || dest.is_dir(),
        "Expected an output directory"
    );
    let local = tempfile::Builder::new().prefix("m3we-input-").tempdir()?;
    let mut doc = input.stage(local.path())?;
    ensure!(
        (plan.width, plan.height) == (doc.scene.width, doc.scene.height)
            && plan.last <= doc.scene.end,
        "Job does not match the packaged scene"
    );
    let job = output(&doc, first, last)?;
    fs::create_dir_all(&dest)?;
    let scratch = tempfile::Builder::new()
        .prefix(".m3we-task-")
        .tempdir_in(&dest)?;
    let frames = scratch.path().join("frames");
    let mut sent = 0;
    println!("Rendering {first}-{last} F");
    export::write_cached(&doc.scene, &frames, &job, &mut doc.cache, |done, total| {
        let percent = (done * 100 / total.max(1)).min(99);
        if percent > sent {
            println!("Progress: {percent}%\nopenjd_progress: {percent}");
            sent = percent;
        }
        true
    })?;
    publish(&frames, &dest, plan, first, last)?;
    println!("Progress: 100%\nopenjd_progress: 100");
    Ok(())
}

pub(crate) fn run(args: &[String]) -> Result<()> {
    if args.len() == 2 && args[1] == "--help" {
        println!("{USAGE}");
        return Ok(());
    }
    if args[0] == "--dispatch" {
        prepare(args)
    } else {
        task(args)
    }
}
