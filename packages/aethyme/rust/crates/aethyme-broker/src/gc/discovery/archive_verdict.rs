//! Whether a recovery archive may be removed.

use super::*;

/// Whether `archive` is a removal candidate now, and why: `(landed, reason)`.
/// Shared by planning and apply so the rule is re-proved, not remembered.
/// Why an orphaned worktree root must be kept because of the recovery
/// archives in its broker-owned archive directory
/// (`<root>/.aethyme-recovery-archives/<key>/<archive>`): how many are not
/// proven landed, of how many, and where. `None` when there are none, or
/// every one is proven landed (no unique work in them). Anything that
/// cannot be read counts as not proven.
pub(crate) fn orphan_root_archive_refusal(root: &Path) -> Option<String> {
    let directory = root.join(crate::cleanup_resolve::POOL_RECOVERY_ARCHIVE_DIRECTORY);
    let Ok(metadata) = std::fs::symlink_metadata(&directory) else {
        return None;
    };
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Some(format!(
            "{} is not a real directory; the root is kept",
            directory.display()
        ));
    }
    let mut archives = 0_usize;
    let mut unproven = 0_usize;
    let Ok(keys) = std::fs::read_dir(&directory) else {
        return Some(format!(
            "{} cannot be read; the root is kept",
            directory.display()
        ));
    };
    for key in keys {
        let Ok(key) = key else {
            unproven += 1;
            continue;
        };
        if !key.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(key.path()) else {
            unproven += 1;
            continue;
        };
        for entry in entries {
            let Ok(entry) = entry else {
                unproven += 1;
                continue;
            };
            let path = entry.path();
            if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                continue;
            }
            archives += 1;
            if crate::storage_ledger::evict::archive_landed(&path).is_err() {
                unproven += 1;
            }
        }
    }
    (unproven > 0).then(|| {
        format!(
            "orphaned root {} holds {unproven} of {archives} recovery archive(s) not proven landed in {}; it is kept until they are restored or removed by hand",
            root.display(),
            directory.display()
        )
    })
}

pub(in super::super) fn recovery_archive_disposition(
    broker: &Broker,
    archive: &crate::cleanup_resolve::OwnedRecoveryArchive,
    policy: &RetentionPolicy,
    now: i64,
) -> Option<(bool, String)> {
    // The archive carries this promise independently of current policy or
    // landing. The same helper guards both planning and journal replay.
    if !recovery_archive_minimum_age_elapsed(archive, now) || policy.recovery_archive_days == 0 {
        return None;
    }
    if broker.recovery_archive_landed(archive) {
        return Some((
            true,
            "its commits have landed and it holds no uncommitted changes; nothing in it is unique"
                .into(),
        ));
    }
    (days_between(now, archive.created_at_ms) >= policy.recovery_archive_days).then(|| {
        (
            false,
            format!(
                "older than recovery_archive_days ({}); contains unlanded work",
                policy.recovery_archive_days
            ),
        )
    })
}
