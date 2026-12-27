//! Planning leases and showing overlapping changes.

use super::*;

impl Broker {
    /// Inspect how proposed explicit lease claims intersect the current
    /// active lease set. This deliberately does not refresh implicit
    /// leases, touch expiries, or append events: it is a snapshot query.
    pub fn plan_leases(
        &self,
        paths: &[String],
        session_id: Option<i64>,
    ) -> Result<LeasePlan, BrokerOpError> {
        if let Some(session_id) = session_id {
            self.store.session(session_id)?;
        }

        let mut normalized = paths
            .iter()
            .map(|path| normalize_lease_path(path))
            .collect::<Result<Vec<_>, _>>()?;
        normalized.sort();
        normalized.dedup();

        let leases = self.store.active_leases()?;
        let agents = self.agents_snapshot(now_ms())?;
        let liveness = crate::lease_liveness::assess(
            &self.store,
            &leases,
            crate::session_holder::ProcessTable::snapshot().as_ref(),
            now_ms(),
            crate::lease_liveness::LeaseLivenessPolicy::load(&self.main_root),
        )?;
        let mut planned = Vec::with_capacity(normalized.len());
        for path in normalized {
            let mut owned = Vec::new();
            let mut conflicts = Vec::new();
            for lease in leases
                .iter()
                .filter(|lease| crate::leases::paths_overlap(&path, &lease.path))
            {
                let owned_by_requester = Some(lease.session_id) == session_id;
                let owner = agents
                    .iter()
                    .find(|agent| agent.session.id == lease.session_id)
                    .ok_or(BrokerError::SessionNotFound(lease.session_id))?;
                let overlap = LeasePlanOverlap {
                    relation: if path == lease.path {
                        LeaseOverlapRelation::Exact
                    } else {
                        LeaseOverlapRelation::Directory
                    },
                    session_id: lease.session_id,
                    path: lease.path.clone(),
                    kind: lease.kind,
                    expires_at: lease.expires_at,
                    owner_status: owner.derived_status,
                    owner_worktree: owner.session.worktree_path.clone(),
                    owner_activity_at: owner.activity_at,
                    owner_pid_alive: owner.pid_alive,
                    owner_context: owner.session.context_label(),
                    liveness: liveness
                        .iter()
                        .find(|view| view.lease_id == lease.id)
                        .map(|view| view.liveness),
                    liveness_evidence: liveness
                        .iter()
                        .find(|view| view.lease_id == lease.id)
                        .map(|view| view.liveness_evidence.clone()),
                    other_changes: None,
                    safe_next_actions: if owned_by_requester {
                        Vec::new()
                    } else {
                        crate::leases::planned_lease_next_actions(
                            &owner.session.worktree_path,
                            owner.session.id,
                            owner.derived_status,
                            &path,
                        )
                    },
                };
                if owned_by_requester {
                    owned.push(overlap);
                } else {
                    conflicts.push(overlap);
                }
            }
            owned.sort_by(lease_plan_overlap_order);
            conflicts.sort_by(lease_plan_overlap_order);
            planned.push(LeasePathPlan {
                path,
                owned,
                conflicts,
                would_conflict: false,
            });
        }

        Ok(LeasePlan {
            session_id,
            would_conflict: false,
            paths: planned,
        })
    }

    /// `leases plan`: what each holder changed in the requested paths. A plan is
    /// a question, so it answers in full and records nothing as shown.
    pub fn attach_plan_changes(&self, plan: &mut LeasePlan) {
        for path in &mut plan.paths {
            let mut rows: Vec<LeaseBlocker> = path
                .conflicts
                .iter()
                .map(|overlap| LeaseBlocker {
                    session_id: overlap.session_id,
                    path: overlap.path.clone(),
                    kind: overlap.kind,
                    holder_status: None,
                    holder_context: None,
                    severity: None,
                    reason: None,
                    other_changes: None,
                })
                .collect();
            self.attach_overlap_changes(0, std::slice::from_ref(&path.path), &mut rows);
            for (overlap, row) in path.conflicts.iter_mut().zip(rows) {
                overlap.other_changes = row.other_changes;
            }
        }
    }

    /// Other sessions' leases on the paths a new session just planned. They
    /// never refuse, so this is how the agent hears of them.
    pub(in super::super) fn planned_lease_overlaps(
        &mut self,
        session_id: i64,
        paths: &[String],
    ) -> Vec<LeaseBlocker> {
        let Ok(holders) = self.lease_holders() else {
            return Vec::new();
        };
        let mut overlaps = Vec::new();
        for path in paths {
            let Ok(blockers) = self.lease_blockers(session_id, path) else {
                continue;
            };
            for mut lease in blockers {
                if !holders.is_live(lease.session_id) {
                    continue;
                }
                lease.reason = Some(holders.overlap_reason(session_id, &lease));
                overlaps.push(lease);
            }
        }
        overlaps.sort_by(|a, b| {
            (a.session_id, a.path.as_str(), a.kind.as_str()).cmp(&(
                b.session_id,
                b.path.as_str(),
                b.kind.as_str(),
            ))
        });
        overlaps
            .dedup_by(|a, b| a.session_id == b.session_id && a.path == b.path && a.kind == b.kind);
        self.attach_overlap_changes(session_id, paths, &mut overlaps);
        overlaps
    }

    /// Put what each holder changed in the overlapping files on the first row
    /// naming that holder. `session_id` 0 has no memory of what it was shown.
    /// Never fails: see [`crate::overlap_diff`].
    pub(crate) fn attach_overlap_changes(
        &self,
        session_id: i64,
        touched: &[String],
        rows: &mut [LeaseBlocker],
    ) {
        use crate::overlap_diff as diff;
        if rows.is_empty() || !diff::enabled(&self.main_root) {
            return;
        }
        let mut order: Vec<i64> = Vec::new();
        for row in rows.iter() {
            if !order.contains(&row.session_id) {
                order.push(row.session_id);
            }
        }
        let mut read = Vec::new();
        let mut reports: Vec<diff::OverlapChanges> = Vec::new();
        for (position, holder) in order.iter().enumerate() {
            let Ok(session) = self.store.session(*holder) else {
                continue;
            };
            let holder_rows = rows.iter().filter(|row| row.session_id == *holder);
            let explicit = rows
                .iter()
                .any(|row| row.session_id == *holder && row.kind == LeaseKind::Explicit);
            let mut paths: Vec<String> = holder_rows
                .flat_map(|row| {
                    touched
                        .iter()
                        .filter(|path| crate::leases::paths_overlap(&row.path, path))
                        .map(|path| diff::narrower(&row.path, path))
                        .collect::<Vec<_>>()
                })
                .collect();
            paths.sort();
            paths.dedup();
            if paths.is_empty() {
                continue;
            }
            let request = diff::HolderRequest::new(&session, explicit, paths);
            if position < diff::max_holders() {
                read.push(request);
            } else {
                reports.push(diff::over_limit(&request));
            }
        }
        reports.extend(diff::read_all(&self.main_root, read, diff::COMMAND_BUDGET));
        let mut seen = (session_id != 0)
            .then(|| crate::agent_hook::SeenState::load(&self.main_root, session_id));
        for mut report in reports {
            if let Some(seen) = seen.as_mut() {
                diff::mark_shown(&mut report, seen);
            }
            if let Some(row) = rows
                .iter_mut()
                .find(|row| row.session_id == report.session_id)
            {
                row.other_changes = Some(report);
            }
        }
        if let Some(seen) = seen {
            seen.save();
        }
    }
}
