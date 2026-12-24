//! Acquiring the lock in queue order.

use super::*;

pub(super) fn acquire_lifecycle_lock_in_turn(
    main_root: &Path,
    wait: Duration,
    started: Instant,
    observation: &mut LifecycleQueueObservation,
    kind: LifecycleClaimKind,
) -> io::Result<ExclusiveFileLock> {
    let path = repository_lifecycle_lock_path(main_root)?;
    let deadline = started + wait;
    let mut next_notice = started + LIFECYCLE_WAIT_NOTICE_AFTER;
    // Best effort: a waiter that cannot keep a ticket still waits, unordered.
    let mut ticket = LifecycleTicket::enqueue(main_root, wait);
    let mut liveness = LifecycleLivenessCache::default();
    if let Some(ticket) = &ticket {
        let view =
            scan_lifecycle_queue(&ticket.directory, Some(ticket.rank()), Some(&mut liveness));
        observation.position_at_enqueue = view.ahead;
        observation.length_at_enqueue = view.live;
        observation.ticketed = true;
    }
    loop {
        let ahead = match ticket.as_mut() {
            Some(ticket) => {
                ticket.heartbeat();
                let view = scan_lifecycle_queue(
                    &ticket.directory,
                    Some(ticket.rank()),
                    Some(&mut liveness),
                );
                ticket.observe(&view);
                observation.passed_by = ticket.passed_by.len();
                observation.aged = ticket.aged;
                view.ahead
            }
            None => 0,
        };
        if ahead == 0 {
            let file = open_lock_file_nofollow(&path)?;
            if let Some(lock) = ExclusiveFileLock::try_acquire(file)? {
                // Revalidate the primary-root-derived location after acquiring
                // the persistent file. This catches a replaced runtime path or
                // lock name before the claim is used for a destructive action.
                if repository_lifecycle_lock_path(main_root)? != path {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "broker lifecycle lock path changed while it was acquired",
                    ));
                }
                verify_named_lock_file(&path, &lock.file)?;
                // Leave the queue only once the lock is ours, so no background
                // claim slips in between.
                drop(ticket.take());
                record_lifecycle_holder(&lock, kind);
                return Ok(lock);
            }
        }
        if observation.waited_behind.is_none() {
            observation.waited_behind = live_lifecycle_holder_operation(&path);
        }
        let now = Instant::now();
        if now >= deadline {
            let queued = ticket.as_ref().map_or(0, |ticket| {
                scan_lifecycle_queue(&ticket.directory, Some(ticket.rank()), None).live
            });
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                format!(
                    "another broker lifecycle operation holds {}: {}; {}; waited {} s, retry this command after it finishes",
                    path.display(),
                    describe_lifecycle_holder(&path),
                    describe_lifecycle_queue(queued, ahead, observation),
                    started.elapsed().as_secs(),
                ),
            ));
        }
        // Background lanes stay quiet; their telemetry says they waited.
        if kind == LifecycleClaimKind::Foreground && now >= next_notice {
            eprintln!(
                "waiting for the repository lifecycle lock: {}; {} ahead of this command in the queue; waited {} of at most {} s",
                describe_lifecycle_holder(&path),
                ahead,
                started.elapsed().as_secs(),
                wait.as_secs(),
            );
            next_notice = now + LIFECYCLE_WAIT_NOTICE_EVERY;
        }
        thread::sleep(lifecycle_poll_interval(ahead).min(deadline.saturating_duration_since(now)));
    }
}

/// The queue, in words for a refusal: how many others wait and where this
/// command stood.
fn describe_lifecycle_queue(
    queued: usize,
    ahead: usize,
    observation: &LifecycleQueueObservation,
) -> String {
    if !observation.ticketed {
        return "the waiter queue was unavailable, so this command waited unordered".into();
    }
    format!(
        "{queued} other command(s) are waiting for it, {ahead} of them ahead of this one \
         ({} ahead when it queued)",
        observation.position_at_enqueue
    )
}

/// The host's monotonic clock in nanoseconds (`CLOCK_MONOTONIC`): shared by
/// every process on this host and unaffected by wall-clock changes, so ticket
/// order and staleness survive the clock being set forward or back. It
/// restarts at boot; tickets from before a reboot belong to dead processes.
#[cfg(unix)]
pub(crate) fn host_monotonic_ns() -> u128 {
    // SAFETY: timespec is plain integers (and, on some targets, padding), for
    // which all-zero bytes are a valid value.
    let mut now: libc::timespec = unsafe { std::mem::zeroed() };
    // SAFETY: `now` is a valid, writable timespec for the duration of the call.
    if unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut now) } != 0 {
        return 0;
    }
    u128::try_from(now.tv_sec).unwrap_or(0) * 1_000_000_000
        + u128::try_from(now.tv_nsec).unwrap_or(0)
}

#[cfg(not(unix))]
pub(crate) fn host_monotonic_ns() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos())
}
