//! Material assignments used by OFFSCREENRENDERTARGET's main_default.
//! Access is limited to the same approved local root as the invoking FX.
use super::*;
use std::collections::BTreeMap;

#[derive(Clone, Default)]
pub(super) enum Slots {
    #[default]
    None,
    All,
    Some(Vec<usize>),
}
impl Slots {
    pub(super) fn contains(&self, slot: usize) -> bool {
        match self {
            Self::None => false,
            Self::All => true,
            Self::Some(v) => v.binary_search(&slot).is_ok(),
        }
    }
}
#[derive(Default)]
pub(super) struct Assignment {
    base: String,
    slots: BTreeMap<usize, String>,
}
impl Assignment {
    pub(super) fn parse(bytes: &[u8]) -> Result<Self> {
        let text = compiler::text(bytes)?;
        let mut result = Self::default();
        let mut effect = false;
        let mut found = false;
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with([';', '#']) {
                continue;
            }
            if line.starts_with('[') {
                effect = line.eq_ignore_ascii_case("[Effect]");
                found |= effect;
                continue;
            }
            if !effect {
                continue;
            }
            let Some((name, value)) = line.split_once('=') else {
                continue;
            };
            let key = name.trim().to_ascii_lowercase();
            let v = value.trim().trim_matches('"').trim();
            ensure!(
                !v.contains('\0'),
                "EMDの材質指定を確認してください"
            );
            if key == "obj" {
                result.base = v.to_owned();
            } else if let Some(number) = key.strip_prefix("obj[").and_then(|k| k.strip_suffix(']'))
            {
                let i = number
                    .trim()
                    .parse::<usize>()
                    .context("EMDの材質番号を確認してください")?;
                result.slots.insert(i, v.to_owned());
            }
        }
        ensure!(found, "EMDの Effect セクションがありません");
        Ok(result)
    }

    pub(super) fn load(model: &Path, root: &Path, slang: &compiler::Slang) -> Result<Option<Self>> {
        let file = model.with_extension("emd");
        if !file.is_file() {
            return Ok(None);
        }
        let file = local(&file)?;
        ensure!(
            file.starts_with(root) && file.is_file(),
            "EMDをFXの参照範囲内に置いてください"
        );
        let bytes = fs::read(&file)?;
        slang.identify(&file, &bytes)?;
        Ok(Some(
            Self::parse(&bytes).with_context(|| format!("EMD {}", file.display()))?,
        ))
    }

    // Group by path first. Reading an overridden default or an unused
    // material can request files the model never draws.
    pub(super) fn partition(
        &self,
        model: &Path,
        root: &Path,
        materials: &[crate::model::Material],
    ) -> Result<Vec<(Option<PathBuf>, Slots)>> {
        let mut by_name = BTreeMap::<&str, Vec<usize>>::new();
        for (i, m) in materials.iter().enumerate() {
            if m.count == 0 {
                continue;
            }
            let name = self.slots.get(&i).unwrap_or(&self.base);
            if !name.eq_ignore_ascii_case("hide") {
                by_name.entry(name).or_default().push(i);
            }
        }
        let mut groups = Vec::new();
        for (name, slots) in by_name {
            let path = if name.is_empty() || name.eq_ignore_ascii_case("none") {
                None
            } else {
                let clean = name.replace('\\', "/");
                let p = Path::new(&clean);
                ensure!(
                    !clean.contains("$(")
                        && !clean.starts_with("//")
                        && !clean
                            .split('/')
                            .any(|s| s.contains(':') && !s.ends_with(':')),
                    "EMDの参照先を確認してください"
                );
                let parent = model
                    .parent()
                    .context("モデルフォルダーを確認してください")?;
                let path = if p.is_absolute() {
                    p.to_owned()
                } else {
                    ensure!(
                        !clean.contains(':') && !clean.starts_with('/'),
                        "EMDの参照先を確認してください"
                    );
                    parent.join(p)
                };
                let path = local(&path)?;
                ensure!(
                    path.is_file()
                        && path.starts_with(root)
                        && matches!(project::extension(&path).as_str(), "fx" | "fxsub"),
                    "EMDの材質をFXの参照範囲内に置いてください"
                );
                Some(path)
            };
            groups.push((path, Slots::Some(slots)));
        }
        Ok(groups)
    }
}
