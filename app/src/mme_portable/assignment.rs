//! Model and subset assignments for the scene and offscreen passes.
//! Access is limited to the same approved local root as the invoking FX.
use super::*;
use std::collections::BTreeMap;

use crate::export::FxAssignment;

// A UI/CLI destination, not an HLSL identifier or a filename.
pub(super) const MAIN: &str = "@main";

pub(super) type Controllers = BTreeMap<String, String>;

pub(super) fn map_controller(names: &mut Controllers, value: &str) -> Result<()> {
    let usage = "--controller REFERENCE:SCENE_FILE";
    let [name, file] = if value.starts_with("[\"") {
        serde_json::from_str::<[String; 2]>(value).context(usage)?
    } else {
        let (key, target) = value.split_once(':').context(usage)?;
        [key.trim().to_owned(), target.trim().to_owned()]
    };
    for key in [&name, &file] {
        ensure!(
            !key.trim().is_empty()
                && !key.contains(['/', '\\', '\0'])
                && !matches!(key.as_str(), "." | "..")
                && !key.eq_ignore_ascii_case("(self)")
                && !key.eq_ignore_ascii_case("(offscreenowner)"),
            "コントローラーにはファイル名を指定してください / {usage}"
        );
    }
    ensure!(
        !names.keys().any(|key| key.eq_ignore_ascii_case(&name)),
        "コントローラーの指定が重複しています / Duplicate controller: {name}"
    );
    names.insert(name, file);
    Ok(())
}

pub(super) fn controller<'a>(names: &'a Controllers, key: &'a str) -> &'a str {
    names
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map_or(key, |(_, v)| v.as_str())
}

#[test]
fn controller_maps_are_local_and_do_not_chain() -> Result<()> {
    let mut names = Controllers::new();
    map_controller(&mut names, "source.pmd:舞台.pmx")?;
    map_controller(&mut names, r#"["舞台.pmx","second.pmx"]"#)?;
    assert_eq!(controller(&names, "Source.PMD"), "舞台.pmx");
    assert_eq!(controller(&names, "default.x"), "default.x");
    assert_eq!(controller(&Controllers::new(), "Source.PMD"), "Source.PMD");
    for invalid in [
        "SOURCE.pmd:new.pmd",
        "other.pmx:../foreign.pmx",
        "(self):target.pmx",
        "other.pmx:",
        "unnamed",
    ] {
        assert!(map_controller(&mut names, invalid).is_err());
    }
    Ok(())
}

/// The command line takes TARGET[SUBSETS]:MODEL:FX. A structured value
/// round-trips any legal filename from a saved scene without splitting it.
pub(super) fn parse_mapping(spec: &str) -> Result<FxAssignment> {
    let message = "--assign TARGET[SUBSETS]:MODEL:FX";
    let mapping = if spec.trim_start().starts_with('{') {
        serde_json::from_str::<FxAssignment>(spec)?
    } else {
        let mut fields = spec.splitn(3, ':');
        let name = fields.next().context(message)?.trim();
        let (target, subset) = match name.split_once('[') {
            Some((id, rest)) => (id.trim(), rest.strip_suffix(']').context(message)?.trim()),
            None => (name, ""),
        };
        FxAssignment {
            target: target.into(),
            object: fields.next().context(message)?.trim().into(),
            subset: subset.into(),
            effect: fields.next().or((target == MAIN).then_some("self")).context(message)?.trim().into(),
        }
    };
    ensure!(
        [&mapping.target, &mapping.object, &mapping.effect]
            .iter()
            .all(|s| !s.trim().is_empty() && !s.contains('\0')),
        "描画先、モデル、材質用FXを確認してください / {message}"
    );
    effect::subsets(&mapping.subset)?;
    if mapping.target == MAIN {
        ensure!(
            matches!(mapping.effect.to_ascii_lowercase().as_str(), "self" | "none" | "hide"),
            "メイン画面には選択中の材質用FXを使用します / Use @main[SUBSETS]:MODEL"
        );
    }
    Ok(mapping)
}

#[test]
fn main_material_uses_the_selected_effect_only() -> Result<()> {
    let assignment = parse_mapping("@main[0,2-4]:モデル.pmx")?;
    assert_eq!(assignment.target, MAIN);
    assert_eq!(assignment.subset, "0,2-4");
    assert_eq!(assignment.effect, "self");
    assert_eq!(parse_mapping(&serde_json::to_string(&assignment)?)?, assignment);
    assert!(parse_mapping("@main:*.pmx:other.fx").is_err());
    assert!(parse_mapping("Other[0]:*.x").is_err());
    Ok(())
}

/// Only the actor selected by a user override can pick a different child.
/// Resolve names relative to the parent effect, never the project or cwd.
pub(super) fn selected_effect(
    reference: &str,
    parent: &Path,
    root: &Path,
) -> Result<Option<PathBuf>> {
    if reference.eq_ignore_ascii_case("none") {
        return Ok(None);
    }
    let text = reference.replace('\\', "/");
    ensure!(
        !text.starts_with("//") && !text.contains("$("),
        "ローカルの材質用FXを指定してください"
    );
    let p = Path::new(&text);
    ensure!(
        p.is_absolute() || !text.contains(':'),
        "材質用FXのパスを確認してください"
    );
    let resolved = local(
        &parent
            .parent()
            .context("FX のフォルダーを確認してください")?
            .join(p),
    )?;
    ensure!(
        resolved.starts_with(root)
            && resolved.is_file()
            && matches!(
                crate::project::extension(&resolved).as_str(),
                "fx" | "fxsub"
            ),
        "割り当てるFXを配布フォルダー内に置いてください / Assigned FX must be inside the effect folder"
    );
    Ok(Some(resolved))
}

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
            ensure!(!v.contains('\0'), "EMDの材質指定を確認してください");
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
