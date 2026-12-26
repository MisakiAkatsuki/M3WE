//! Render snapshots use only asset paths relative to the worker's private directory.
//! Ordinary projects keep their original reference and relinking behavior.
use super::*;

pub(crate) fn relative(name: &str) -> Result<&Path> {
    ensure!(
        name.len() <= 4096
            && !name.chars().any(char::is_control)
            && !name.contains(['\\', ':', '*', '?', '"', '<', '>', '|'])
            && name
                .split('/')
                .all(|s| !s.is_empty() && !s.ends_with(['.', ' ']))
            && matches!(
                name.split('/').next(),
                Some("Models" | "Textures" | "Backgrounds" | "Videos")
            )
            && name.contains('/'),
        "Invalid render asset path"
    );
    Ok(Path::new(name))
}

pub(crate) fn portable(path: &Path) -> Result<String> {
    let s = path.to_str().context("Invalid asset name")?;
    #[cfg(windows)]
    let s = &s.replace('\\', "/");
    relative(s)?;
    Ok(s.to_owned())
}

fn paths(doc: &mut Document, mut map: impl FnMut(&Path) -> Result<PathBuf>) -> Result<()> {
    let settings = &mut doc.settings;
    let job = &mut settings.job;
    ensure!(
        settings.source_folder.is_none()
            && settings.editor_view.is_none()
            && settings.pmm_view.origin.is_none()
            && job.audio.is_none(),
        "Unexpected external reference"
    );
    for actor in &mut doc.actors {
        ensure!(
            actor.texture_links.is_empty() && actor.builtin.is_none(),
            "External texture link"
        );
        actor.path = map(&actor.path)?;
    }
    for p in [&mut job.plate, &mut job.shared_toon].into_iter().flatten() {
        *p = map(p)?;
    }
    if let Some(still) = &mut job.still_plate {
        still.path = map(&still.path)?;
    }
    Ok(())
}

fn each(doc: &mut Document, mut visit: impl FnMut(&mut Document) -> Result<()>) -> Result<()> {
    visit(doc)?;
    if let Some(book) = &mut doc.assembly {
        for source in book.scenes.values_mut() {
            visit(source)?;
        }
    }
    Ok(())
}

pub(crate) fn prepare(doc: &EditorDoc) -> Result<(Vec<u8>, BTreeMap<PathBuf, PathBuf>)> {
    let mut copy = Collection::capture(doc, false)?;
    let main = &mut copy.snapshot.0;
    // A scene render does not include any other open scene. Only the
    // sequence needs other scenes, including both sides of a transition.
    if doc.is_sequence() {
        let book = main.assembly.as_mut().context("Missing sequence")?;
        let used: BTreeSet<_> = book.timeline.edit.cuts.iter().map(|c| c.scene).collect();
        book.timeline.last_scene = *used.first().context("Empty sequence")?;
        book.timeline.names.retain(|id, _| used.contains(id));
        book.scenes.retain(|id, _| used.contains(id));
    } else {
        main.assembly = None;
    }
    each(main, |s| {
        let settings = &mut s.settings;
        settings.source_folder = None;
        settings.thumbnail = None;
        settings.editor_view = None;
        settings.pmm_view.origin = None;
        settings.credits.clear();
        settings.credit_sheet = Default::default();
        let job = &mut settings.job;
        job.audio = None;
        job.offset = 0;
        if !job.use_plate && job.style.screen_mode != 3 {
            job.plate = None;
            job.still_plate = None;
        }
        Ok(())
    })?;
    let files = copy.plan(Path::new(""), true)?;
    let snapshot = &mut copy.snapshot.0;
    each(snapshot, |s| paths(s, |p| Ok(PathBuf::from(portable(p)?))))?;
    validate(snapshot)?;
    let data = encode_document(snapshot)?;
    ensure!(
        data.len() as u64 <= MAX_PROJECT,
        "Render snapshot too large"
    );
    Ok((data, files.sources))
}

pub(crate) fn open(data: &[u8], directory: &Path) -> Result<EditorDoc> {
    let root = local_path(directory, false, true)?;
    let mut doc = decode_document(data)?;
    // Bind every path before any project loader can probe the submitting machine.
    each(&mut doc, |s| {
        paths(s, |p| {
            let p = root.join(relative(p.to_str().context("Invalid render path")?)?);
            ensure!(p.try_exists()?, "Missing render asset: {}", p.display());
            Ok(p)
        })
    })?;
    let name = root.join("scene.m3we");
    let (scene, settings) = load_document(&name, &Default::default(), doc)?;
    EditorDoc::from_open(&name, scene, settings)
}
