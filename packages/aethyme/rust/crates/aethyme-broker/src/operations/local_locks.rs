//! The local write lock and read lanes.

use super::*;

/// Acquire both the common-directory lane and canonical remote compatibility
/// lane exclusively, as a repository-wide coordinated writer does.
#[cfg(test)]
pub(crate) fn try_acquire_local_repository_write_lock(
    main_root: &Path,
    checkout: &crate::GitRepo,
) -> Result<Option<(String, RepositoryWriteLock)>, BrokerOpError> {
    try_acquire_local_repository_write_lock_as(main_root, checkout, "internal", None)
}

/// Acquire both lanes like `try_acquire_local_repository_write_lock`, naming the holder. These
/// holds have no journal row, so the record written next to each lock is the
/// only way a coordinated writer waiting behind them can say who it waits for.
pub(crate) fn try_acquire_local_repository_write_lock_as(
    main_root: &Path,
    checkout: &crate::GitRepo,
    kind: &str,
    session_id: Option<i64>,
) -> Result<Option<(String, RepositoryWriteLock)>, BrokerOpError> {
    let Some(repository) = local_repository_coordination_key(checkout, None)? else {
        return Ok(None);
    };
    let key = git_scopes::common_lock_key(checkout.root())?;
    let Some(mut common) = RepositoryWriteLock::try_acquire_nonblocking(main_root, &key)? else {
        return Ok(None);
    };
    common.record_holder(
        repository_write_lock_path(main_root, &key),
        kind,
        session_id,
        None,
    );
    Ok(
        RepositoryWriteLock::try_acquire_nonblocking(main_root, &repository)?.map(|mut lock| {
            lock.record_holder(
                repository_write_lock_path(main_root, &repository),
                kind,
                session_id,
                None,
            );
            lock._compatibility_guard = Some(Box::new(common));
            (repository, lock)
        }),
    )
}

/// Take the common-directory and repository lanes in their shared form,
/// without waiting: the form every narrow Git writer (a strict push or fetch,
/// a session-branch commit) already holds, so those writers never queue
/// behind it. It excludes only an exclusive (repository-wide) writer, the one
/// kind that can change the history view (replace refs, grafts, shallow).
///
/// It yields to a wide writer that is already waiting: if a wide-intent lock
/// is held, it gives up instead of delaying that writer, so narrow writers
/// queued behind the wide one wait no longer. Shared holders write no holder
/// record; callers hold this for one short check, never across slow work.
pub(crate) fn try_acquire_local_repository_read_lanes(
    main_root: &Path,
    checkout: &crate::GitRepo,
) -> Result<Option<(String, RepositoryWriteLock)>, BrokerOpError> {
    let Some(repository) = local_repository_coordination_key(checkout, None)? else {
        return Ok(None);
    };
    let key = git_scopes::common_lock_key(checkout.root())?;
    for intent in [wide_intent_key(&key), wide_intent_key(&repository)] {
        if RepositoryWriteLock::try_acquire_nonblocking_mode(main_root, &intent, true)?.is_none() {
            return Ok(None);
        }
    }
    let Some(common) = RepositoryWriteLock::try_acquire_nonblocking_mode(main_root, &key, true)?
    else {
        return Ok(None);
    };
    Ok(
        RepositoryWriteLock::try_acquire_nonblocking_mode(main_root, &repository, true)?.map(
            |mut lock| {
                lock._compatibility_guard = Some(Box::new(common));
                (repository, lock)
            },
        ),
    )
}
