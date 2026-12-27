//! What an archive holds that must not be lost.

use super::*;

/// What a recovery archive's manifest records it holds. A `None` count is a
/// field the manifest does not carry: manifests before schema 5 have no
/// `ignored_files`, and archives made outside the broker may carry none of
/// them.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct ArchiveHolds {
    /// Commits the archive's bundle carries that were not landed when it was
    /// written (`unlanded_commits`); whether they landed since is proven
    /// separately.
    pub unlanded_commits: Option<u64>,
    /// `staged_patch.bytes`.
    pub staged_bytes: Option<u64>,
    /// `unstaged_patch.bytes`.
    pub unstaged_bytes: Option<u64>,
    /// Entries of `untracked_files`.
    pub untracked_files: Option<u64>,
    /// Entries of `ignored_files`.
    pub ignored_files: Option<u64>,
    /// The manifest lacks a field that says whether the archive holds work
    /// outside its commits (a patch, untracked or ignored files), or cannot
    /// be read: such an archive is never called landed.
    pub unknown: bool,
    /// The manifest's `schema_version`, named when it does not say.
    #[serde(skip)]
    pub(super) schema_version: Option<u64>,
}

impl ArchiveHolds {
    /// What `manifest` records, field by field, across every schema.
    pub fn from_manifest(manifest: &Value) -> Self {
        let count = |field: &str| {
            manifest.get(field).and_then(|value| {
                value
                    .as_array()
                    .map(|items| items.len() as u64)
                    .or_else(|| value.as_u64())
            })
        };
        let list = |field: &str| {
            manifest
                .get(field)
                .and_then(Value::as_array)
                .map(|items| items.len() as u64)
        };
        let bytes = |field: &str| {
            manifest
                .pointer(&format!("/{field}/bytes"))
                .and_then(Value::as_u64)
        };
        let mut holds = Self {
            unlanded_commits: count("unlanded_commits"),
            staged_bytes: bytes("staged_patch"),
            unstaged_bytes: bytes("unstaged_patch"),
            untracked_files: list("untracked_files"),
            ignored_files: list("ignored_files"),
            unknown: false,
            schema_version: manifest.get("schema_version").and_then(Value::as_u64),
        };
        holds.unknown = !holds.missing().is_empty();
        holds
    }

    /// An archive whose manifest cannot be read: nothing known.
    pub fn unreadable() -> Self {
        Self {
            unknown: true,
            ..Self::default()
        }
    }

    /// The manifest fields that decide landing and are absent.
    fn missing(&self) -> Vec<&'static str> {
        [
            ("staged_patch", self.staged_bytes),
            ("unstaged_patch", self.unstaged_bytes),
            ("untracked_files", self.untracked_files),
            ("ignored_files", self.ignored_files),
        ]
        .into_iter()
        .filter(|(_, value)| value.is_none())
        .map(|(field, _)| field)
        .collect()
    }

    /// Why the archive cannot be landed whatever Git holds: what it records
    /// outside its commits, then what its manifest does not say, led by its
    /// unlanded commits so the most valuable content is named first. `None`
    /// when it records nothing outside its commits (they are then proven).
    pub fn reason(&self) -> Option<String> {
        let positive = |value: Option<u64>| value.filter(|value| *value > 0);
        let outside = [
            self.staged_bytes,
            self.unstaged_bytes,
            self.untracked_files,
            self.ignored_files,
        ]
        .into_iter()
        .any(|value| positive(value).is_some());
        let missing = self.missing();
        if !outside && missing.is_empty() {
            return None;
        }
        let plural = |count: u64, noun: &str| {
            if count == 1 {
                format!("1 {noun}")
            } else {
                format!("{count} {noun}s")
            }
        };
        let mut parts = Vec::new();
        if let Some(count) = positive(self.unlanded_commits) {
            parts.push(plural(count, "unlanded commit"));
        }
        if let Some(bytes) = positive(self.staged_bytes) {
            parts.push(format!("a {bytes}-byte staged patch"));
        }
        if let Some(bytes) = positive(self.unstaged_bytes) {
            parts.push(format!("a {bytes}-byte unstaged patch"));
        }
        if let Some(count) = positive(self.untracked_files) {
            parts.push(plural(count, "untracked file"));
        }
        if let Some(count) = positive(self.ignored_files) {
            parts.push(plural(count, "ignored file"));
        }
        let mut reason = String::new();
        if !parts.is_empty() {
            reason = format!("it holds {}", parts.join(", "));
        }
        if !missing.is_empty() {
            let schema = self.schema_version.map_or_else(
                || "no schema version".to_string(),
                |v| format!("schema {v}"),
            );
            if !reason.is_empty() {
                reason.push_str("; ");
            }
            reason.push_str(&format!(
                "its manifest ({schema}) does not say whether it holds {}",
                missing.join(", ")
            ));
        }
        Some(reason)
    }
}
