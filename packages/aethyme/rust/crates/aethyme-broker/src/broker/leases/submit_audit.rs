//! Ownership audit before a submission.

use super::*;

impl Broker {
    pub(in super::super) fn planned_explicit_leases(
        &self,
        session_id: i64,
        paths: &[String],
    ) -> Result<Vec<crate::Lease>, BrokerOpError> {
        let mut leases = self
            .store
            .active_leases()?
            .into_iter()
            .filter(|lease| {
                lease.session_id == session_id
                    && lease.kind == LeaseKind::Explicit
                    && paths.binary_search(&lease.path).is_ok()
            })
            .collect::<Vec<_>>();
        leases.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(leases)
    }

    /// Preflight a session's committed diff before submit. Every
    /// non-ignored changed path must be owned by this session and must not
    /// be an adoption-time foreign untracked path unless explicitly claimed.
    /// Another session's overlapping lease is reported, never refused.
    pub fn audit_submit_ownership(
        &mut self,
        session_id: i64,
    ) -> Result<OwnershipAuditReport, BrokerOpError> {
        let session = self.store.session(session_id)?;
        let checkout = GitRepo::discover(Path::new(&session.worktree_path))?;
        let head = checkout.head_commit()?;
        let base = self
            .session_change_base(&checkout)
            .or(session.diff_base)
            .unwrap_or_else(|| "HEAD".to_string());
        self.refresh_leases_including(Some(session_id))?;
        let changed = self.repo.changed_between(&base, &head)?;
        self.audit_paths(session_id, &base, &head, changed, true, true)
    }

    /// [`Self::audit_submit_ownership`] without writing anything: the leases
    /// are the ones its refresh would set, held in memory, and overlapping
    /// pairs are classified without the shared cache. For building a
    /// candidate for inspection (#663). Session liveness is read as a
    /// snapshot, so a session `agents` would abandon on this call still
    /// counts as live here.
    pub(crate) fn audit_submit_ownership_read_only(
        &self,
        session_id: i64,
    ) -> Result<OwnershipAuditReport, BrokerOpError> {
        use crate::leases::detect_overlaps;

        let session = self.store.session(session_id)?;
        let checkout = GitRepo::discover(Path::new(&session.worktree_path))?;
        let head = checkout.head_commit()?;
        let base = crate::merge::session_baseline(&checkout, &self.baseline_refs())
            .or(session.diff_base.clone())
            .unwrap_or_else(|| "HEAD".to_string());
        let leases = self.leases_as_refreshed(session_id)?;
        let changed = self.repo.changed_between(&base, &head)?;
        let mut audit = self.audit_ownership_paths(session_id, &changed, &leases, true)?;
        if !audit.overlapping.is_empty() {
            let live_holders = self.lease_holders_snapshot()?;
            let holders: std::collections::BTreeSet<i64> = audit
                .overlapping
                .iter()
                .map(|blocker| blocker.session_id)
                .chain(std::iter::once(session_id))
                .collect();
            let own: Vec<crate::Overlap> = detect_overlaps(
                &leases
                    .iter()
                    .filter(|lease| holders.contains(&lease.session_id))
                    .cloned()
                    .collect::<Vec<_>>(),
            )
            .into_iter()
            .filter(|overlap| overlap.session_a == session_id || overlap.session_b == session_id)
            .collect();
            let pairs = self.classify_overlaps_now(&own)?;
            let pair_with = |holder: i64| {
                let key = (session_id.min(holder), session_id.max(holder));
                pairs
                    .iter()
                    .find(|pair| (pair.session_a, pair.session_b) == key)
                    .cloned()
            };
            audit.judge_on_conflicts(session_id, &live_holders, pair_with);
        }
        Ok(audit.into_report(session_id, &base, &head, changed))
    }

    pub(in super::super) fn lease_blockers(
        &self,
        session_id: i64,
        path: &str,
    ) -> Result<Vec<LeaseBlocker>, BrokerOpError> {
        use crate::leases::paths_overlap;

        let mut blockers: Vec<LeaseBlocker> = self
            .store
            .active_leases()?
            .into_iter()
            .filter(|lease| lease.session_id != session_id)
            .filter(|lease| paths_overlap(&lease.path, path))
            .map(|lease| LeaseBlocker {
                session_id: lease.session_id,
                holder_status: self.lease_holder_status(lease.session_id),
                holder_context: self.lease_holder_context(lease.session_id),
                path: lease.path,
                kind: lease.kind,
                severity: None,
                reason: None,
                other_changes: None,
            })
            .collect();
        blockers.sort_by(|a, b| {
            (a.session_id, a.path.as_str(), a.kind.as_str()).cmp(&(
                b.session_id,
                b.path.as_str(),
                b.kind.as_str(),
            ))
        });
        blockers
            .dedup_by(|a, b| a.session_id == b.session_id && a.path == b.path && a.kind == b.kind);
        Ok(blockers)
    }
}
