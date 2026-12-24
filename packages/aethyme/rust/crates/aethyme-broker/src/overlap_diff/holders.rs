//! Who to read, and whether overlap diffs are on.

use super::*;

/// `[leases] overlap_diffs`: on unless a repository turns it off. Reading the
/// configuration failing keeps it on, because it only ever adds information.
pub(crate) fn enabled(main_root: &Path) -> bool {
    crate::merge::repository_config_text(main_root)
        .and_then(|text| text.parse::<toml::Value>().ok())
        .and_then(|value| {
            value
                .get("leases")?
                .get("overlap_diffs")
                .and_then(toml::Value::as_bool)
        })
        .unwrap_or(true)
}

pub(super) fn is_zero(value: &usize) -> bool {
    *value == 0
}

impl HolderRequest {
    pub(crate) fn new(session: &Session, explicit: bool, paths: Vec<String>) -> Self {
        Self {
            session_id: session.id,
            worktree: session.worktree_path.clone(),
            recorded_base: session
                .diff_base
                .clone()
                .or_else(|| session.adoption_base.clone()),
            task: session.task.clone(),
            explicit,
            paths,
        }
    }
}

/// The narrower of two overlapping lease paths: a claim on `src/` against a
/// lease on `src/a.rs` is about `src/a.rs`.
pub(crate) fn narrower(a: &str, b: &str) -> String {
    if a.len() >= b.len() { a } else { b }.to_string()
}
