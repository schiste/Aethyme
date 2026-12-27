//! Whether one candidate checkout may be removed.

use super::*;

impl Broker {
    /// Proofs 1-4 for one candidate, against the live state right now.
    ///
    /// Called once to select candidates and again, under the same GC lock,
    /// immediately before removal: a file created, a session adopted or a
    /// lease taken in between keeps the checkout.
    ///
    /// `selected` is the proof selection found. Containment depends only on
    /// HEAD and the upstream tip, and the plan pins the tip, so an unchanged
    /// HEAD reuses it instead of repeating the deep landing search with no
    /// deadline; every other proof is re-read (#460).
    pub(super) fn auto_cleanup_verdict(
        &mut self,
        candidate: &AutoCleanupCandidate,
        policy: &AutoCleanupPolicy,
        upstream: &(String, String),
        options: AutoCleanupVerdictOptions<'_>,
    ) -> Result<ContainmentProof, NotRemoved> {
        let AutoCleanupVerdictOptions {
            deep,
            deadline,
            selected,
            lease_process_table,
            gate_witnesses,
            live_index,
        } = options;
        let keep = NotRemoved::Keep;
        // Only a checkout a broker session record proves it created may go.
        // Candidates come from session records, never from scanning the
        // worktree root, so this is the guard behind that invariant.
        if candidate.sessions.is_empty() {
            return Err(keep("no recorded owner".into()));
        }
        if !candidate
            .sessions
            .iter()
            .any(|session| session.id == candidate.spawned_owner.id)
        {
            return Err(keep("no recorded owner".into()));
        }
        if candidate
            .spawned_instance_witness
            .as_ref()
            .is_some_and(|witness| {
                witness.worktree_path != candidate.worktree.to_string_lossy().as_ref()
            })
        {
            return Err(keep("spawn-time worktree identity path changed".into()));
        }
        if policy.is_pinned(&candidate.worktree) {
            return Err(keep("pinned by [cleanup] keep".into()));
        }
        // Proof 1, re-read: the store may have changed since selection.
        let sessions_check = fast_judging::check_timer(CheckKind::Sessions);
        let canonical =
            |path: &Path| std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        // Reload retention for every verdict, including apply: a policy
        // changed after selection must take effect before any removal.
        let retention = crate::load_retention_policy(self.main_root())
            .map_err(|error| keep(format!("retention policy unreadable: {error}")))?;
        let evaluated_at_ms = now_ms();
        let mut current_spawned_owner = None;
        for session in &candidate.sessions {
            let current = self
                .store()
                .session(session.id)
                .map_err(|error| keep(format!("session {} unreadable: {error}", session.id)))?;
            if !current.status.is_closed() || current.cleanup_state != SessionCleanupState::Closed {
                return Err(keep(format!(
                    "session {} is not closed ({})",
                    session.id,
                    current.status.as_str()
                )));
            }
            if retention.closed_worktree_in_grace(&current, evaluated_at_ms) {
                return Err(keep(format!(
                    "session {} is within the {} hour closed-worktree grace period",
                    current.id, retention.closed_worktree_grace_hours
                )));
            }
            if canonical(Path::new(&current.worktree_path)) != candidate.worktree {
                return Err(keep(format!("session {} changed worktree", session.id)));
            }
            if current.id == candidate.spawned_owner.id {
                current_spawned_owner = Some(current);
            }
        }
        drop(sessions_check);
        let mut expected_session_ids = candidate.session_ids();
        expected_session_ids.sort_unstable();
        let owner = current_spawned_owner.ok_or_else(|| keep("no recorded owner".into()))?;
        let cohort_check = fast_judging::check_timer(CheckKind::Cohort);
        let current_cohort = match self
            .closed_checkout_cohort_for_removal(owner.id, &candidate.worktree, options.deadline)
            .map_err(|error| keep(format!("closed checkout cohort unreadable: {error}")))?
        {
            ClosedArtifactCheckoutCohortResolution::Available(cohort) => cohort,
            ClosedArtifactCheckoutCohortResolution::Unavailable(reason) => {
                return Err(
                    self.closed_cohort_unavailable_verdict(reason, candidate, &owner, deadline)
                );
            }
        };
        let ownership_reproof = current_cohort.ownership_reproof();
        #[cfg(test)]
        AFTER_REMOVAL_COHORT_HOOK.with(|hook| {
            if let Some(hook) = hook.borrow_mut().as_mut() {
                hook(&candidate.worktree);
            }
        });
        let mut current_session_ids = current_cohort.session_ids();
        current_session_ids.sort_unstable();
        if current_session_ids != expected_session_ids {
            return Err(keep("closed session set changed".into()));
        }
        if owner.origin != SessionOrigin::Spawned || owner.branch != candidate.spawned_owner.branch
        {
            return Err(keep("spawned ownership record changed".into()));
        }
        let persisted_witness = current_cohort.owner_witness().cloned();
        if persisted_witness.as_ref() != candidate.spawned_instance_witness.as_ref() {
            return Err(keep(
                "spawn-time worktree identity changed or is missing".into(),
            ));
        }
        drop(cohort_check);
        let ownership_check = fast_judging::check_timer(CheckKind::Ownership);
        let checkout = GitRepo::discover(&candidate.worktree)
            .map_err(|error| keep(format!("worktree could not be re-opened: {error}")))?;
        let current_witness = checkout.spawned_worktree_instance_witness();
        match candidate.spawned_instance_witness.as_ref() {
            Some(expected)
                if !current_witness
                    .as_ref()
                    .is_some_and(|current| expected.matches_current_instance(current)) =>
            {
                // Only the re-proof the cohort itself accepted, re-made now
                // against this fresh observation, may stand in for the exact
                // comparison.
                let reproved = if ownership_reproof.is_some()
                    && let Some(current) = current_witness.as_ref()
                {
                    match self.checkout_ownership_reproof(
                        OwnershipReproofLane::Automatic,
                        &owner,
                        &candidate.worktree,
                        expected,
                        current,
                        None,
                        deadline,
                    ) {
                        // The same kind of re-proof the cohort accepted.
                        Ok(reproof) => ownership_reproof == Some(reproof),
                        Err(ReproofFailure::Refused(_)) => false,
                        Err(ReproofFailure::Unavailable(_)) => return Err(NotRemoved::Defer),
                    }
                } else {
                    false
                };
                if !reproved {
                    return Err(keep(
                        "worktree instance no longer matches its spawn record".into(),
                    ));
                }
            }
            None => {}
            Some(_) => {}
        }
        if !self
            .is_broker_owned_worktree_checked(&owner, &candidate.worktree)
            .map_err(|error| keep(format!("worktree ownership could not be checked: {error}")))?
        {
            return Err(keep("not a broker-owned worktree".into()));
        }
        drop(ownership_check);
        let live_paths_check = fast_judging::check_timer(CheckKind::LivePaths);
        let fresh_live;
        let (live, live_worktrees): (&[Session], &[ResolvedWorktreePath]) = match live_index {
            Some(index) => index,
            None => {
                let live = self
                    .store()
                    .live_sessions()
                    .map_err(|error| keep(format!("live sessions unreadable: {error}")))?;
                let Some(resolved) = resolve_live_worktree_paths(&live, deadline) else {
                    return Err(NotRemoved::Defer);
                };
                fresh_live = (live, resolved);
                (fresh_live.0.as_slice(), fresh_live.1.as_slice())
            }
        };
        if deadline_expired(deadline) {
            return Err(NotRemoved::Defer);
        }
        let candidate_worktree = ResolvedWorktreePath::resolve(&candidate.worktree);
        if deadline_expired(deadline) {
            return Err(NotRemoved::Defer);
        }
        if let Some((index, evidence)) =
            first_live_worktree_overlap(&candidate_worktree, live_worktrees)
        {
            let reason = match evidence {
                LiveOverlapEvidence::Overlap => {
                    format!("session {} is open in this worktree", live[index].id)
                }
                LiveOverlapEvidence::Unknown => format!(
                    "session {} worktree overlap could not be resolved: {}",
                    live[index].id,
                    overlap_resolution_error(&candidate_worktree, &live_worktrees[index])
                ),
                LiveOverlapEvidence::Disjoint => {
                    unreachable!("only possible overlaps are returned")
                }
            };
            return Err(keep(reason));
        }
        drop(live_paths_check);

        // Proof 2: leases and gates. Processes are checked by the caller
        // with one system-wide snapshot.
        let leases_check = fast_judging::check_timer(CheckKind::Leases);
        let now = now_ms();
        let ids = candidate.session_ids();
        let leases = self
            .store()
            .unreleased_unexpired_leases_for_sessions_at(&ids, now)
            .map_err(|error| keep(format!("lease liveness unreadable: {error}")))?;
        if !leases.is_empty() {
            let lease_policy = crate::lease_liveness::LeaseLivenessPolicy::load(self.main_root());
            let liveness = crate::lease_liveness::assess(
                self.store(),
                &leases,
                lease_process_table.get_or_snapshot(),
                now,
                lease_policy,
            )
            .map_err(|error| keep(format!("lease liveness unreadable: {error}")))?;
            if let Some(lease) = liveness.iter().find(|lease| lease.liveness_evidence.holds) {
                return Err(keep(format!(
                    "lease on {} is {} and still holds",
                    lease.path,
                    lease.liveness.as_str()
                )));
            }
        }
        drop(leases_check);
        // Only a gate that could be using this checkout keeps it: one of its
        // own sessions' gates, one whose recorded checkout overlaps it, or one
        // whose checkout nothing identifies. A gate positively recorded in
        // another checkout no longer does. Gate admission takes the lifecycle
        // claim apply holds and registers an artifact-use producer the apply
        // reclaimer excludes, so no gate starts in this checkout after this.
        let gates_check = fast_judging::check_timer(CheckKind::Gates);
        if let Some(reason) =
            gate_witnesses.keep_reason(self.main_root(), &candidate_worktree, &ids)
        {
            return Err(keep(reason));
        }
        drop(gates_check);

        // Proof 3. Tracked files an interrupted removal already deleted do
        // not keep the checkout: their content is HEAD's, and proof 4 below
        // must still show HEAD contained before anything is removed.
        let marked = timed(CheckKind::Status, || {
            checkout.head_commit().ok().is_some_and(|head| {
                self.removal_attempt_recorded(&candidate.worktree, owner.id, &head)
            })
        });
        let interrupted_removal_deletions = match unclean_reason_resuming_interrupted_removal(
            &candidate.worktree,
            Some(candidate.branch()),
            self.main_root(),
            policy,
            marked,
        ) {
            Ok((None, deleted)) => deleted,
            Ok((Some(reason), _)) => return Err(keep(reason)),
            Err(error) => return Err(keep(format!("cleanliness could not be checked: {error}"))),
        };

        // Without a spawn-time identity, the prior proofs are useful only for
        // accurate diagnostics. Never allow a legacy or unsupported-platform
        // row to proceed to containment or removal based on current-path
        // observations alone.
        if candidate.spawned_instance_witness.is_none() || current_witness.is_none() {
            return Err(keep(
                "spawn-time worktree instance identity is unavailable".into(),
            ));
        }

        // Proof 4.
        let _containment_check = fast_judging::check_timer(CheckKind::Containment);
        let checkout = GitRepo::discover(&candidate.worktree)
            .map_err(|error| keep(format!("not a readable checkout: {error}")))?;
        let head = checkout
            .head_commit()
            .map_err(|error| keep(format!("HEAD unreadable: {error}")))?;
        let mut proof = match selected.filter(|proof| proof.head == head) {
            Some(proof) => proof.clone(),
            None => containment(self.repo_handle(), &head, &upstream.1, deep, deadline)?,
        };
        proof.interrupted_removal_deletions = interrupted_removal_deletions;
        proof.ownership_reproof = ownership_reproof;
        Ok(proof)
    }

