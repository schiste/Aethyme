//! Which areas and files to start with.

use super::*;

/// Get the top sub-areas (by file count) within a parent area.
pub(super) fn top_sub_areas(map: &RepositoryMap, parent: &str, limit: usize) -> Vec<String> {
    let mut subs: Vec<(&str, usize)> = map
        .areas
        .iter()
        .filter(|a| {
            a.path_prefix.starts_with(&format!("{parent}/"))
                && a.path_prefix[parent.len() + 1..].matches('/').count() == 0
        })
        .map(|a| {
            let name = &a.path_prefix[parent.len() + 1..];
            let count = map
                .files
                .iter()
                .filter(|f| f.path.starts_with(&format!("{}/", a.path_prefix)))
                .count();
            (name, count)
        })
        .filter(|(_, c)| *c >= 10)
        .collect();

    subs.sort_by_key(|entry| std::cmp::Reverse(entry.1));
    subs.into_iter()
        .take(limit)
        .map(|(name, count)| format!("{name} ({count})"))
        .collect()
}

/// Patterns for files that are structurally interesting starting points.
const STARTING_FILE_PATTERNS: &[(&str, &str)] = &[
    // DI / service containers (any language)
    ("services.yaml", "service/DI configuration"),
    ("services.xml", "service/DI configuration"),
    ("container.ts", "dependency injection container"),
    ("container.js", "dependency injection container"),
    ("injector.ts", "dependency injection"),
    ("providers.ts", "dependency providers"),
    // Route/API definitions
    ("routes.ts", "route definitions"),
    ("routes.js", "route definitions"),
    ("routes.py", "route definitions"),
    ("urls.py", "URL routing"),
    ("router.ts", "request routing"),
    ("router.js", "request routing"),
    // Database / models
    ("schema.prisma", "database schema"),
    ("models.py", "data models"),
    ("schema.ts", "schema definitions"),
    ("migrations", "database migrations"),
];

/// Suggest key starting files for exploration based on structural heuristics.
/// Language-agnostic: looks for architecture docs, DI wiring, hooks/events,
/// route definitions, and other structurally significant files.
pub(super) fn suggest_starting_files(_root: &Path, map: &RepositoryMap) -> Vec<(String, String)> {
    let mut suggestions: Vec<(String, String)> = Vec::new();

    // Architecture/design docs
    for doc in &map.docs {
        if doc.doc_type == "architecture" {
            suggestions.push((doc.path.clone(), "architecture documentation".to_string()));
        }
    }

    // DI / service wiring / container files (by name pattern, any language)
    for file in &map.files {
        let name = file.path.rsplit('/').next().unwrap_or(&file.path);
        let stem = name.split('.').next().unwrap_or(name).to_lowercase();

        // Service wiring / container patterns
        if (stem.contains("service")
            && (stem.contains("wir") || stem.contains("container") || stem.contains("provider")))
            || stem == "services"
            || stem == "container"
            || stem == "injector"
        {
            let depth = file.path.matches('/').count();
            let not_test = !file.path.contains("test") && !file.path.contains("mock");
            if depth <= 2 && not_test {
                suggestions.push((file.path.clone(), "service/DI wiring".to_string()));
            }
        }
    }

    // Named pattern matches (routes, schemas, etc.)
    for (pattern, reason) in STARTING_FILE_PATTERNS {
        for file in &map.files {
            let name = file.path.rsplit('/').next().unwrap_or(&file.path);
            if name == *pattern
                && file.path.matches('/').count() <= 1
                && !suggestions.iter().any(|(p, _)| p == &file.path)
            {
                suggestions.push((file.path.clone(), reason.to_string()));
            }
        }
    }

    // Hooks / event / plugin system docs (any framework)
    for doc in &map.docs {
        let name_lower = doc.path.to_lowercase();
        if (name_lower.contains("hook")
            || name_lower.contains("event")
            || name_lower.contains("plugin")
            || name_lower.contains("middleware"))
            && !suggestions.iter().any(|(p, _)| p == &doc.path)
        {
            suggestions.push((doc.path.clone(), "extensibility documentation".to_string()));
        }
    }

    suggestions.truncate(6);
    suggestions
}
