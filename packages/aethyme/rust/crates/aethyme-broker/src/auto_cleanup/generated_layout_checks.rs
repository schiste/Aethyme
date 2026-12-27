//! Recognizing tool output directories by their layout.

use super::*;

/// Hypothesis's example database (`.hypothesis/`): only the subdirectories
/// and ignore file Hypothesis writes, at least one of its stores, and no
/// protected name anywhere beneath. Any other entry keeps it.
pub(super) fn hypothesis_database(directory: &Path) -> bool {
    only_known_entries(
        directory,
        &[
            "examples",
            "unicode_data",
            "constants",
            "patches",
            "observed",
            ".gitignore",
            ".DS_Store",
        ],
        &["examples", "unicode_data"],
    ) && subtree_free_of_protected_entries(directory)
}

/// Playwright's HTML report: `index.html` plus its `data/` and `trace/`
/// folders, nothing else, and no protected name anywhere beneath.
pub(super) fn playwright_html_report(directory: &Path) -> bool {
    only_known_entries(
        directory,
        &["index.html", "data", "trace", ".DS_Store"],
        &["index.html"],
    ) && subtree_free_of_protected_entries(directory)
}

/// Playwright's test output folder, proved by the `.last-run.json` status
/// file Playwright writes there. Playwright empties this folder at the start
/// of every run, so nothing a person puts in it survives the next run; a
/// protected name anywhere beneath still keeps it.
pub(super) fn playwright_output_directory(directory: &Path) -> bool {
    let last_run = directory.join(".last-run.json");
    let Ok(metadata) = std::fs::symlink_metadata(&last_run) else {
        return false;
    };
    if !metadata.is_file() || metadata.len() > 1024 * 1024 {
        return false;
    }
    std::fs::read(&last_run)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .is_some_and(|value| {
            value
                .get("status")
                .is_some_and(serde_json::Value::is_string)
        })
        && subtree_free_of_protected_entries(directory)
}

/// Every top-level entry of `directory` is in `allowed`, and at least one
/// name in `required` is present. Unreadable entries keep the directory.
fn only_known_entries(directory: &Path, allowed: &[&str], required: &[&str]) -> bool {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return false;
    };
    let mut seen = Vec::new();
    for entry in entries {
        let Ok(entry) = entry else {
            return false;
        };
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            return false;
        };
        if !allowed.contains(&name.as_str()) {
            return false;
        }
        seen.push(name);
    }
    required
        .iter()
        .any(|name| seen.iter().any(|seen| seen == name))
}
