//! Display-only history. Older manifests can provide text, never a new download target.
use super::{MANIFEST_LIMIT, RELEASES, Update, Value, build_parts, dated_build, fetch, json};

#[derive(serde::Deserialize, serde::Serialize)]
struct Entry {
    version: String,
    ja: String,
    en: String,
}

struct Page {
    entries: Vec<Entry>,
    before: Option<String>,
}

const RECENT_LIMIT: usize = 5;

// Each page starts with its release and contains whole entries, newest first.
fn checked_page(raw: &Value, target: &str) -> Option<Page> {
    let entries: Vec<Entry> = serde_json::from_value(raw.get("history")?.clone()).ok()?;
    if raw["version"] != target || entries.first()?.version != target {
        return None;
    }
    let mut last = None;
    for entry in &entries {
        let key = build_parts(&entry.version)?;
        if last.is_some_and(|previous| key >= previous) || entry.ja.trim().is_empty() || entry.en.trim().is_empty() {
            return None;
        }
        last = Some(key);
    }
    let before = if let Some(value) = raw.get("historyBefore") {
        let version = value.as_str()?;
        let key = build_parts(version)?;
        if key >= last? {
            return None;
        }
        Some(version.to_owned())
    } else {
        None
    };
    Some(Page { entries, before })
}

// The installed version is the only lower bound. A skipped update is still pending.
fn page(raw: &Value, installed: &str, target: &str) -> Option<Page> {
    let current = build_parts(installed)?;
    if build_parts(target)? <= current {
        return None;
    }
    let mut page = checked_page(raw, target)?;
    let newer = |version: &str| build_parts(version).is_some_and(|v| v > current);
    page.entries.truncate(page.entries.partition_point(|entry| newer(&entry.version)));
    page.before = page.before.filter(|v| newer(v));
    Some(page)
}

// A current installation uses only the manifest already fetched. A stale feed
// must never be presented as the notes for a newer installed build.
pub(super) fn recent(raw: &Value, installed: &str) -> Option<Value> {
    if raw["version"] != installed {
        return None;
    }
    if let Some(mut page) = checked_page(raw, installed) {
        page.entries.truncate(RECENT_LIMIT);
        return Some(json!({"version":installed, "history":page.entries}));
    }
    let notes = raw.get("notes")?.as_str()?.trim();
    (!notes.is_empty()).then(|| json!({"version":installed, "notes":notes}))
}

async fn older(installed: &str, version: &str) -> Option<Page> {
    let label = dated_build(version)?;
    let url = format!("{RELEASES}/download/v{label}/latest.json");
    let data = fetch(&url, MANIFEST_LIMIT, 4, |_, _| {}).await.ok()?;
    page(&serde_json::from_slice(&data).ok()?, installed, version)
}

pub(super) async fn describe(update: &Update) -> Value {
    let installed = &update.current_version;
    let Some(mut history) = page(&update.raw_json, installed, &update.version) else {
        // Legacy and malformed optional history must not block a verified update.
        return json!({"version":update.version, "notes":update.body.as_deref().unwrap_or_default()});
    };
    // Usually the first manifest covers the full range. Bound extra requests
    // for clients returning after a long time, even with an invalid feed.
    for _ in 0..8 {
        let Some(version) = &history.before else { break };
        let Some(next) = older(installed, version).await else { break };
        history.entries.extend(next.entries);
        history.before = next.before;
    }
    json!({"version":update.version, "history":history.entries, "incomplete":history.before.is_some()})
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(versions: &[&str]) -> Value {
        let rows: Vec<_> = versions.iter().map(|v| json!({"version":v,"ja":"変更","en":"Change"})).collect();
        json!({"version":versions[0], "history":rows})
    }

    #[test]
    fn pending_includes_skipped_builds_across_dates_and_compares_builds_numerically() {
        let versions = ["27.101.10", "27.101.2", "27.101.1", "26.1231.9", "26.1231.8"];
        let raw = manifest(&versions);
        for (installed, count) in [("26.1231.8", 4), ("27.101.1", 2), ("27.101.9", 1)] {
            let rows = page(&raw, installed, versions[0]).unwrap().entries;
            assert_eq!(rows.iter().map(|r| r.version.as_str()).collect::<Vec<_>>(), &versions[..count]);
        }
        assert!(page(&raw, versions[0], versions[0]).is_none());
    }

    #[test]
    fn history_keeps_both_languages_and_only_follows_older_pending_pages() {
        let mut raw = manifest(&["27.101.2", "27.101.1"]);
        let ja = "更新しました。\n".repeat(900);
        let en = "Updated.\n".repeat(900);
        raw["history"][0]["ja"] = json!(ja);
        raw["history"][0]["en"] = json!(en);
        raw["historyBefore"] = json!("26.1231.3");
        let result = page(&raw, "26.1231.2", "27.101.2").unwrap();
        assert_eq!(result.entries[0].ja, ja);
        assert_eq!(result.entries[0].en, en);
        assert_eq!(result.before.as_deref(), Some("26.1231.3"));
        assert!(page(&raw, "26.1231.3", "27.101.2").unwrap().before.is_none());
        for bad in ["27.101.1", "27.101.3", "26.1232.1", "https://example.org/"] {
            raw["historyBefore"] = json!(bad);
            assert!(page(&raw, "26.1231.2", "27.101.2").is_none());
        }
    }

    #[test]
    fn recent_starts_with_installed_and_limits_only_the_current_view() {
        let versions = ["27.101.10", "27.101.2", "27.101.1", "26.1231.3", "26.1231.2", "26.1231.1"];
        let mut raw = manifest(&versions);
        raw["historyBefore"] = json!("26.1230.1");
        let view = recent(&raw, versions[0]).unwrap();
        assert_eq!(view["history"].as_array().unwrap().as_slice(), &raw["history"].as_array().unwrap()[..5]);
        assert_eq!(view["version"], versions[0]);
        assert!(view.get("incomplete").is_none());
        assert!(recent(&raw, "27.101.11").is_none());
        assert!(recent(&raw, "26.1230.1").is_none());
        assert_eq!(page(&raw, "26.1230.1", versions[0]).unwrap().entries.len(), 6);
    }

    #[test]
    fn recent_uses_only_available_entries_or_a_nonempty_legacy_note() {
        let mut raw = manifest(&["27.101.2", "26.1231.1"]);
        assert_eq!(recent(&raw, "27.101.2").unwrap()["history"], raw["history"]);
        raw["history"][1]["version"] = json!("27.101.2");
        raw["notes"] = json!("Current release");
        let fallback = json!({"version":"27.101.2", "notes":"Current release"});
        assert_eq!(recent(&raw, "27.101.2").unwrap(), fallback);
        assert_eq!(recent(&fallback, "27.101.2").unwrap(), fallback);
        raw["notes"] = json!(" \n");
        assert!(recent(&raw, "27.101.2").is_none());
    }

    #[test]
    fn malformed_or_legacy_history_uses_the_single_release_notes() {
        for raw in [
            json!({"version":"27.101.2","notes":"Legacy"}),
            manifest(&["27.101.3"]),
            manifest(&["27.101.2", "27.101.2"]),
            manifest(&["27.101.2", "27.101.3"]),
            manifest(&["27.101.2", "26.1232.3"]),
        ] {
            assert!(page(&raw, "26.1231.2", "27.101.2").is_none());
        }
    }
}
