//! Stale and dead operation receipts around a close.

use super::*;

impl Broker {
    /// [`Self::session_operations_unresolved_since_boot`], except that a
    /// guarded command's receipt still `starting` or `running` whose last
    /// write predates `stale_before_ms` is not counted (see the store's
    /// `session_has_unresolved_operations_ignoring_stale_receipts`).
    pub(crate) fn session_operations_unresolved_ignoring_stale_receipts(
        &self,
        session_id: i64,
        stale_before_ms: i64,
    ) -> Result<bool, crate::BrokerError> {
        self.session_operations_unresolved_excluding_orphans(
            session_id,
            Some(stale_before_ms),
            false,
        )
    }

    /// The keep decision of the lanes that judge a session whose holder is
    /// already proven gone or stale (checkout parking and retirement, and
    /// the session-close lanes): as
    /// [`Self::session_operations_unresolved_since_boot`], except that a
    /// guarded command's receipt left `starting` or `running` and not
    /// written for [`stale_receipt_quiet_ms`] (at least 24 h) is not counted.
    /// Receipts are not heartbeated and record no process, so nothing here
    /// proves the command dead. The guards are the long quiet period (well
    /// past any guarded-exec timeout), a recorded session pid still alive
    /// (usually NULL for agent-held sessions, so not relied on), and, in
    /// each lane, the checkout's artifact-use producer lock and its
    /// process-use or open-file checks, which keep a command that is in fact
    /// running. `outcome_unknown` receipts and coordinated operations count
    /// as before, and no row is rewritten.
    pub(crate) fn session_operations_unresolved_ignoring_dead_receipts(
        &self,
        session_id: i64,
    ) -> Result<bool, crate::BrokerError> {
        if !self.session_operations_unresolved_since_boot(session_id)? {
            return Ok(false);
        }
        let _span = crate::phase_telemetry::span("session_stale_receipts");
        if !stale_receipt_keep_ignorable(self.store_ref().session(session_id)?.pid) {
            return Ok(true);
        }
        let quiet_ms = stale_receipt_quiet_ms(super::super::strip_idle::artifact_max_age_ms(
            self.storage_context().host_state_dir.as_deref(),
        ));
        let stale_before = crate::clock::epoch_ms().saturating_sub(quiet_ms);
        let unresolved = self.session_operations_unresolved_excluding_orphans(
            session_id,
            Some(stale_before),
            false,
        )?;
        if !unresolved {
            crate::phase_telemetry::add("receipt_stale_keep_skipped", std::time::Duration::ZERO);
        }
        Ok(unresolved)
    }

    /// After a close, record once per operation that the session's keep
    /// ignored a `running` write whose owner is proven gone. The operation's
    /// status and outcome are not touched: only this fact is written.
    pub(super) fn record_orphaned_operations_after_close(&mut self, session_id: i64) {
        let orphaned = match self.orphaned_running_operations(session_id) {
            Ok(orphaned) => orphaned,
            Err(error) => {
                crate::warn_unrecorded(
                    "find orphaned running operations of a closed session",
                    Err::<(), _>(error),
                );
                return;
            }
        };
        if orphaned.is_empty() {
            return;
        }
        let grace_ms =
            crate::lease_liveness::LeaseLivenessPolicy::load(self.main_root()).stale_grace_ms;
        for operation in orphaned {
            if matches!(
                self.store_ref()
                    .operation_orphaned_event_recorded(session_id, operation.id),
                Ok(true)
            ) {
                continue;
            }
            let payload = crate::events::operation_orphaned_running_payload(&operation, grace_ms);
            crate::warn_unrecorded(
                "record an orphaned running operation",
                self.store().append_event(
                    crate::events::OPERATION_ORPHANED_RUNNING,
                    Some(session_id),
                    Some(&payload),
                ),
            );
        }
    }

    /// After a close, settle the session's receipts whose command died with
    /// an earlier boot, so they stop reading as running.
    pub(super) fn settle_dead_receipts_after_close(&mut self, session_id: i64) {
        match self.store().abandon_dead_guarded_exec_receipts(
            session_id,
            &crate::host_boot::BootEvidence::current(),
        ) {
            Ok(settled) => {
                for _ in 0..settled {
                    crate::phase_telemetry::add(
                        "guarded_exec_receipts_abandoned_pre_boot",
                        std::time::Duration::ZERO,
                    );
                }
            }
            Err(error) => crate::warn_unrecorded(
                "settle guarded exec receipts of a closed session",
                Err::<(), _>(error),
            ),
        }
    }
}
