//! A single job attachment holds a render snapshot and its explicit dependencies.
use super::{Document, Plan};
use crate::{export::space::Space, project::collect::render_input};
use anyhow::{Context, Result, ensure};
use std::{
    fs::{self, File},
    io::{self, BufReader, BufWriter, Read, Write},
    path::Path,
};
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

pub(super) const NAME: &str = "scene.m3job";
const META: &str = "range.json";
const SCENE: &str = "scene.m3we";
const MAX_ASSETS: usize = 100_000;

pub(super) fn write(path: &Path, doc: &Document, plan: Plan) -> Result<usize> {
    let (scene, assets) = render_input::prepare(doc)?;
    let count = assets.len();
    ensure!(count <= MAX_ASSETS, "Too many render assets");
    let size = assets.values().try_fold(scene.len() as u64, |sum, file| {
        Ok::<_, io::Error>(sum.saturating_add(file.metadata()?.len()))
    })?;
    Space::new(path.parent(), size, size, false).check(true)?;
    let mut zip = ZipWriter::new(BufWriter::new(File::create_new(path)?));
    let opt = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    zip.start_file(META, opt)?;
    serde_json::to_writer(&mut zip, &plan)?;
    zip.start_file(SCENE, opt)?;
    zip.write_all(&scene)?;
    drop(scene);
    for (relative, src) in assets {
        let name = render_input::portable(&relative)?;
        let mut input = File::open(&src).with_context(|| src.display().to_string())?;
        let before = input.metadata()?;
        zip.start_file(name, opt.large_file(before.len() >= u32::MAX as u64))?;
        let copied = io::copy(&mut input, &mut zip)?;
        let after = input.metadata()?;
        ensure!(
            copied == before.len()
                && copied == after.len()
                && before.modified().ok() == after.modified().ok(),
            "File changed during packaging: {}",
            src.display()
        );
    }
    zip.finish()?.flush()?;
    Ok(count)
}

pub(super) struct Input(ZipArchive<BufReader<File>>);

impl Input {
    pub(super) fn open(path: &Path) -> Result<(Self, Plan)> {
        let file = File::open(path).with_context(|| path.display().to_string())?;
        let size = file.metadata()?.len();
        let mut zip = ZipArchive::new(BufReader::new(file))?;
        ensure!(
            (2..=MAX_ASSETS + 2).contains(&zip.len())
                && zip.name_for_index(0) == Some(META)
                && zip.name_for_index(1) == Some(SCENE)
                && !zip.has_overlapping_files()?,
            "Invalid M3WE render package"
        );
        let mut total = 0u64;
        for i in 0..zip.len() {
            let f = zip.by_index_raw(i)?;
            ensure!(
                f.is_file()
                    && !f.encrypted()
                    && f.compression() == CompressionMethod::Stored
                    && f.size() == f.compressed_size(),
                "Unexpected render package entry"
            );
            if i >= 2 {
                render_input::relative(f.name())?;
            }
            total = total
                .checked_add(f.size())
                .context("Invalid entry length")?;
        }
        ensure!(
            total <= size
                && zip.by_index_raw(0)?.size() <= 4096
                && zip.by_index_raw(1)?.size() <= 256 << 20,
            "Invalid job size"
        );
        let plan: Plan = serde_json::from_reader(zip.by_index(0)?)?;
        plan.check()?;
        Ok((Self(zip), plan))
    }

    pub(super) fn stage(mut self, root: &Path) -> Result<Document> {
        let zip = &mut self.0;
        let bytes = u64::try_from(zip.decompressed_size().context("Unknown input size")?)?;
        Space::new(Some(root), bytes, bytes, false).check(true)?;
        let mut scene = Vec::new();
        zip.by_index(1)?.read_to_end(&mut scene)?;
        for i in 2..zip.len() {
            let mut f = zip.by_index(i)?;
            let dest = root.join(render_input::relative(f.name())?);
            fs::create_dir_all(dest.parent().context("Missing asset directory")?)?;
            let mut file = BufWriter::new(
                File::create_new(&dest).with_context(|| format!("Cannot stage {}", f.name()))?,
            );
            let n = io::copy(&mut f, &mut file)?;
            ensure!(n == f.size(), "Incomplete asset: {}", f.name());
            file.flush()?;
        }
        drop(self);
        render_input::open(&scene, root)
    }
}
