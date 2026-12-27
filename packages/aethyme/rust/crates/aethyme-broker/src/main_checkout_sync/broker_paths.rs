//! Which paths in the checkout the broker owns.

/// The broker's own state and leftovers under `.aethyme/`: never a local
/// change of the person or agent using the checkout. The declared runtime
/// paths (database, logs, locks, run state, worktrees, reviews, GC journal),
/// the GC journal archive directory, staged GC lock files and maintenance
/// hold directories. Not `config.toml`, `overrides/` or any other file a
/// person edits.
pub(crate) fn is_broker_owned_path(path: &str) -> bool {
    if crate::runtime_paths::is_broker_runtime_path(path) {
        return true;
    }
    let Some(rest) = path.strip_prefix(".aethyme/") else {
        return false;
    };
    let first = rest.split('/').next().unwrap_or(rest);
    first == "gc-journal-archives"
        || parse_gc_lock_staging_name(first).is_some()
        || (is_maintenance_hold_name(first) && rest.len() > first.len())
}

/// `(pid, created_at_nanos)` of a `.gc.lock.<pid>.<nanos>` staging name.
pub(super) fn parse_gc_lock_staging_name(name: &str) -> Option<(u32, u128)> {
    let (pid, nanos) = name.strip_prefix(".gc.lock.")?.split_once('.')?;
    if pid.is_empty() || nanos.is_empty() {
        return None;
    }
    if !pid.bytes().all(|b| b.is_ascii_digit()) || !nanos.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((pid.parse().ok()?, nanos.parse().ok()?))
}

pub(super) fn is_maintenance_hold_name(name: &str) -> bool {
    name.strip_prefix(".operator-")
        .and_then(|rest| rest.split_once("-maintenance-hold-"))
        .is_some_and(|(release, suffix)| !release.is_empty() && !suffix.is_empty())
}
