//! Resolving which keys are live, within a budget.

use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum PreparationCacheLiveness {
    Known(BTreeSet<String>),
    Unknown,
}

pub(super) fn resolve_preparation_liveness(live_roots: &[PathBuf]) -> PreparationCacheLiveness {
    let deadline = Instant::now() + PREPARATION_PLAN_LIVENESS_BUDGET;
    resolve_preparation_liveness_before(
        live_roots,
        deadline,
        Instant::now,
        |root, root_deadline| {
            crate::preparation::current_cache_key_before(root, Some(root_deadline))
        },
    )
}

pub(super) fn resolve_preparation_liveness_before<F, N, E>(
    live_roots: &[PathBuf],
    deadline: Instant,
    mut now: N,
    mut resolve_key: F,
) -> PreparationCacheLiveness
where
    F: FnMut(&Path, Instant) -> Result<Option<String>, E>,
    N: FnMut() -> Instant,
{
    let mut live_keys = BTreeSet::new();
    for root in live_roots {
        let started_at = now();
        if started_at >= deadline {
            return PreparationCacheLiveness::Unknown;
        }
        let root_deadline = started_at
            .checked_add(PREPARATION_PLAN_LIVENESS_ROOT_BUDGET)
            .map_or(deadline, |root_deadline| root_deadline.min(deadline));

        let before = match std::fs::symlink_metadata(root) {
            Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => metadata,
            Ok(metadata) if metadata.file_type().is_file() => continue,
            Ok(_) | Err(_) => return PreparationCacheLiveness::Unknown,
        };
        if now() >= root_deadline || now() >= deadline {
            return PreparationCacheLiveness::Unknown;
        }

        let key = match resolve_key(root, root_deadline) {
            Ok(key) => key,
            Err(_) => return PreparationCacheLiveness::Unknown,
        };
        if now() >= root_deadline || now() >= deadline {
            return PreparationCacheLiveness::Unknown;
        }

        let after = match std::fs::symlink_metadata(root) {
            Ok(metadata) => metadata,
            Err(_) => return PreparationCacheLiveness::Unknown,
        };
        if !same_preparation_root_version(&before, &after)
            || now() >= root_deadline
            || now() >= deadline
        {
            return PreparationCacheLiveness::Unknown;
        }
        if let Some(key) = key {
            live_keys.insert(key);
        }
    }
    PreparationCacheLiveness::Known(live_keys)
}

fn same_preparation_root_version(before: &std::fs::Metadata, after: &std::fs::Metadata) -> bool {
    if !before.is_dir()
        || !after.is_dir()
        || before.file_type().is_symlink()
        || after.file_type().is_symlink()
    {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;

        before.dev() == after.dev()
            && before.ino() == after.ino()
            && before.mtime() == after.mtime()
            && before.mtime_nsec() == after.mtime_nsec()
            && before.ctime() == after.ctime()
            && before.ctime_nsec() == after.ctime_nsec()
    }
    #[cfg(not(unix))]
    {
        let created_before = before.created().ok();
        let created_after = after.created().ok();
        let modified_before = before.modified().ok();
        let modified_after = after.modified().ok();
        created_before.is_some()
            && created_before == created_after
            && modified_before.is_some()
            && modified_before == modified_after
    }
}
