//! Conflicts between promoted work and the sessions still open.

use super::*;

impl Broker {
    /// Detect live-session leases that overlap already-promoted work on
    /// the integration branch. This intentionally does NOT keep leases for
    /// cleaned sessions alive: closed-session rows remain purged, and the
    /// promoted branch is its own conflict surface.
    pub(in super::super) fn promoted_conflicts(
        &self,
    ) -> Result<Vec<PromotedConflict>, BrokerOpError> {
        Ok(self.promoted_conflicts_within(None)?.0)
    }

    /// [`Self::promoted_conflicts`], stopping at `deadline`. The flag is true
    /// when it stopped before judging every leased session, so a caller can
    /// say the list is incomplete rather than that there is nothing more.
    pub(in super::super) fn promoted_conflicts_within(
        &self,
        deadline: Option<std::time::Instant>,
    ) -> Result<(Vec<PromotedConflict>, bool), BrokerOpError> {
        use std::collections::{BTreeMap, BTreeSet};

        use crate::leases::{LeaseIgnoreRules, paths_overlap};

        let Some(integration) = self.integration_tip() else {
            return Ok((Vec::new(), false));
        };
        let rules = LeaseIgnoreRules::load(&self.main_root);
        let mut leases_by_session: BTreeMap<i64, Vec<String>> = BTreeMap::new();
        for lease in self.store.active_leases()? {
            if !rules.is_ignored(&lease.path) {
                leases_by_session
                    .entry(lease.session_id)
                    .or_default()
                    .push(lease.path);
            }
        }
        if leases_by_session.is_empty() {
            return Ok((Vec::new(), false));
        }

        let mut conflicts = BTreeSet::new();
        for session in self.store.live_sessions()? {
            if !matches!(
                session.status,
                SessionStatus::Active | SessionStatus::Idle | SessionStatus::Stale
            ) {
                continue;
            }
            let Some(session_paths) = leases_by_session.get(&session.id) else {
                continue;
            };
            if deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline) {
                return Ok((conflicts.into_iter().collect(), true));
            }
            let Ok(checkout) = GitRepo::discover(Path::new(&session.worktree_path)) else {
                continue;
            };
            let Ok(session_head) = checkout.head_commit() else {
                continue;
            };
            if self.submitted_head_is_represented_on(session.id, &session_head, &integration)? {
                continue;
            }
            let Ok(base) = checkout.merge_base(&integration, "HEAD") else {
                continue;
            };
            if base == integration {
                continue;
            }
            let Ok(promoted_paths) = self.repo.changed_between(&base, &integration) else {
                continue;
            };
            for promoted_path in promoted_paths
                .into_iter()
                .filter(|path| !rules.is_ignored(path))
            {
                for session_path in session_paths {
                    if !paths_overlap(session_path, &promoted_path) {
                        continue;
                    }
                    let path = if session_path.len() >= promoted_path.len() {
                        session_path.clone()
                    } else {
                        promoted_path.clone()
                    };
                    conflicts.insert(PromotedConflict {
                        session_id: session.id,
                        path,
                        session_path: session_path.clone(),
                        promoted_path: promoted_path.clone(),
                    });
                }
            }
        }
        Ok((conflicts.into_iter().collect(), false))
    }
}
