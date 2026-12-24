//! What to do about rotation debt.

use super::*;

/// What journal recovery refuses with when the live cache root is not the
/// directory its host journal row recorded. The text is owned by the journal
/// and debt modules, so a test feeds a real journal refusal through
/// [`rotation_recovery_next_action`] and fails if the wording drifts.
#[cfg(any(target_os = "linux", target_os = "macos"))]
const ROOT_IDENTITY_JOURNAL_MISMATCH: &str =
    "preparation cache root identity differs from its durable journal";

/// The targeted recovery path for a stop that a plain retry cannot clear.
/// Recovery stays fail-closed: nothing here unlinks or rewrites anything.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn rotation_recovery_next_action(
    reason: &RotationRecoveryStopReason,
) -> Option<&'static str> {
    let RotationRecoveryStopReason::Failed(source) = reason else {
        return None;
    };
    source
        .to_string()
        .contains(ROOT_IDENTITY_JOURNAL_MISMATCH)
        .then_some(
            "the cache root on disk is not the directory the host journal recorded (a \
             remounted or replaced volume, for example), so recovery refuses to touch it and \
             a plain retry fails the same way until that changes. Read this cache root's \
             `preparation_rotation_recovery` entry in \
             `aethyme broker advanced resources pressure --json`: a stop reason naming \
             root_volume_reproof_refused or debt_volume_reproof_refused states the failed \
             condition. First mount the original volume at the same path and rerun this \
             prepare. If the refusal persists, the documented last resort is to remove that \
             preparation cache root: it holds only reproducible package caches, and the next \
             prepare recreates it. Never edit the host journal by hand",
        )
}

/// Say how much of an interrupted rotation remains, from a bounded,
/// read-only count of the retired store named by the durable debt record.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn remaining_rotation_debt(
    cache_root: &Path,
    repository: &str,
) -> (String, Option<(u64, bool)>) {
    let retired_component = match rotation_debt::recorded_retired_component(cache_root, repository)
    {
        Ok(Some(retired_component)) => retired_component,
        Ok(None) => {
            return (
                "no in-cache rotation record names the remaining store".into(),
                None,
            );
        }
        Err(error) => {
            return (
                format!("the remaining entries could not be located: {error}"),
                None,
            );
        }
    };
    let retired = cache_root.join(retired_component);
    match count_tree_entries_bounded(
        &retired,
        SHARED_CACHE_RECOVERY_REMAINING_MAX_ENTRIES,
        Instant::now() + SHARED_CACHE_RECOVERY_REMAINING_MAX_ELAPSED,
    ) {
        Ok((entries, true)) => (
            format!("{entries} filesystem entries remain in the retired store"),
            Some((entries as u64, false)),
        ),
        Ok((entries, false)) => (
            format!(
                "at least {entries} filesystem entries remain in the retired store (the count stopped at its limit)"
            ),
            Some((entries as u64, true)),
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => (
            "the retired store is already removed; only rotation bookkeeping remains".into(),
            Some((0, false)),
        ),
        Err(error) => (
            format!("the remaining entries could not be counted: {error}"),
            None,
        ),
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
/// Count a tree's entries, root included, without following symlinks.
/// Returns whether the count is complete; it stops at either bound.
pub(super) fn count_tree_entries_bounded(
    root: &Path,
    max_entries: usize,
    deadline: Instant,
) -> std::io::Result<(usize, bool)> {
    if !fs::symlink_metadata(root)?.is_dir() {
        return Ok((1, true));
    }
    let mut entries = 1usize;
    let mut pending = vec![root.to_path_buf()];
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(&directory)? {
            if entries >= max_entries || Instant::now() >= deadline {
                return Ok((entries, false));
            }
            let entry = entry?;
            entries += 1;
            if entry.file_type()?.is_dir() {
                pending.push(entry.path());
            }
        }
    }
    Ok((entries, true))
}
