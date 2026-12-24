//! Optional `.aethyme/knowledge/delivery.json`: which records are for people
//! only, and which paths and gates a record governs. A cited document is not a
//! governed path, so this is always declared. The file sits beside the records:
//! releases that do not know it ignore it, and changing it never alters a
//! record or its approval.
use super::*;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rules {
    schema_version: u32,
    /// Quoted sources, as a file or a directory ending in `/`. Their records
    /// stay readable on request and are never given to an agent unasked.
    #[serde(default)]
    people_only: BTreeSet<String>,
    /// By record ID.
    #[serde(default)]
    pub governs: BTreeMap<String, Scope>,
}

#[derive(Clone, Debug, Default, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct Scope {
    /// Repository paths, as a file or a directory ending in `/`.
    #[serde(default)]
    pub paths: BTreeSet<String>,
    /// Gate names from `.aethyme/gates.toml`.
    #[serde(default)]
    pub gates: BTreeSet<String>,
}

/// Where the rules of the catalogue serving `root` are, present or not.
pub fn file(root: &Path) -> PathBuf {
    let companion = companion::select(root);
    let root = companion.as_deref().unwrap_or(root);
    root.join(".aethyme/knowledge/delivery.json")
}

/// No file means no rules. An invalid file is an error, so records meant for
/// people are never delivered because their rule could not be read.
pub fn load(file: &Path) -> Result<Rules, &'static str> {
    let meta = match std::fs::symlink_metadata(file) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Rules::default()),
        meta => meta.map_err(|_| "unreadable delivery rules")?,
    };
    let size = usize::try_from(meta.len()).unwrap_or(usize::MAX);
    let what = "bytes in delivery.json";
    let action = "Name directories instead of files.";
    if !meta.is_file() || limits::check(what, size, limits::DELIVERY_BYTES, action).is_err() {
        return Err("unsafe delivery rules");
    }
    let bytes = std::fs::read(file).map_err(|_| "unreadable delivery rules")?;
    let rules: Rules = serde_json::from_slice(&bytes).map_err(|_| "invalid delivery rules")?;
    let named = |name: &String| (1..=160).contains(&name.len()) && !name.contains(char::is_control);
    for (id, scope) in &rules.governs {
        let what = format!("paths and gates of {id} in delivery.json");
        let count = scope.paths.len() + scope.gates.len();
        let action = "Name a directory instead of its files.";
        limits::check(what, count, limits::PATHS_PER_RECORD, action)
            .map_err(|_| "invalid delivery rules")?;
    }
    let valid = rules.schema_version == 1
        && rules.people_only.iter().all(|path| literal(path))
        && rules.governs.iter().all(|(id, scope)| {
            named(id)
                && !(scope.paths.is_empty() && scope.gates.is_empty())
                && scope.paths.iter().all(|path| literal(path))
                && scope.gates.iter().all(named)
        });
    valid.then_some(rules).ok_or("invalid delivery rules")
}

/// A plain repository path. Patterns are refused rather than read literally.
fn literal(path: &str) -> bool {
    let parts = path.strip_suffix('/').unwrap_or(path);
    path.len() <= 256
        && !path.contains(['\\', '*', '?', '[', ':'])
        && !path.contains(char::is_control)
        && parts
            .split('/')
            .all(|part| !matches!(part, "" | "." | ".."))
}

impl Rules {
    pub(crate) fn for_people(&self, source: &str) -> bool {
        self.people_only
            .iter()
            .any(|rule| source == rule || rule.ends_with('/') && source.starts_with(rule.as_str()))
    }
}

#[cfg(test)]
mod tests;
