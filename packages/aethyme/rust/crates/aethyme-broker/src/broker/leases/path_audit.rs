//! Turning audited paths into an ownership report.

use super::*;

impl PathAudit {
    /// Guarded exec: each overlap is reported as for a lease claim.
    pub(super) fn report_overlaps(&mut self, session_id: i64, holders: &LeaseHolders) {
        self.warned = std::mem::take(&mut self.overlapping)
            .into_iter()
            .map(|mut blocker| {
                blocker.reason = Some(holders.overlap_reason(session_id, &blocker));
                blocker
            })
            .collect();
    }

    /// Submit: each overlap is reported with whether Git reports a conflict
    /// between the two sessions' edits on it. `pair_with` gives the
    /// classified pair of this session with a holder.
    pub(super) fn judge_on_conflicts(
        &mut self,
        session_id: i64,
        holders: &LeaseHolders,
        pair_with: impl Fn(i64) -> Option<crate::OverlapPair>,
    ) {
        use crate::leases::paths_overlap;

        self.warned = std::mem::take(&mut self.overlapping)
            .into_iter()
            .map(|mut blocker| {
                let pair = pair_with(blocker.session_id);
                let conflicting = pair.as_ref().is_some_and(|pair| {
                    pair.conflicting_paths
                        .iter()
                        .any(|path| paths_overlap(&blocker.path, path))
                });
                blocker.severity = Some(if conflicting { "high" } else { "low" }.to_string());
                let holder_active =
                    holders.status_of(blocker.session_id) == Some(SessionStatus::Active);
                blocker.reason = Some(match (conflicting, holder_active) {
                    (true, true) => format!(
                        "the holder is actively working and Git reports a conflict with this \
                         session's edits; this repository delivers through pull requests \
                         (verify-only), so the conflict is resolved when one of them merges. \
                         Coordinate: aethyme broker advanced note send --session {session_id} \
                         --to-session {} --message \"<who lands the shared change first>\", \
                         or follow the shared-edit advice in aethyme broker status",
                        blocker.session_id
                    ),
                    (true, false) => {
                        "Git reports a conflict, but the holder is not actively working".into()
                    }
                    (false, _) => pair
                        .map(|pair| pair.reason)
                        .unwrap_or_else(|| "the holder has not edited this path".into()),
                });
                blocker
            })
            .collect();
    }

    pub(super) fn into_report(
        mut self,
        session_id: i64,
        base: &str,
        head: &str,
        mut changed: Vec<String>,
    ) -> OwnershipAuditReport {
        changed.sort();
        changed.dedup();
        self.missing.sort();
        self.missing.dedup();
        self.foreign.sort();
        self.foreign.dedup();
        let ok = self.missing.is_empty() && self.foreign.is_empty();
        OwnershipAuditReport {
            session_id,
            base_commit: base.to_string(),
            head_commit: head.to_string(),
            changed_paths: changed,
            missing_lease_paths: self.missing,
            conflicting_leases: Vec::new(),
            warned_leases: self.warned,
            foreign_paths: self.foreign,
            ok,
        }
    }
}
