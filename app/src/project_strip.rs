//! The strip and the "open projects" menu refer to the same documents.
use crate::edit::Document;
fn source(d: &Document) -> Option<&std::path::Path> {
    d.path.as_deref().or(d.imported_project.as_deref())
}

struct Caption {
    document: u64,
    name: String,
    path: Option<std::path::PathBuf>,
    label: String,
}
#[derive(Default)]
pub(crate) struct ProjectCaptions {
    english: bool,
    rows: Vec<Caption>,
}

impl ProjectCaptions {
    // Menu and automation callers can run before the next paint. Refresh all
    // labels in one pass, including same-named documents and language changes.
    pub(crate) fn labels<'a>(&'a mut self, docs: &[Document], english: bool) -> impl Iterator<Item = &'a str> {
        self.sync(docs, english);
        self.rows.iter().map(|row| row.label.as_ref())
    }

    fn current(&self, docs: &[Document], english: bool) -> bool {
        self.english == english && self.rows.len() == docs.len()
            && self.rows.iter().zip(docs).all(|(entry, d)| {
                entry.document == d.mcp_id && entry.name == d.name
                    && entry.path.as_deref().map(|p| p.as_os_str()) == source(d).map(|p| p.as_os_str())
            })
    }

    fn sync(&mut self, docs: &[Document], english: bool) {
        if self.current(docs, english) { return; }
        self.english = english;
        self.rows.clear();
        // Count names after localization so two untitled projects created in
        // different UI languages remain distinguishable after a language switch.
        let mut counts = std::collections::HashMap::new();
        let mut folders = std::collections::HashMap::new();
        let names = docs.iter().map(|d| {
            let title = project_label(&d.name, source(d).is_some(), english);
            let key = title.to_ascii_lowercase();
            let parent = source(d).and_then(|f| f.parent())
                .map(|dir| dir.file_name().unwrap_or(dir.as_os_str()).to_string_lossy())
                .filter(|p| !p.is_empty());
            let n = counts.entry(key.clone()).or_insert(0usize);
            *n += 1;
            let folder = parent.as_ref().map(|dir| {
                let pair = (key.clone(), dir.to_ascii_lowercase());
                *folders.entry(pair.clone()).or_insert(0usize) += 1;
                pair
            });
            (title, key, *n, parent, folder)
        }).collect::<Vec<_>>();
        self.rows.extend(docs.iter().zip(names).map(|(d, (title, key, n, parent, folder))| {
            let label = if counts[&key] == 1 {
                title.into_owned()
            } else if let (Some(dir), Some(pair)) = (parent, folder) {
                if folders[&pair] == 1 {
                    format!("{title}   ·   {dir}")
                } else {
                    format!("{n}   {title}   ·   {dir}")
                }
            } else {
                format!("{title}  {n}")
            };
            Caption {
                document: d.mcp_id, name: d.name.clone(), path: source(d).map(|p| p.to_owned()),
                label,
            }
        }));
    }
}

// Document::new and new_scene_tab store the label in the creation language.
// Translate only those generated forms, leaving file and model names literal.
fn project_label(name: &str, has_source: bool, english: bool) -> std::borrow::Cow<'_, str> {
    if has_source {
        return name.into();
    }
    let (base, number) = match name.rsplit_once(' ') {
        Some((base, n)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => (base, Some(n)),
        _ => (name, None),
    };
    let translated = match (base, english) {
        ("新規シーン", true) => "New scene",
        ("New scene", false) => "新規シーン",
        _ => return name.into(),
    };
    match number {
        Some(n) => format!("{translated} {n}").into(),
        None => translated.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::project_label;

    #[test]
    fn project_labels_localize_generated_names_only() {
        assert_eq!(project_label("新規シーン", false, true), "New scene");
        assert_eq!(project_label("New scene 12", false, false), "新規シーン 12");
        for name in ["新規シーン", "New scene 3", "カット 2"] {
            assert_eq!(project_label(name, true, false), name);
            assert_eq!(project_label(name, true, true), name);
        }
        for name in ["新規シーン 1.pmx", "シーン 2.pmd", "Cut 2.vmd", "New scene A"] {
            assert_eq!(project_label(name, false, false), name);
            assert_eq!(project_label(name, false, true), name);
        }
    }
}