    /// The verdict for a cohort automatic removal could not build: a
    /// specific, countable keep reason, or a deferral when the cohort or its
    /// re-proof only ran out of time. Every reason keeps the leading phrase
    /// older readers match.
    fn closed_cohort_unavailable_verdict(
        &self,
        reason: ClosedArtifactCheckoutCohortUnavailableReason,
        candidate: &AutoCleanupCandidate,
        owner: &Session,
        deadline: Option<Instant>,
    ) -> NotRemoved {
        const PREFIX: &str = "closed checkout cohort or ownership witness changed";
        if reason == ClosedArtifactCheckoutCohortUnavailableReason::DeadlineExceeded {
            return NotRemoved::Defer;
        }
        if !matches!(
            reason,
            ClosedArtifactCheckoutCohortUnavailableReason::SpawnedWitnessMismatch
                | ClosedArtifactCheckoutCohortUnavailableReason::OwnershipReproofRefused
        ) {
            return NotRemoved::Keep(format!("{PREFIX}: cohort unavailable ({})", reason.code()));
        }
        let manual = format!(
            "inspect it, then remove it with `aethyme broker finish cleanup {}`",
            owner.id
        );
        let Some(saved) = candidate.spawned_instance_witness.as_ref() else {
            return NotRemoved::Keep(format!(
                "{PREFIX}: {OWNERSHIP_WITNESS_NEVER_RECORDED} for session {}; {manual}",
                owner.id
            ));
        };
        if !saved.is_supported() {
            return NotRemoved::Keep(format!(
                "{PREFIX}: {OWNERSHIP_WITNESS_LEGACY} (schema {}); {manual}",
                saved.schema_version
            ));
        }
        let current = {
            let _git_deadline = deadline.map(crate::git::limit_git_until);
            GitRepo::discover(&candidate.worktree)
                .ok()
                .and_then(|checkout| checkout.spawned_worktree_instance_witness())
        };
        let Some(current) = current else {
            return NotRemoved::Keep(format!(
                "{PREFIX}: spawn-time worktree instance identity is unavailable"
            ));
        };
        match self.renumbered_witness_reproof(owner, &candidate.worktree, saved, &current, deadline)
        {
            Err(ReproofFailure::Refused(refusal)) => {
                NotRemoved::Keep(format!("{PREFIX}: {refusal}"))
            }
            Err(ReproofFailure::Unavailable(_)) => NotRemoved::Defer,
            Ok(()) => NotRemoved::Keep(format!(
                "{PREFIX}: cohort membership changed during re-proof"
            )),
        }
    }
}
