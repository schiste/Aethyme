//! The previous session's ownership boundary.

use super::*;

impl Broker {
    /// The previous session's ownership boundary, when it still owns commits
    /// at `head` that were not delivered. `None` leaves the new session's
    /// baseline at `head`.
    ///
    /// The answer is the plan's against the integration view, minus the
    /// commits reachable from the fetched remote default branch, where pull
    /// requests land. Only reachability counts there: a patch match cannot say
    /// whether a commit is the one that landed or the same change applied
    /// again after a revert, so squash- and rebase-landed work stays carried.
    ///
    /// The plan drops the boundary when nothing is pending, so a commit it
    /// matches by patch on integration keeps its owner only while another one
    /// is pending. Reachability takes such siblings out of the count, and a
    /// patch match is no proof, so when it did and nothing else is pending,
    /// every owned commit left that integration does not hold by ancestry or
    /// an exact sync merge keeps the boundary and is what is counted. When it
    /// took nothing out, the answer is exactly the plan's.
    ///
    /// Leaving out an undelivered commit is not a display error. The new
    /// session's `diff_base`, `adoption_base` and `adopted_head` all become
    /// `head`, so submit replays nothing and the unsubmitted and unpushed
    /// guards of `finish` no longer see the work.
    ///
    /// `refs/remotes/origin/HEAD` names the default branch (the main
    /// checkout's `@{upstream}` can be a session's own pushed branch), and
    /// origin is trusted as the landing remote, as auto-cleanup trusts it.
    /// Without it, when it names the previous session's own branch, or when it
    /// cannot be read, the answer is integration's alone.
    pub(crate) fn carried_ownership(
        &self,
        previous: &Session,
        head: &str,
    ) -> Option<AdoptCarriedOwnership> {
        let _span = crate::phase_telemetry::span("adopt_carried_ownership");
        let mut hashed = 0;
        let own_branch = format!("refs/remotes/origin/{}", previous.branch);
        let default_tip = self
            .remote_default_ref_and_tip()
            .filter(|(reference, _)| *reference != own_branch)
            .map(|(_, commit)| commit);
        let pending = self.undelivered_owned(previous, head, default_tip.as_deref(), &mut hashed);
        crate::phase_telemetry::attach(
            "adopt_ownership",
            serde_json::json!({ "carried_commits_hashed": hashed }),
        );
        if pending.is_err() {
            crate::phase_telemetry::add("adopt_carried_ownership_error", Duration::ZERO);
        }
        let (baseline, pending_owned_commits) = pending.ok()?.filter(|(_, count)| *count > 0)?;
        Some(AdoptCarriedOwnership {
            from_session: previous.id,
            baseline,
            pending_owned_commits,
        })
    }

    pub(super) fn undelivered_owned(
        &self,
        session: &Session,
        head: &str,
        default_tip: Option<&str>,
        hashed: &mut usize,
    ) -> Result<Option<(String, usize)>, BrokerOpError> {
        let repo = self.repo_handle();
        let (_, integration) = self.integration_head_snapshot()?;
        let checkpoint = OwnershipCheckpoint::select(repo, session, head);
        let Some(range) = OwnedRange::select(repo, &checkpoint, head, &integration) else {
            return Ok(None);
        };
        // A default branch that cannot be read proves nothing, and must not
        // cost the answer integration gives without it.
        let beyond_both = default_tip.and_then(|tip| {
            let outside = range.owned_outside(repo, head, &[&integration, tip]).ok();
            if outside.is_none() {
                crate::phase_telemetry::add("adopt_carried_default_unreadable", Duration::ZERO);
            }
            outside
        });
        let read_default = beyond_both.is_some();
        let outside = match beyond_both {
            Some(outside) => outside,
            None => range.owned_outside(repo, head, &[&integration])?,
        };
        let states = self.states_outside(&outside, &integration, range.baseline(), hashed)?;
        let count = |keep: fn(&SubmissionIntegrationState) -> bool| {
            states.iter().filter(|(_, state)| keep(state)).count()
        };
        let mut kept = count(|state| *state == SubmissionIntegrationState::Pending);
        if kept == 0 && read_default {
            let unproven =
                count(|state| *state != SubmissionIntegrationState::AlreadyIntegratedByAncestry);
            // A listing that fails cannot say nothing was taken out.
            let subtracted = || {
                range
                    .owned_outside(repo, head, &[&integration])
                    .map_or(true, |all| all.len() > outside.len())
            };
            if unproven > 0 && subtracted() {
                kept = unproven;
            }
        }
        Ok(Some((range.baseline().to_string(), kept)))
    }
}
