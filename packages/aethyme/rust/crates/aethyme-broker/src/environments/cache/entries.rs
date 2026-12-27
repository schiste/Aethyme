//! Listing cache entries.

use super::{BUILDS, CacheEntry, KEY_FILE, TEMPLATES, TemplateMarker, directory_bytes, last_used};
use std::path::{Path, PathBuf};

pub(super) fn cache_entries(cache_root: &Path, in_use: &[PathBuf]) -> Vec<CacheEntry> {
    let mut entries = Vec::new();
    let builds = cache_root.join(BUILDS);
    for repository in read_dirs(&builds) {
        for component in read_dirs(&repository) {
            for entry in read_dirs(&component) {
                let last_used = last_used(&entry);
                let canonical_entry =
                    std::fs::canonicalize(&entry).unwrap_or_else(|_| entry.clone());
                entries.push(CacheEntry {
                    kind: "build",
                    component: file_name(&component),
                    digest: file_name(&entry),
                    bytes: directory_bytes(&entry),
                    last_used,
                    in_use: in_use.contains(&canonical_entry),
                    key: std::fs::read_to_string(entry.join(KEY_FILE)).ok(),
                    path: entry,
                });
            }
        }
    }
    let templates = cache_root.join(TEMPLATES);
    for repository in read_dirs(&templates) {
        for component in read_dirs(&repository) {
            for marker in std::fs::read_dir(&component)
                .into_iter()
                .flatten()
                .flatten()
            {
                let path = marker.path();
                let canonical_path = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
                let key = std::fs::read(&path)
                    .ok()
                    .and_then(|bytes| serde_json::from_slice::<TemplateMarker>(&bytes).ok())
                    .map(|m| m.key);
                entries.push(CacheEntry {
                    kind: "template",
                    component: file_name(&component),
                    digest: path
                        .file_stem()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    bytes: 0,
                    last_used: None,
                    in_use: in_use.contains(&canonical_path),
                    key,
                    path,
                });
            }
        }
    }
    entries
}

fn read_dirs(path: &Path) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(path)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir() && p.extension().is_none_or(|e| e != "staging"))
        .collect();
    dirs.sort();
    dirs
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}
