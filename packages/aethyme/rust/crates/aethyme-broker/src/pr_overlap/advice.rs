//! Advice about overlapping pull requests and inactive owners.

use super::*;

impl Broker {
    /// Cached observations only. Unknown or oversized owner sets are not
    /// evidence that nobody is tending a PR. No session-history/branch scan.
    pub(crate) fn inactive_pr_owner_advice(
        &self,
        now_ms: i64,
        agents: &[crate::AgentView],
    ) -> Vec<StatusAdvice> {
        let Some(listing) = self.cached_listing() else {
            return Vec::new();
        };
        if listing.fetched_at_ms <= 0
            || listing.fetched_at_ms > now_ms
            || now_ms.saturating_sub(listing.fetched_at_ms) > LIST_STALE_MS
        {
            return Vec::new();
        }
        let Some(repository) = listing
            .repository
            .as_deref()
            .filter(|name| !name.is_empty())
        else {
            return Vec::new();
        };
        let derived = agents
            .iter()
            .map(|agent| (agent.session.id, agent.derived_status))
            .collect();
        let active_branches = agents
            .iter()
            .filter(|agent| {
                matches!(
                    agent.derived_status,
                    crate::SessionStatus::Active | crate::SessionStatus::Idle
                )
            })
            .map(|agent| agent.session.branch.as_str())
            .collect::<std::collections::BTreeSet<_>>();
        let mut seen = std::collections::BTreeSet::new();
        listing.prs.iter().take(MAX_OPEN_PRS).filter_map(|pr| {
            if !seen.insert(pr.number) || pr.number <= 0 || active_branches.contains(pr.head.as_str()) {
                return None;
            }
            let owners = self.store_ref().pull_request_owner_cleanup_states(repository, pr.number).ok()?;
            if !all_pr_owners_inactive(&owners, &derived) {
                return None;
            }
            Some(StatusAdvice {
                id: "pr.inactive-recorded-owners",
                severity: StatusAdviceSeverity::Warning,
                reason: "all recorded PR owners are inactive",
                summary: format!("cached open PR #{} has no active recorded owner; review or reassign it", pr.number),
                session_id: None,
                queue_entry_id: None,
                evidence: vec![
                    format!("repository: {repository}; PR #{}; head branch: {}", pr.number, pr.head),
                    format!("cached listing timestamp: {}; checked at most {MAX_OPEN_PRS} PRs; listing may be incomplete", listing.fetched_at_ms),
                    format!("recorded owner sessions: {}", owners.iter().map(|(id, _)| id.to_string()).collect::<Vec<_>>().join(", ")),
                    "Closed, cleaned, stale or exited recorded owners; this cached observation does not establish that the PR remains open now.".into(),
                ],
                commands: Vec::new(),
            })
        }).collect()
    }

    pub(crate) fn pr_overlap_advice(&self, now_ms: i64) -> Vec<StatusAdvice> {
        let Ok(sessions) = self.store_ref().live_sessions() else {
            return Vec::new();
        };
        let mut advice = Vec::new();
        for session in sessions {
            let Some(check) = self.cached_pr_overlaps(&session, now_ms) else {
                continue;
            };
            if let Some(row) = overlap_advice(session.id, &check) {
                advice.push(row);
            }
        }
        advice
    }

    /// The one-line heads-up `start` and `adopt` print when a session already
    /// has committed work that overlaps an open PR. A fresh session has no
    /// change yet, so this is silent for it.
    pub(crate) fn pr_overlap_heads_up(&self, session: &crate::Session) -> Option<String> {
        heads_up(&self.cached_pr_overlaps(session, crate::clock::epoch_ms())?)
    }
}

pub(super) fn all_pr_owners_inactive(
    owners: &[(i64, Option<crate::SessionCleanupState>)],
    derived: &BTreeMap<i64, crate::SessionStatus>,
) -> bool {
    !owners.is_empty()
        && owners.len() <= 100
        && owners.iter().all(|(id, state)| match state {
            Some(crate::SessionCleanupState::Closed | crate::SessionCleanupState::Cleaned) => true,
            Some(crate::SessionCleanupState::Open) => matches!(
                derived.get(id),
                Some(crate::SessionStatus::Stale | crate::SessionStatus::Exited)
            ),
            None => false,
        })
}
