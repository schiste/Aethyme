//! When a background lane is promoted.

use super::*;

/// Whether a lane whose run of yields so far is `previous` should queue now
/// rather than yield once more.
fn background_lane_due_for_promotion(previous: Option<BackgroundYields>, now_ns: u128) -> bool {
    previous.is_some_and(|previous| {
        previous.count >= BACKGROUND_YIELD_COUNT
            || now_ns.saturating_sub(previous.since_ns) >= BACKGROUND_YIELD_LIMIT.as_nanos()
    })
}

/// A queued waiter exists: yield once more, or, when the lane has yielded long
/// enough, queue for a bounded turn.
#[track_caller]
pub(super) fn yield_or_promote_background_lane(
    main_root: &Path,
    lane: &'static str,
) -> io::Result<Option<ExclusiveFileLock>> {
    let now_ns = host_monotonic_ns();
    let record = background_yields_path(main_root, lane, true);
    // A record from before a reboot (its start lies in the future) restarts.
    let previous = record
        .as_deref()
        .and_then(read_background_yields)
        .filter(|previous| previous.since_ns <= now_ns);
    let yielding_for_ms = previous.map_or(0, |previous| {
        u64::try_from(now_ns.saturating_sub(previous.since_ns) / 1_000_000).unwrap_or(u64::MAX)
    });
    let detached = detached_background_worker();
    let context = if detached { "detached" } else { "inline" };
    let due = background_lane_due_for_promotion(previous, now_ns);
    // Inline, a lane never waits: it yields, and its streak keeps growing
    // until a detached worker pass promotes it.
    if !due || !detached {
        let yields = BackgroundYields {
            since_ns: previous.map_or(now_ns, |previous| previous.since_ns),
            count: previous.map_or(1, |previous| previous.count.saturating_add(1)),
        };
        if let Some(record) = &record {
            write_background_yields(record, yields);
        }
        crate::phase_telemetry::add("lifecycle_lock_yielded_to_waiter", Duration::ZERO);
        crate::phase_telemetry::attach(
            "lifecycle_lock_background",
            serde_json::json!({
                "lane": lane,
                "context": context,
                "outcome": "yielded",
                "consecutive_yields": yields.count,
                "yielding_for_ms": yielding_for_ms,
                "promotion_deferred_to_detached_worker": due,
            }),
        );
        return Ok(None);
    }
    // Promoted: the run of yields ends here whatever the wait's outcome.
    clear_background_yields(main_root, lane);
    // Waiting while holding the GC lock would make a foreground GC-lock
    // waiter lose to background work, so that wait is capped instead of the
    // GC lock being released: the GC lock guards a pass's journaled plan, and
    // re-validating every plan after re-taking it is not provably safe here.
    let capped_by_gc_lock = crate::gc::this_process_holds_gc_lock();
    let ceiling = if capped_by_gc_lock {
        BACKGROUND_PROMOTED_WAIT_UNDER_GC_LOCK
    } else {
        BACKGROUND_PROMOTED_WAIT
    };
    let wait = crate::git::active_git_deadline().map_or(ceiling, |deadline| {
        ceiling.min(deadline.saturating_duration_since(Instant::now()))
    });
    let started = Instant::now();
    let mut observation = LifecycleQueueObservation::default();
    let result = acquire_lifecycle_lock_in_turn(
        main_root,
        wait,
        started,
        &mut observation,
        LifecycleClaimKind::Promoted,
    );
    let waited = started.elapsed();
    crate::phase_telemetry::add("lifecycle_lock_promoted_wait", waited);
    crate::phase_telemetry::attach(
        "lifecycle_lock_background",
        serde_json::json!({
            "lane": lane,
            "context": context,
            "promoted_capped_gc_lock": capped_by_gc_lock,
            "outcome": match &result {
                Ok(_) => "promoted_acquired",
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => "promoted_timeout",
                Err(_) => "promoted_failed",
            },
            "consecutive_yields": previous.map_or(0, |previous| previous.count),
            "yielding_for_ms": yielding_for_ms,
            "promoted_wait_ms": u64::try_from(waited.as_millis()).unwrap_or(u64::MAX),
            "queue_position_at_enqueue": observation.position_at_enqueue,
        }),
    );
    match result {
        Ok(mut lock) => {
            lock.lifecycle_held_since = Some((Instant::now(), LifecycleClaimKind::Promoted));
            lock.lifecycle_holder = Some((lane, std::panic::Location::caller()));
            Ok(Some(lock))
        }
        // A turn that did not come within the bound is an ordinary busy
        // answer: the lane retries on its next pass.
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => Ok(None),
        Err(error) => Err(error),
    }
}
