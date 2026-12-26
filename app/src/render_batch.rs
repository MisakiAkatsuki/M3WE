//! A sequence, an AE package, or a movie and its passes form a single delivery.
//! Keep the final names free on cancellation. Never delete an existing destination.
use anyhow::{Context, Result, ensure};
use std::path::{Component, Path, PathBuf};

pub(super) struct Batch {
    workspace: tempfile::TempDir,
    destination: PathBuf,
    entries: Vec<PathBuf>,
    pub output: PathBuf,
}

impl Batch {
    pub fn new(target: &Path, passes: &[PathBuf]) -> Result<Self> {
        let target = std::path::absolute(target)?;
        let destination = target
            .parent()
            .context("保存先を確認してください")?
            .to_owned();
        let workspace = tempfile::Builder::new()
            .prefix(".m3we-")
            .tempdir_in(&destination)
            .context("保存先に一時フォルダーを作成できません")?;
        let output = workspace
            .path()
            .join(target.file_name().context("ファイル名を確認してください")?);
        let mut batch = Self {
            workspace,
            destination,
            entries: vec![],
            output,
        };
        // Pass paths can be adjacent files, adjacent folders, or inside the main
        // package. Publish each direct child exactly once, main output last.
        for path in passes {
            let staged = batch.staged(path)?;
            let root = staged
                .strip_prefix(batch.workspace.path())?
                .iter()
                .next()
                .context("マット保存先が不正です")?;
            let entry = batch.destination.join(root);
            if entry != target && !batch.entries.contains(&entry) {
                batch.entries.push(entry);
            }
        }
        batch.entries.push(target);
        Ok(batch)
    }

    pub fn staged(&self, path: &Path) -> Result<PathBuf> {
        let path = std::path::absolute(path)?;
        let relative = path.strip_prefix(&self.destination)?;
        ensure!(
            relative
                .components()
                .all(|c| matches!(c, Component::Normal(_))),
            "マット保存先が不正です"
        );
        Ok(self.workspace.path().join(relative))
    }

    pub fn publish(self) -> Result<()> {
        let parts = self
            .entries
            .iter()
            .map(|dest| {
                let src = self.staged(dest)?;
                ensure!(
                    src.try_exists()?,
                    "書き出しが完了していません ({})",
                    dest.display()
                );
                ensure!(
                    !dest.try_exists()?,
                    "出力先が既に存在します ({})",
                    dest.display()
                );
                Ok((src, dest))
            })
            .collect::<Result<Vec<_>>>()?;
        for (index, (src, dest)) in parts.iter().enumerate() {
            if let Err(error) = crate::project::publish_new(src, dest) {
                // Exclusive moves also cover a race after the preflight check.
                for (tmp, published) in parts[..index].iter().rev() {
                    crate::project::publish_new(published, tmp).with_context(|| {
                        format!(
                            "一部の出力が残りました。保存先を確認してください ({})",
                            published.display()
                        )
                    })?;
                }
                return Err(error).with_context(|| format!("保存できません ({})", dest.display()));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn cancelled_sequence_can_retry_without_touching_siblings() -> Result<()> {
        let root = tempfile::tempdir()?;
        let dest = root.path().join("動画");
        let image = dest.join("maps/normal/000001.png");
        let other = root.path().join("動画2");
        fs::write(&other, b"keep")?;
        for cancel in [true, false] {
            let batch = Batch::new(&dest, std::slice::from_ref(&image))?;
            let part = batch.staged(&image)?;
            fs::create_dir_all(part.parent().unwrap())?;
            fs::write(part, b"image")?;
            assert!(!dest.exists());
            if !cancel {
                batch.publish()?;
            }
        }
        assert_eq!(fs::read(image)?, b"image");
        assert_eq!(fs::read(other)?, b"keep");
        assert_eq!(root.path().read_dir()?.count(), 2);
        Ok(())
    }

    #[test]
    fn existing_pass_created_during_export_survives() -> Result<()> {
        let root = tempfile::tempdir()?;
        let movie = root.path().join("movie.mov");
        let map = root.path().join("movie_maps/normal/000001.png");
        let batch = Batch::new(&movie, std::slice::from_ref(&map))?;
        fs::write(&batch.output, b"movie")?;
        let pass = batch.staged(&map)?;
        fs::create_dir_all(pass.parent().unwrap())?;
        fs::write(pass, b"frame")?;
        fs::create_dir_all(map.parent().unwrap())?;
        fs::write(&map, b"user")?;
        assert!(batch.publish().is_err());
        assert_eq!(fs::read(map)?, b"user");
        assert!(!movie.exists());
        assert_eq!(root.path().read_dir()?.count(), 1);
        Ok(())
    }
}
