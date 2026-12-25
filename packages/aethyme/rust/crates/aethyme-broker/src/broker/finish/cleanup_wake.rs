//! Measuring the checkout before closing and waking its cleanup after.

use super::*;

impl Broker {
    /// Measure a session's checkout without holding the lifecycle claim, as
    /// a size record keyed by its recorded path. A missing checkout or a walk
    /// that fails records nothing, which the plan reads exactly as it read a
    /// failed walk: size unknown (and zero for a checkout that is gone).
    pub(super) fn measure_checkout_before_lifecycle_claim(
        &self,
        session: &Session,
    ) -> crate::measurement::SizeRecords {
        let _span = crate::phase_telemetry::span("finish_size_walk_unlocked");
        let mut records = crate::measurement::SizeRecords::default();
        let path = Path::new(&session.worktree_path);
        // Bounded: the size only feeds the reported `reclaimed_bytes`, and
        // on the busiest repository the unbounded walk took 14 to 45 s of
        // each 60 s finish. A walk that runs out records nothing (size
        // unknown, reported as 0), exactly like a walk that failed.
        let deadline = std::time::Instant::now() + FINISH_SIZE_WALK_BUDGET;
        let usage = if path.exists() {
            crate::disk_headroom::directory_usage_bounded(path, deadline)
        } else {
            None
        };
        if usage.is_none() && path.exists() && std::time::Instant::now() >= deadline {
            crate::phase_telemetry::add(
                "finish_size_walk_budget_stopped",
                std::time::Duration::ZERO,
            );
        }
        if let Some(usage) = usage {
            records.record_usage(
                &session.worktree_path,
                usage.bytes,
                Some(usage.inodes),
                now_ms(),
            );
        }
        records
    }

    /// Queue post-close checkout cleanup. When another process already holds
    /// the GC lock, say so in `cleanup` so a JSON reader can tell reclaim was
    /// deferred to it rather than skipped. That is the expected case while
    /// the background worker runs, and the request is durable in the close
    /// outbox, so it prints no warning; only a real failure does.
    pub(in super::super) fn wake_checkout_cleanup_after_close(
        &mut self,
        session_id: i64,
        cleanup: &mut FinishCleanupReport,
    ) {
        match self.request_checkout_cleanup_after_close(session_id) {
            Ok(crate::gc::PostCloseCleanupWake::Queued) => {}
            Ok(crate::gc::PostCloseCleanupWake::DeferredToHolder { pid }) => {
                cleanup.reclaim_deferred = true;
                cleanup.reclaim_worker_pid = pid.trim().parse().ok();
            }
            Err(error) => {
                crate::warn_unrecorded("wake post-close checkout cleanup", Err::<(), _>(error));
            }
        }
    }
}

pub(super) fn checkout_cleanup_request_policy_for(
    origin: SessionOrigin,
    retention: &crate::RetentionPolicy,
    auto_remove: bool,
) -> Option<CheckoutCleanupRequestPolicy> {
    if origin != SessionOrigin::Spawned
        || !retention.auto_cleanup_worktrees_on_finish
        || !auto_remove
    {
        return None;
    }
    Some(CheckoutCleanupRequestPolicy {
        grace_hours: retention.closed_worktree_grace_hours,
        compact_checkout: retention.compact_closed_worktrees,
    })
}

pub(super) fn finish_retention_warning(
    deadline_active: bool,
    retention_audit: impl FnOnce() -> Result<CleanupRetention, BrokerOpError>,
) -> Result<Option<String>, BrokerOpError> {
    if deadline_active {
        return Ok(Some(
            "retention audit deferred because finish has a command-scoped Git deadline; inspect with `aethyme broker gc plan`"
                .into(),
        ));
    }

    let retention = retention_audit()?;
    Ok(cleanup_retention_warning(&retention))
}
