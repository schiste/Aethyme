//! Operations that still hold a session open.

use super::*;

impl Broker {
    /// Close one age-eligible session only after fresh lifecycle, activity,
    /// owner, and lease checks. The process snapshot is captured before the
    /// nonblocking lifecycle claim; its holder-event identity is then checked
    /// again under the claim and in the store transaction.
    /// Whether the session still owns an unresolved coordinated operation or
    /// guarded command, not counting guarded-exec receipts whose command
    /// provably died with an earlier boot. Read-only: such receipts are
    /// settled only once the session actually closes
    /// ([`Self::settle_dead_receipts_after_close`]).
    ///
    /// Only the live `exec` command moves a receipt on. The per-session
    /// operation guard does not prove a receipt of the current boot dead:
    /// the shared lock is close-on-exec so a detached child never pins it
    /// (`file_lock::SessionOperationGuard`), so a command's children can
    /// outlive the command that owns the receipt. A receipt that names
    /// another boot is the proof; one written without a boot id by an older
    /// version counts only when its last write predates the boot by
    /// [`crate::host_boot::PRE_BOOT_MARGIN_MS`]. `outcome_unknown` receipts
    /// stay blocking whatever their age: they mean "never retry blindly",
    /// not "still running".
    pub(crate) fn session_operations_unresolved_since_boot(
        &self,
        session_id: i64,
    ) -> Result<bool, crate::BrokerError> {
        self.session_operations_unresolved_excluding_orphans(session_id, None, false)
    }

    /// Whether all that still holds `session` is guarded commands whose
    /// outcome was lost to a restart, on a checkout the broker itself removed
    /// with nothing unsaved in it. The restart ended every process of those
    /// commands, and the parked record proves the kept branch holds all the
    /// checkout did (a missing path alone would not: its drive may be
    /// unmounted, so the directory it was in must exist too). For the lanes
    /// that then prove the branch landed, and no other: the outcome itself
    /// stays unknown and the receipts are untouched.
    pub(crate) fn only_lost_outcomes_hold(
        &self,
        session: &crate::Session,
    ) -> Result<bool, crate::BrokerError> {
        Ok(
            !self.session_operations_unresolved_excluding_orphans(session.id, None, true)?
                && std::path::Path::new(&session.worktree_path)
                    .parent()
                    .is_some_and(std::path::Path::is_dir)
                && self.parked_head(session).is_some(),
        )
    }

    /// The session's coordinated writes still marked `running` that went
    /// quiet for the stale grace and whose owner process (and recorded
    /// provider, if any) is proven gone. Only the keep decision ignores them:
    /// the rows keep their status, and a write whose outcome is ambiguous is
    /// still settled by `operations reconcile`. A process that cannot be
    /// proven gone, or a grace that cannot be read, leaves the operation
    /// counting. Nothing is run unless a quiet running write exists.
    pub(crate) fn orphaned_running_operations(
        &self,
        session_id: i64,
    ) -> Result<Vec<crate::CoordinatedOperation>, crate::BrokerError> {
        let grace_ms =
            crate::lease_liveness::LeaseLivenessPolicy::load(self.main_root()).stale_grace_ms;
        let cutoff = crate::clock::epoch_ms().saturating_sub(grace_ms);
        let quiet = self
            .store_ref()
            .running_operations_quiet_before(session_id, cutoff)?;
        if quiet.is_empty() {
            return Ok(Vec::new());
        }
        let _span = crate::phase_telemetry::span("session_orphaned_operations");
        Ok(quiet
            .into_iter()
            .filter(crate::operations::running_operation_orphaned)
            .collect())
    }

    pub(super) fn session_operations_unresolved_excluding_orphans(
        &self,
        session_id: i64,
        stale_receipts_before_ms: Option<i64>,
        ignore_lost_outcomes: bool,
    ) -> Result<bool, crate::BrokerError> {
        let orphaned = self
            .orphaned_running_operations(session_id)?
            .into_iter()
            .map(|operation| operation.id)
            .collect::<Vec<_>>();
        for _ in &orphaned {
            crate::phase_telemetry::add(
                "operation_orphaned_keep_skipped",
                std::time::Duration::ZERO,
            );
        }
        self.store_ref()
            .session_has_unresolved_operations_excluding(
                session_id,
                &crate::host_boot::BootEvidence::current(),
                stale_receipts_before_ms,
                &orphaned,
                ignore_lost_outcomes,
            )
    }
}
