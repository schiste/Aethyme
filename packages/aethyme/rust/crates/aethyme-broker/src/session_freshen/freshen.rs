//! Freshening a stale session branch.

use super::*;

impl Broker {
    /// Whether a read of the remote default branch shows it at the commit the
    /// tracking ref holds, so fetching would change nothing. Records the proof
    /// like `push` does, and only where `push` would trust such a read (the
    /// fetch and push endpoints are one). `Ok(false)` whenever it cannot be
    /// told; `Err` when the remote cannot be read at all, as a fetch would fail.
    pub(super) fn default_branch_proven_unmoved(
        &mut self,
        default: &crate::session_push::TrackedDefault,
    ) -> Result<bool, String> {
        if !crate::session_push::push_fetch_skip_unmoved_enabled()
            || !crate::session_push::fetch_and_push_share_endpoint(
                self.repo_handle(),
                &default.remote,
            )
        {
            return Ok(false);
        }
        let _span = crate::phase_telemetry::span("freshen_default_branch_unmoved_check");
        let Some(tracking) = self.repo_handle().resolve_ref(&default.tracking_ref) else {
            return Ok(false);
        };
        let remote_ref = format!("refs/heads/{}", default.branch);
        let started_at_ms = crate::clock::epoch_ms();
        let seen = self
            .repo_handle()
            .remote_fetch_ref_oids(&default.remote, std::slice::from_ref(&remote_ref))
            .map_err(|error| format!("cannot read the remote default branch ({error})"))?;
        let unmoved = seen
            .get(&remote_ref)
            .and_then(|oid| oid.as_deref())
            .is_some_and(|remote| remote.eq_ignore_ascii_case(&tracking));
        if unmoved {
            self.record_default_branch_unmoved(default, started_at_ms);
        }
        Ok(unmoved)
    }

    /// Freshen `session_id`'s branch when it is stale; see the module docs.
    /// Never errors: a conflict is `refusal`, everything else is a report.
    pub(crate) fn freshen_session_branch(
        &mut self,
        session_id: i64,
        stage: FreshenStage,
    ) -> FreshenOutcome {
        // A stale refusal from an earlier call on this thread must not leak
        // into this one.
        LAST_REFUSAL.with(|slot| *slot.borrow_mut() = None);
        forget_freshening_fetch();
        let (report, refusal) = self.freshen_inner(session_id, stage, FreshenReport::new(stage));
        if refusal.is_some() {
            LAST_REFUSAL.with(|slot| *slot.borrow_mut() = Some(report.clone()));
        }
        FreshenOutcome { report, refusal }
    }
}
