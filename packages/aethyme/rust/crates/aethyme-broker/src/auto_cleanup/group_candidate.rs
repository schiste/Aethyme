//! Turning one checkout group into a candidate.

use super::*;

impl Broker {
    /// Make the existing ownership and live-session proofs for one complete
    /// cohort. A raw group returned by auto_cleanup_checkout_groups never
    /// authorizes deletion by itself.
    pub(super) fn auto_cleanup_candidate_for_group(
        &mut self,
        group: &AutoCleanupCheckoutGroup,
        live: &[Session],
        live_worktrees: &[ResolvedWorktreePath],
        deadline: Option<Instant>,
    ) -> Result<AutoCleanupGroupInspection, BrokerOpError> {
        let path = &group.worktree;
        let sessions = &group.sessions;
        let ids = sessions
            .iter()
            .map(|session| session.id)
            .collect::<Vec<_>>();
        let keep = |reason: String| {
            AutoCleanupGroupInspection::Kept(AutoKeptCheckout {
                worktree: path.to_string_lossy().into_owned(),
                sessions: ids.clone(),
                reason,
                ..Default::default()
            })
        };
        if !group.complete {
            return Ok(keep(
                "checkout ownership cohort exceeded the bounded discovery limit".into(),
            ));
        }
        if deadline_expired(deadline) {
            return Ok(AutoCleanupGroupInspection::Deferred);
        }
        let canonical =
            |path: &Path| std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let main_root = canonical(self.main_root());
        if deadline_expired(deadline) {
            return Ok(AutoCleanupGroupInspection::Deferred);
        }
        if *path == main_root {
            return Ok(keep("the primary checkout is never removed".into()));
        }
        let spawned_sessions = sessions
            .iter()
            .rev()
            .filter(|session| {
                session.origin == SessionOrigin::Spawned
                    && session.cleanup_state == SessionCleanupState::Closed
            })
            .collect::<Vec<_>>();
        if spawned_sessions.is_empty() {
            if sessions
                .iter()
                .all(|session| session.origin == SessionOrigin::Adopted)
            {
                return Ok(keep(format!(
                    "no matching spawn-time worktree instance witness: {OWNERSHIP_ADOPTED_ONLY}, \
                     so the broker cannot prove it created it; inspect it, then remove it with \
                     `aethyme broker finish cleanup {}`",
                    ids.last().copied().unwrap_or_default()
                )));
            }
            return Ok(keep(
                "no matching spawn-time worktree instance witness".into(),
            ));
        }
        // A directory that is gone holds no checkout slot. Judge it with one
        // stat instead of a Git process, under its own countable code.
        if matches!(
            std::fs::symlink_metadata(path),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound
        ) {
            crate::phase_telemetry::add("auto_cleanup_checkout_missing", Duration::ZERO);
            return Ok(keep(format!(
                "not a readable broker-owned worktree: {CHECKOUT_DIRECTORY_MISSING}"
            )));
        }
        // Only a still-retained spawned row with a persisted witness for this
        // exact Git worktree instance proves broker creation. Adopted rows and
        // legacy spawned rows without a witness cannot authorize cleanup.
        let checkout_result = {
            let _git_deadline = deadline.map(crate::git::limit_git_until);
            GitRepo::discover(path)
        };
        if deadline_expired(deadline) {
            return Ok(AutoCleanupGroupInspection::Deferred);
        }
        let checkout = match checkout_result {
            Ok(checkout) => checkout,
            Err(_) => return Ok(keep("not a readable broker-owned worktree".into())),
        };
        let current_witness = {
            let _git_deadline = deadline.map(crate::git::limit_git_until);
            checkout.spawned_worktree_instance_witness()
        };
        if deadline_expired(deadline) {
            return Ok(AutoCleanupGroupInspection::Deferred);
        }
        let mut matched_owner = None;
        let mut diagnostic_owner = None;
        let mut unreadable_witness = None;
        for session in spawned_sessions {
            if deadline_expired(deadline) {
                return Ok(AutoCleanupGroupInspection::Deferred);
            }
            let witness = match self.store().spawned_worktree_instance_witness(session.id) {
                Ok(Some(witness)) => Some(witness),
                Ok(None) => None,
                Err(error) => {
                    unreadable_witness = Some(error.to_string());
                    continue;
                }
            };
            if deadline_expired(deadline) {
                return Ok(AutoCleanupGroupInspection::Deferred);
            }
            if witness
                .as_ref()
                .is_some_and(|witness| witness.worktree_path != path.to_string_lossy().as_ref())
            {
                continue;
            }
            if current_witness.as_ref().is_some_and(|current| {
                witness
                    .as_ref()
                    .is_some_and(|witness| witness.matches_current_instance(current))
            }) {
                matched_owner = Some((session.clone(), witness));
                break;
            }
            // Keep an unproven spawn row only as a diagnostic candidate. The
            // planner still refuses it before containment or removal.
            if diagnostic_owner.is_none() {
                diagnostic_owner = Some((session.clone(), witness));
            }
        }
        let owner = matched_owner.or(diagnostic_owner);
        let Some((spawned_owner, spawned_instance_witness)) = owner else {
            let reason = unreadable_witness
                .map(|error| format!("spawn-time worktree identity is unreadable: {error}"))
                .unwrap_or_else(|| "no matching spawn-time worktree instance witness".into());
            return Ok(keep(reason));
        };
        let is_owned = {
            let _git_deadline = deadline.map(crate::git::limit_git_until);
            self.is_broker_owned_worktree(&spawned_owner, Path::new(&spawned_owner.worktree_path))
        };
        if deadline_expired(deadline) {
            return Ok(AutoCleanupGroupInspection::Deferred);
        }
        if !is_owned {
            return Ok(keep("not a broker-owned worktree".into()));
        }
        // A session still open anywhere in this tree keeps it, whatever state
        // it reports. The full live index was resolved before any groups.
        let candidate_worktree = ResolvedWorktreePath::resolve(path);
        if deadline_expired(deadline) {
            return Ok(AutoCleanupGroupInspection::Deferred);
        }
        if let Some((index, evidence)) =
            first_live_worktree_overlap(&candidate_worktree, live_worktrees)
        {
            let open = &live[index];
            let reason = match evidence {
                LiveOverlapEvidence::Overlap => format!(
                    "session {} is still open ({}) in this worktree",
                    open.id,
                    open.status.as_str()
                ),
                LiveOverlapEvidence::Unknown => format!(
                    "session {} worktree overlap could not be resolved: {}",
                    open.id,
                    overlap_resolution_error(&candidate_worktree, &live_worktrees[index])
                ),
                LiveOverlapEvidence::Disjoint => {
                    unreachable!("only possible overlaps are returned")
                }
            };
            return Ok(keep(reason));
        }
        let candidate = AutoCleanupCandidate {
            worktree: path.clone(),
            spawned_owner,
            spawned_instance_witness,
            sessions: sessions.clone(),
        };
        if deadline_expired(deadline) {
            return Ok(AutoCleanupGroupInspection::Deferred);
        }
        Ok(AutoCleanupGroupInspection::Candidate(Box::new(candidate)))
    }
}
