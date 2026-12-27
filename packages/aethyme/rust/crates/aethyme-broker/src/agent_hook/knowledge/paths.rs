//! The small per-session index an edit is decided from: which declared paths
//! and gates have a governing record. It exists only where knowledge is on, so
//! with the setting off an edit costs one look for a missing directory.
use super::super::hook_state_path;
use super::*;
use context::rules;

pub(super) const DIRECTORY: &str = ".git/aethyme/knowledge";

/// Whether knowledge was on when a session last started here.
pub(super) fn on(main: &Path) -> bool {
    main.join(DIRECTORY).is_dir()
}

/// Whether knowledge is on now. When it is off, forget everything shown.
pub(super) fn confirm(main: &Path) -> bool {
    let enabled = context::enabled(main);
    if !enabled && on(main) {
        crate::warn_unrecorded(
            "remove the knowledge delivery state",
            std::fs::remove_dir_all(main.join(DIRECTORY)),
        );
    }
    enabled
}

/// The session's declared scopes by record ID. Rebuilt when the rules file
/// changed, which one `stat` tells; the catalogue is never opened here.
pub(super) fn index(main: &Path, session: i64, worktree: &Path) -> Option<Value> {
    let _span = crate::phase_telemetry::span("knowledge_paths_index");
    let file = rules::file(worktree);
    let stamp = std::fs::symlink_metadata(&file).ok().map(|meta| {
        let modified = meta.modified().ok()?;
        let since = modified.duration_since(std::time::UNIX_EPOCH).ok()?;
        Some(format!("{}-{}", meta.len(), since.as_nanos()))
    });
    let path = hook_state_path(main, "knowledge/paths", session)?;
    let known = std::fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
    if let Some(known) = known.filter(|known| known["stamp"] == json!(stamp)) {
        return Some(known);
    }
    if !confirm(main) {
        return None;
    }
    crate::phase_telemetry::add("knowledge_paths_rebuilt", std::time::Duration::ZERO);
    let governs = rules::load(&file).map(|rules| rules.governs);
    if governs.is_err() {
        crate::phase_telemetry::add("knowledge_paths_invalid", std::time::Duration::ZERO);
    }
    let index = json!({"stamp":stamp,"governs":governs.unwrap_or_default()});
    save_hook_state(Some(&path), &index);
    Some(index)
}

/// Records governing any of these paths or gates.
pub(super) fn governing(index: &Value, paths: &[String], gates: &[String]) -> Vec<String> {
    let covers = |scope: &Value| {
        let any = |field: &str, test: &dyn Fn(&str) -> bool| {
            let rules = scope[field].as_array().into_iter().flatten();
            rules.filter_map(Value::as_str).any(test)
        };
        any("paths", &|rule| {
            paths
                .iter()
                .any(|path| crate::leases::paths_overlap(rule, path))
        }) || any("gates", &|rule| gates.iter().any(|gate| gate == rule))
    };
    let scopes = index["governs"].as_object().into_iter().flatten();
    scopes
        .filter(|(_, scope)| covers(scope))
        .map(|(id, _)| id.clone())
        .collect()
}

#[cfg(test)]
mod tests;
