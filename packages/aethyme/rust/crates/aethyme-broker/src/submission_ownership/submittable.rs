//! How many owned commits a submission would replay.

use super::*;

impl Broker {
    /// How many owned commits a submission against `base` would replay, when
    /// `base` is an ancestor of `session_head`: the plan's pending owned
    /// count, or 0 when the plan would be unsafe or cannot be judged.
    pub(crate) fn submittable_owned_commits(
        &self,
        session: &Session,
        session_head: &str,
        base: &str,
    ) -> usize {
        let mut hashed = 0;
        let count = self
            .submittable_owned(session, session_head, base, &mut hashed)
            .unwrap_or(0);
        crate::phase_telemetry::attach(
            "adopt_ownership",
            serde_json::json!({ "drift_commits_hashed": hashed }),
        );
        count
    }

    fn submittable_owned(
        &self,
        session: &Session,
        session_head: &str,
        base: &str,
        hashed: &mut usize,
    ) -> Result<usize, BrokerOpError> {
        let repo = self.repo_handle();
        let checkpoint = OwnershipCheckpoint::select(repo, session, session_head);
        let Some(range) = OwnedRange::select(repo, &checkpoint, session_head, base) else {
            return Ok(0);
        };
        let owned = range.owned_outside(repo, session_head, &[base])?;
        if owned.is_empty() {
            return Ok(0);
        }
        // The plan is safe only when no commit in it is ambiguous, and a plan
        // without an accepted checkpoint includes the inherited commits.
        let judged = if checkpoint.accepted.is_some() {
            owned.clone()
        } else {
            repo.commits_excluding_oldest(session_head, base)?
        };
        let states = self.states_outside(&judged, base, range.baseline(), hashed)?;
        if states
            .iter()
            .any(|(_, state)| *state == SubmissionIntegrationState::Ambiguous)
        {
            return Ok(0);
        }
        let owned = owned.into_iter().collect::<BTreeSet<_>>();
        Ok(states
            .iter()
            .filter(|(commit, state)| {
                *state == SubmissionIntegrationState::Pending && owned.contains(commit)
            })
            .count())
    }
}
