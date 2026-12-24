//! Claiming the lifecycle lock without waiting.

use super::*;

/// Make a nonblocking claim for a checkout lifecycle operation on behalf of
/// the background `lane` (a short lowercase name such as `retire`).
///
/// Admission paths use this when queueing behind a remover could outlive the
/// caller's bounded maintenance window. `None` means another lifecycle claim
/// is active; path and inode changes remain errors.
///
/// Queued waiters outrank it: while any live ticket is queued it returns
/// `None` without touching the lock. That yielding is bounded per lane: once
/// the lane has yielded [`BACKGROUND_YIELD_COUNT`] times in a row, or for
/// [`BACKGROUND_YIELD_LIMIT`], its next attempt inside a
/// [`DetachedBackgroundWorker`] takes a ticket and waits its turn for at most
/// [`BACKGROUND_PROMOTED_WAIT`] ([`BACKGROUND_PROMOTED_WAIT_UNDER_GC_LOCK`]
/// while this process holds the GC lock), so a queue that is never empty
/// cannot starve retirement, cleanup or GC. Inline in a foreground command it
/// never waits: it yields and the streak carries over to the next detached
/// pass. A [`ForegroundLifecycleTryClaim`] scope on this thread skips the
/// yielding.
#[track_caller]
pub(crate) fn try_acquire_repository_lifecycle_lock(
    main_root: &Path,
    lane: &'static str,
) -> io::Result<Option<ExclusiveFileLock>> {
    if nonblocking_claims_declined() {
        return Ok(None);
    }
    let path = repository_lifecycle_lock_path(main_root)?;
    if !foreground_try_claim_active()
        && let Some(directory) = existing_lifecycle_waiters_directory(main_root)
        && scan_lifecycle_queue(&directory, None, None).live > 0
    {
        return yield_or_promote_background_lane(main_root, lane);
    }
    let file = open_lock_file_nofollow(&path)?;
    let Some(mut lock) = ExclusiveFileLock::try_acquire(file)? else {
        return Ok(None);
    };
    if repository_lifecycle_lock_path(main_root)? != path {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "broker lifecycle lock path changed while it was acquired",
        ));
    }
    verify_named_lock_file(&path, &lock.file)?;
    record_lifecycle_holder(&lock, LifecycleClaimKind::Nonblocking);
    clear_background_yields(main_root, lane);
    // Counted, not attached: the `lifecycle_lock` object describes the
    // command's queued claims, which a maintenance claim must not overwrite.
    crate::phase_telemetry::add("lifecycle_lock_nonblocking_acquired", Duration::ZERO);
    lock.lifecycle_held_since = Some((Instant::now(), LifecycleClaimKind::Nonblocking));
    lock.lifecycle_holder = Some((lane, std::panic::Location::caller()));
    Ok(Some(lock))
}

/// A host-wide storage maintenance claim of one repository's lifecycle
/// lock (the storage worker moving that repository's recovery archives):
/// try once, never queue and never promote, and step aside while anyone
/// waits for the lock. `None` means busy. Unlike
/// [`try_acquire_repository_lifecycle_lock`] it keeps no yield streak: the
/// storage worker simply tries the archive again on a later pass.
#[track_caller]
pub(crate) fn try_acquire_repository_lifecycle_lock_for_storage(
    main_root: &Path,
) -> io::Result<Option<ExclusiveFileLock>> {
    if nonblocking_claims_declined() {
        return Ok(None);
    }
    let path = repository_lifecycle_lock_path(main_root)?;
    if let Some(directory) = existing_lifecycle_waiters_directory(main_root)
        && scan_lifecycle_queue(&directory, None, None).live > 0
    {
        return Ok(None);
    }
    let file = open_lock_file_nofollow(&path)?;
    let Some(mut lock) = ExclusiveFileLock::try_acquire(file)? else {
        return Ok(None);
    };
    if repository_lifecycle_lock_path(main_root)? != path {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "broker lifecycle lock path changed while it was acquired",
        ));
    }
    verify_named_lock_file(&path, &lock.file)?;
    record_lifecycle_holder(&lock, LifecycleClaimKind::Nonblocking);
    lock.lifecycle_held_since = Some((Instant::now(), LifecycleClaimKind::Nonblocking));
    lock.lifecycle_holder = Some(("storage_placement", std::panic::Location::caller()));
    Ok(Some(lock))
}
