//! Proving again that the broker owns a checkout.

use super::*;

impl Broker {
    /// Whether `alias_id` was retired by `--replace-stale` into this checkout:
    /// following replacement links from it reaches a member of `group_ids`,
    /// and every session on the way is cleaned and recorded at this exact
    /// canonical path. A replaced session never had a checkout of its own, so
    /// such an alias is the cohort's own history, not an outside occupant.
    pub(super) fn replacement_chain_reaches_cohort(
        &self,
        alias_id: i64,
        canonical_path: &str,
        group_ids: &std::collections::BTreeSet<i64>,
    ) -> Result<bool, BrokerOpError> {
        const MAX_REPLACEMENT_LINKS: usize = 64;
        let same_checkout = |session: &Session| {
            ResolvedWorktreePath::resolve(Path::new(&session.worktree_path))
                .canonical_or_raw
                .to_str()
                == Some(canonical_path)
        };
        let mut current = alias_id;
        for _ in 0..MAX_REPLACEMENT_LINKS {
            let session = self.store_ref().session(current)?;
            if session.status != crate::types::SessionStatus::Cleaned
                || session.cleanup_state != SessionCleanupState::Cleaned
                || !same_checkout(&session)
            {
                return Ok(false);
            }
            let Some(successor) = self.store_ref().session_replacement_successor(current)? else {
                return Ok(false);
            };
            if successor <= current {
                return Ok(false);
            }
            if group_ids.contains(&successor) {
                return Ok(same_checkout(&self.store_ref().session(successor)?));
            }
            current = successor;
        }
        Ok(false)
    }

    /// Re-prove broker ownership of a closed checkout whose schema-2 spawn
    /// witness differs from today's observation only by renumbered devices,
    /// for the automatic lane ([`Self::checkout_ownership_reproof`]).
    /// Gathers every condition of [`RenumberReproofEvidence`] and refuses on
    /// the first that fails. Callers must already have required that the
    /// exact comparison failed; this never widens a schema-1 check, and a
    /// schema-3 witness reaches it only when a recorded UUID differs or
    /// cannot be observed, which it refuses.
    ///
    /// Registration and branch evidence are read from this checkout's own
    /// registration files under the common directory, fresh on every call
    /// and without listing every worktree; the one Git call (the broker-root
    /// ownership check) is bounded by `deadline`. Evidence that cannot be
    /// gathered in time is [`ReproofFailure::Unavailable`], never a refusal.
    pub(crate) fn renumbered_witness_reproof(
        &self,
        session: &Session,
        worktree: &Path,
        saved: &crate::events::SpawnedWorktreeInstanceWitness,
        current: &crate::events::SpawnedWorktreeInstanceWitness,
        deadline: Option<Instant>,
    ) -> Result<(), ReproofFailure> {
        self.checkout_ownership_reproof(
            OwnershipReproofLane::Automatic,
            session,
            worktree,
            saved,
            current,
            None,
            deadline,
        )
        .map(|_| ())
    }

    /// The one ownership re-proof every deletion lane (automatic removal, GC
    /// reclamation and compaction, `finish` and its interrupted-cleanup
    /// recovery) uses when a saved identity no longer matches today's
    /// checkout exactly. The filesystem half
    /// ([`crate::events::SpawnedWorktreeInstanceWitness::compare_checkout_identity`])
    /// requires unchanged paths, inodes and root generation, and either equal
    /// recorded volume UUIDs or, for a record saved without them, an unchanged
    /// device-sharing pattern; the Git half requires a closed spawned session
    /// naming the checkout under the broker root, this repository's
    /// registration of it, its `HEAD` on the session branch with that branch
    /// resolving to the same commit, and, where the broker recorded a commit
    /// for this checkout (`recorded_head`: the finish recovery proof's head),
    /// `HEAD` still at that commit. Witness lanes record no commit, so for
    /// them the branch condition binds `HEAD` to the branch, not to a commit.
    /// Returns the re-proof that held. Each decision is counted in `lane`
    /// (refusals also under the reason's own counter,
    /// [`ownership_reproof_refusal_counter`]); [`OwnershipReproofLane::Quiet`]
    /// counts nothing.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn checkout_ownership_reproof(
        &self,
        lane: OwnershipReproofLane,
        session: &Session,
        worktree: &Path,
        saved: &crate::events::SpawnedWorktreeInstanceWitness,
        current: &crate::events::SpawnedWorktreeInstanceWitness,
        recorded_head: Option<&str>,
        deadline: Option<Instant>,
    ) -> Result<&'static str, ReproofFailure> {
        let refuse = |condition: &str| -> Result<&'static str, ReproofFailure> {
            lane.record_refused(condition);
            Err(ReproofFailure::Refused(format!(
                "spawn-time worktree identity device renumber re-proof refused: {condition}"
            )))
        };
        let unavailable = |detail: String| -> Result<&'static str, ReproofFailure> {
            lane.record_unavailable();
            Err(ReproofFailure::Unavailable(detail))
        };
        // The filesystem half first: it needs no Git process.
        use crate::events::CheckoutIdentityMatch;
        match saved.compare_checkout_identity(current) {
            CheckoutIdentityMatch::DeviceRenumber | CheckoutIdentityMatch::VolumeUuid => {}
            CheckoutIdentityMatch::Exact => return refuse(REPROOF_NOTHING_TO_REPROVE),
            CheckoutIdentityMatch::Differs(condition) => return refuse(condition),
        }
        if deadline_expired(deadline) {
            return unavailable("the pass deadline passed before the re-proof".into());
        }
        let canonical =
            |path: &Path| std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let worktree = canonical(worktree);
        let under_broker_root = {
            let _git_deadline = deadline.map(crate::git::limit_git_until);
            match self.is_broker_owned_worktree_checked(session, &worktree) {
                Ok(owned) => owned,
                Err(error) => {
                    return unavailable(format!("the broker root could not be checked: {error}"));
                }
            }
        };
        if deadline_expired(deadline) {
            return unavailable("the pass deadline passed during the re-proof".into());
        }
        let this_common = match self.repo_handle().git_common_dir() {
            Ok(common) => canonical(&common),
            Err(error) => {
                return unavailable(format!(
                    "this repository's common directory is unreadable: {error}"
                ));
            }
        };
        let registration_started = Instant::now();
        let common = Path::new(&current.git_common_path);
        let admin = Path::new(&current.git_admin_path);
        let registered = registration_names_checkout(common, admin, &worktree);
        let (checkout_branch, checkout_head) = registration_head(common, admin);
        let branch_tip =
            resolve_branch_ref_in_common(common, &format!("refs/heads/{}", session.branch));
        lane.record_registration(registration_started.elapsed());
        let evidence = RenumberReproofEvidence {
            origin_spawned: session.origin == SessionOrigin::Spawned,
            closed: session.status.is_closed()
                && session.cleanup_state == SessionCleanupState::Closed,
            session_path_matches: canonical(Path::new(&session.worktree_path)) == worktree,
            under_broker_root,
            common_dir_is_this_repository: common == this_common.as_path(),
            registered,
            checkout_branch,
            checkout_head,
            branch_tip,
            recorded_head: recorded_head.map(str::to_string),
        };
        match ownership_reproof_decision(saved, current, &session.branch, &evidence) {
            Ok(reproof) => {
                lane.record_reproved();
                Ok(reproof)
            }
            Err(condition) => refuse(condition),
        }
    }
}
