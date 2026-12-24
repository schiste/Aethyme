//! Assigning unique snippet keys.

use super::*;

// ── Helpers ─────────────────────────────────────────────────────────

/// Directories to exclude from snippet options.
pub(crate) const EXCLUDED_AREAS: &[&str] = &[
    ".pnpm-store",
    "node_modules",
    "vendor",
    ".git",
    ".cache",
    "dist",
    "build",
    "target",
    "coverage",
    "__pycache__",
    ".next",
    ".nuxt",
    ".svelte-kit",
    "test-results",
    "logs",
    ".aethyme",
    ".chau7",
    ".codex",
];

/// Extract top-level area names, sorted by file count, excluding vendor/generated.
pub(super) fn top_areas(map: &RepositoryMap) -> Vec<String> {
    let mut areas: Vec<(&str, usize)> = map
        .areas
        .iter()
        .filter(|a| {
            !a.inferred
                && !a.path_prefix.contains('/')
                && !EXCLUDED_AREAS.contains(&a.path_prefix.as_str())
                && !a.name.starts_with('.')
        })
        .map(|a| {
            let count = map
                .files
                .iter()
                .filter(|f| f.path.starts_with(&format!("{}/", a.path_prefix)))
                .count();
            (a.path_prefix.as_str(), count)
        })
        .filter(|(_, count)| *count > 0)
        .collect();

    areas.sort_by_key(|entry| std::cmp::Reverse(entry.1));
    areas
        .into_iter()
        .map(|(name, _)| name.to_string())
        .collect()
}

pub(super) fn sanitize_snippet_id(name: &str) -> String {
    name.replace(['/', ' '], "-").to_lowercase()
}
