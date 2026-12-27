//! Auditing changed paths against the active leases.

use super::*;

impl Broker {
    /// The active leases as [`Self::refresh_leases_including`] with `acting`
    /// would leave them, computed without writing: each coordinating
    /// session's implicit leases are replaced by the paths it changed now.
    pub(crate) fn leases_as_refreshed(
        &self,
        acting: i64,
    ) -> Result<Vec<crate::types::Lease>, BrokerOpError> {
        use crate::leases::LeaseIgnoreRules;

        let rules = LeaseIgnoreRules::load(&self.main_root);
        let refs = self.baseline_refs();
        let mut coordinating = self.coordinating_session_ids()?;
        coordinating.insert(acting);
        let mut refreshed = std::collections::BTreeMap::new();
        for session in self.store.live_sessions()? {
            if !coordinating.contains(&session.id) {
                continue;
            }
            if let Some(paths) =
                implicit_lease_paths(&session, &rules, &refs, ChangedFilesScan::Acting)
            {
                refreshed.insert(session.id, paths);
            }
        }
        let now = now_ms();
        let mut leases: Vec<crate::types::Lease> = self
            .store
            .active_leases()?
            .into_iter()
            .filter(|lease| {
                !(lease.kind == LeaseKind::Implicit && refreshed.contains_key(&lease.session_id))
            })
            .collect();
        for (session_id, paths) in refreshed {
            leases.extend(paths.into_iter().map(|path| crate::types::Lease {
                id: 0,
                session_id,
                path,
                kind: LeaseKind::Implicit,
                created_at: now,
                expires_at: None,
                released_at: None,
            }));
        }
        Ok(leases)
    }

    /// [`Self::lease_holders`] from a liveness snapshot, persisting no
    /// status transition.
    pub(crate) fn lease_holders_snapshot(&self) -> Result<LeaseHolders, BrokerOpError> {
        let mut live = self
            .agents_snapshot(crate::clock::epoch_ms())?
            .into_iter()
            .filter(|agent| {
                matches!(
                    agent.derived_status,
                    SessionStatus::Active | SessionStatus::Idle
                )
            })
            .map(|agent| (agent.session.id, agent.derived_status))
            .collect::<std::collections::HashMap<_, _>>();
        for session_id in self.sessions_released_by_grace()? {
            live.remove(&session_id);
        }
        Ok(LeaseHolders::new(live))
    }

    pub(in super::super) fn audit_paths(
        &mut self,
        session_id: i64,
        base: &str,
        head: &str,
        changed: Vec<String>,
        allow_implicit: bool,
        // Submit only: classify whether this session's edits conflict with
        // each overlapping holder's, and report that severity. Guarded exec
        // reports the overlap alone, like a lease claim. Neither refuses.
        classify_conflicts: bool,
    ) -> Result<OwnershipAuditReport, BrokerOpError> {
        let leases = self.store.active_leases()?;
        let mut audit =
            self.audit_ownership_paths(session_id, &changed, &leases, allow_implicit)?;
        if !audit.overlapping.is_empty() {
            let live_holders = self.lease_holders()?;
            if classify_conflicts {
                // A lease refresh pairs only sessions still working, so a stale
                // holder's pair with this session may never have been classified.
                // Classify just this session's pairs with its blockers: bounded by
                // the blockers, and the verdict tells the agent whether the stale
                // work it overlaps would actually conflict.
                let holders: std::collections::BTreeSet<i64> = audit
                    .overlapping
                    .iter()
                    .map(|blocker| blocker.session_id)
                    .chain(std::iter::once(session_id))
                    .collect();
                let own: Vec<crate::Overlap> = crate::detect_overlaps(
                    &leases
                        .iter()
                        .filter(|lease| holders.contains(&lease.session_id))
                        .cloned()
                        .collect::<Vec<_>>(),
                )
                .into_iter()
                .filter(|overlap| {
                    overlap.session_a == session_id || overlap.session_b == session_id
                })
                .collect();
                self.classify_overlap_subset(&own)?;
                let overlaps = crate::detect_overlaps(&leases);
                audit.judge_on_conflicts(session_id, &live_holders, |holder| {
                    self.overlap_pair_between(&overlaps, session_id, holder)
                });
            } else {
                // Guarded exec: reported like an overlap on a claim.
                audit.report_overlaps(session_id, &live_holders);
            }
        }
        Ok(audit.into_report(session_id, base, head, changed))
    }

    /// The path checks of an ownership audit against `leases`. Another
    /// session's overlapping explicit lease is collected in `overlapping`
    /// for the caller to report.
    pub(super) fn audit_ownership_paths(
        &self,
        session_id: i64,
        changed: &[String],
        leases: &[crate::types::Lease],
        allow_implicit: bool,
    ) -> Result<PathAudit, BrokerOpError> {
        use crate::leases::{LeaseIgnoreRules, paths_overlap};

        let mut changed = changed.to_vec();
        changed.sort();
        changed.dedup();
        let rules = LeaseIgnoreRules::load(&self.main_root);
        let foreign = self.store.session_foreign_files(session_id)?;
        let mut audit = PathAudit::default();

        for path in changed.iter().filter(|path| !rules.is_ignored(path)) {
            let owns = leases.iter().any(|lease| {
                lease.session_id == session_id
                    && (allow_implicit || lease.kind == LeaseKind::Explicit)
                    && paths_overlap(&lease.path, path)
            });
            if !owns {
                audit.missing.push(path.clone());
            }

            for blocker in leases
                .iter()
                .filter(|lease| lease.session_id != session_id)
                .filter(|lease| lease.kind == LeaseKind::Explicit)
                .filter(|lease| paths_overlap(&lease.path, path))
            {
                audit.overlapping.push(LeaseBlocker {
                    session_id: blocker.session_id,
                    path: blocker.path.clone(),
                    kind: blocker.kind,
                    holder_status: self.lease_holder_status(blocker.session_id),
                    holder_context: self.lease_holder_context(blocker.session_id),
                    severity: None,
                    reason: None,
                    other_changes: None,
                });
            }

            let explicitly_claimed = leases.iter().any(|lease| {
                lease.session_id == session_id
                    && lease.kind == LeaseKind::Explicit
                    && paths_overlap(&lease.path, path)
            });
            if !explicitly_claimed
                && foreign
                    .iter()
                    .any(|foreign_path| paths_overlap(foreign_path, path))
            {
                audit.foreign.push(path.clone());
            }
        }

        audit.overlapping.sort_by(|a, b| {
            (a.session_id, a.path.as_str(), a.kind.as_str()).cmp(&(
                b.session_id,
                b.path.as_str(),
                b.kind.as_str(),
            ))
        });
        audit
            .overlapping
            .dedup_by(|a, b| a.session_id == b.session_id && a.path == b.path && a.kind == b.kind);
        Ok(audit)
    }
}
