//! Blast radius and activation.

use super::*;

pub(super) fn repo_snapshot_compact(snapshot: &RepoSnapshot) -> String {
    format!(
        "{{\"root\":{},\"languages\":{},\"top_level_dirs\":{},\"readme_path\":{},\"file_count\":{}}}",
        string(&snapshot.root),
        string_array(&snapshot.languages),
        string_array(&snapshot.top_level_dirs),
        snapshot
            .readme_path
            .as_deref()
            .map(string)
            .unwrap_or_else(|| "null".to_string()),
        snapshot.files.len(),
    )
}

pub(super) fn repo_snapshot(snapshot: &RepoSnapshot) -> String {
    format!(
        "{{\"root\":{},\"languages\":{},\"top_level_dirs\":{},\"readme_path\":{},\"files\":[{}]}}",
        string(&snapshot.root),
        string_array(&snapshot.languages),
        string_array(&snapshot.top_level_dirs),
        snapshot
            .readme_path
            .as_deref()
            .map(string)
            .unwrap_or_else(|| "null".to_string()),
        snapshot
            .files
            .iter()
            .map(|file| {
                format!(
                    "{{\"path\":{},\"language\":{},\"line_count\":{},\"size_bytes\":{}}}",
                    string(&file.path),
                    file.language
                        .as_deref()
                        .map(string)
                        .unwrap_or_else(|| "null".to_string()),
                    file.line_count,
                    file.size_bytes,
                )
            })
            .collect::<Vec<_>>()
            .join(",")
    )
}
