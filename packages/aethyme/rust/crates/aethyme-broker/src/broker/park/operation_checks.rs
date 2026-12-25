//! Whether an operation, a use lock or the identity forbids parking.

use super::*;

impl Broker {
    /// [`Self::session_operations_unresolved_ignoring_dead_receipts`], with a
    /// test seam that makes the lookup fail.
    pub(super) fn operations_unresolved_for_park(
        &self,
        session_id: i64,
    ) -> Result<bool, crate::BrokerError> {
        #[cfg(test)]
        if OPERATION_LOOKUP_FAILS.with(std::cell::Cell::get) {
            return Err(rusqlite::Error::InvalidQuery.into());
        }
        self.session_operations_unresolved_ignoring_dead_receipts(session_id)
    }

    /// Whether the owner of an unresolved operation of `session` may still be
    /// alive: a coordinated write whose owner pid (or recorded provider
    /// process) is not proven gone, or a recorded session pid still alive.
    /// Guarded-exec receipts record no process, so they never prove a live
    /// owner here.
    pub(super) fn unresolved_operation_owner_alive(
        &self,
        session: &Session,
    ) -> Result<bool, crate::BrokerError> {
        let _span = crate::phase_telemetry::span("checkout_park_operation_owner");
        if session.pid.is_some_and(crate::broker::session_pid_alive) {
            return Ok(true);
        }
        Ok(self
            .store_ref()
            .unresolved_write_operations(session.id)?
            .iter()
            .any(|operation| !crate::operations::operation_owner_proven_gone(operation)))
    }

    /// Try the checkout's artifact-use lock exclusively, past the markers of
    /// producers proved gone and past a leaked `pre_dispatch` marker quiet for
    /// the whole park idle window ([`PARK_IDLE_AFTER_MS`]); markers are never
    /// removed. A lock held right now is [`ParkRefusal::CheckoutBusy`]; markers
    /// not proved gone are [`ParkRefusal::CheckoutUnknownProducer`]. A failure
    /// to read the lock or its markers stays transient `CheckoutBusy` but is
    /// counted apart (`checkout_park_checkout_busy_error`). `under_claim`
    /// picks the span and is the only call that counts the passed markers, so
    /// one leaked marker counts once per park.
    pub(super) fn park_checkout_use_gate(
        primary_root: &Path,
        worktree: &Path,
        under_claim: bool,
    ) -> Result<crate::file_lock::artifact_use::ArtifactUseReclaimer, ParkRefusal> {
        use crate::file_lock::artifact_use::{ArtifactUseReclaimBlock, ArtifactUseReclaimTry};
        let _span = crate::phase_telemetry::span(if under_claim {
            "checkout_park_artifact_use_claim"
        } else {
            "checkout_park_artifact_use_precheck"
        });
        let quiet = Duration::from_millis(u64::try_from(PARK_IDLE_AFTER_MS).unwrap_or(0));
        let (attempt, _exited, pre_dispatch) =
            crate::file_lock::artifact_use::try_artifact_use_reclaimer_past_leaked_producers(
                primary_root,
                worktree,
                quiet,
            )
            .map_err(|_| {
                crate::phase_telemetry::add("checkout_park_checkout_busy_error", Duration::ZERO);
                ParkRefusal::CheckoutBusy
            })?;
        for _ in 0..(if under_claim { pre_dispatch } else { 0 }) {
            crate::phase_telemetry::add(
                "checkout_park_artifact_use_pre_dispatch_passed",
                Duration::ZERO,
            );
        }
        match attempt {
            ArtifactUseReclaimTry::Acquired(lock) => Ok(lock),
            ArtifactUseReclaimTry::Blocked(ArtifactUseReclaimBlock::UnknownProducer { .. }) => {
                Err(ParkRefusal::CheckoutUnknownProducer)
            }
            ArtifactUseReclaimTry::Blocked(_) => Err(ParkRefusal::CheckoutBusy),
        }
    }

    /// Whether `worktree` is, right now, the checkout the session was
    /// judged on: a registered worktree (a fresh listing, not the run's
    /// cache) at this path, on the session branch, whose HEAD is the commit
    /// the judgement proved pushed.
    pub(super) fn checkout_identity_proven(
        &self,
        session: &Session,
        worktree: &Path,
        head: &str,
    ) -> bool {
        let _span = crate::phase_telemetry::span("checkout_park_identity_proof");
        let Ok(inventory) = self.repo_handle().worktree_inventory() else {
            return false;
        };
        let branch = format!("refs/heads/{}", session.branch);
        let Ok(path) = worktree.canonicalize() else {
            return false;
        };
        inventory.iter().any(|entry| {
            !entry.prunable
                && entry
                    .path
                    .canonicalize()
                    .is_ok_and(|entry_path| entry_path == path)
                && entry.branch.as_deref() == Some(branch.as_str())
                && entry.head.as_deref() == Some(head)
        })
    }
}
