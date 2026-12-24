//! Generation directory names and their listing.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use super::MAIN_GRAPH_SCHEMA_VERSION;

pub(super) fn generation_name(commit: &str) -> String {
    format!("gen-{commit}-s{MAIN_GRAPH_SCHEMA_VERSION}")
}

/// The schema a generation directory name carries, when the name is well
/// formed: `gen-<40 hex>-s<digits>` with an optional `-r<digits>` revision
/// suffix, which a rebuild of the same commit uses to get a fresh directory.
pub(super) fn generation_schema(name: &str) -> Option<&str> {
    let rest = name.strip_prefix("gen-")?;
    let (commit, tail) = rest.split_once("-s")?;
    let (schema, revision) = match tail.split_once("-r") {
        Some((schema, revision)) => (schema, Some(revision)),
        None => (tail, None),
    };
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    (commit.len() == 40
        && commit.bytes().all(|byte| byte.is_ascii_hexdigit())
        && digits(schema)
        && revision.is_none_or(digits))
    .then_some(schema)
}

pub(super) fn valid_generation_name(name: &str) -> bool {
    generation_schema(name).is_some()
}

/// Generation directories under `root`, newest first by modification time.
pub(super) fn generations(root: &Path) -> Vec<(PathBuf, SystemTime)> {
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut found: Vec<(PathBuf, SystemTime)> = entries
        .flatten()
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(valid_generation_name)
        })
        .filter_map(|entry| {
            let modified = entry.metadata().ok()?.modified().ok()?;
            Some((entry.path(), modified))
        })
        .collect();
    found.sort_by_key(|entry| std::cmp::Reverse(entry.1));
    found
}
