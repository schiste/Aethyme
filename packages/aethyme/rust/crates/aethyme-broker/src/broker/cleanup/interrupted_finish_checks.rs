//! Proving an interrupted finish cleanup may resume.

use super::*;

impl Broker {
    /// The exact durable proof captured before finish began removing this
    /// checkout. Older cleanup-started events remain readable, but their
    /// missing proof cannot authorize deleting an orphan whose contents Git
    /// can no longer inspect.
    pub(super) fn finish_cleanup_recovery_intent(
        &self,
        session: &Session,
    ) -> Option<crate::events::FinishCleanupRecoveryProof> {
        let current = self.store.session(session.id).ok()?;
        if current.origin != SessionOrigin::Spawned
            || current.cleanup_state != crate::SessionCleanupState::Closed
            || current.worktree_path != session.worktree_path
            || current.branch != session.branch
        {
            return None;
        }
        let event = self
            .store
            .latest_session_finish_cleanup_started_event(session.id)
            .ok()??;
        let payload = event
            .payload_json
            .as_deref()
            .and_then(|payload| serde_json::from_str::<serde_json::Value>(payload).ok())?;
        if payload
            .get("worktree_present")
            .and_then(serde_json::Value::as_bool)
            != Some(true)
            || payload
                .get("branch_present")
                .and_then(serde_json::Value::as_bool)
                != Some(true)
        {
            return None;
        }
        let proof = serde_json::from_value::<crate::events::FinishCleanupRecoveryProof>(
            payload.get("recovery_proof")?.clone(),
        )
        .ok()?;
        let schema_valid = proof.schema_version == 3
            && validate_disposable_prefixes(&proof.disposable_ignored_root_prefixes).is_ok()
            && proof
                .root_generation_sha256
                .as_deref()
                .is_some_and(crate::root_generation::valid_digest);
        if !schema_valid
            || proof.branch_ref != format!("refs/heads/{}", current.branch)
            || proof.head != proof.branch_tip
        {
            return None;
        }
        Some(proof)
    }

    /// Remove a session's worktree and mark it cleaned. Refuses when the
    /// worktree has uncommitted changes or commits not represented on a
    /// delivery target, unless `force`.
    pub(in super::super) fn interrupted_finish_cleanup_proof(
        &self,
        session: &Session,
    ) -> Option<crate::events::FinishCleanupRecoveryProof> {
        self.interrupted_finish_cleanup_proof_with_status_limits(
            session,
            CleanupStatusLimits::new(
                self.landing_deadline.get(),
                crate::git::MAX_CLEANUP_STATUS_OUTPUT_BYTES,
                crate::git::MAX_CLEANUP_STATUS_PATH_FIELDS,
            ),
        )
    }

    /// [`Self::interrupted_finish_cleanup_proof_in_lane`] for a check that
    /// counts nothing (a report, a plan or a recheck).
    pub(super) fn interrupted_finish_cleanup_proof_with_status_limits(
        &self,
        session: &Session,
        status_limits: CleanupStatusLimits,
    ) -> Option<crate::events::FinishCleanupRecoveryProof> {
        self.interrupted_finish_cleanup_proof_in_lane(
            session,
            status_limits,
            crate::auto_cleanup::OwnershipReproofLane::Quiet,
        )
    }

    /// The interrupted registered cleanup's durable proof, validated against
    /// today's checkout. `lane` counts the ownership re-proof decision; the
    /// cleanup that acts on the proof passes `Finish`, every other check
    /// `Quiet`, so each decision is counted once.
    pub(super) fn interrupted_finish_cleanup_proof_in_lane(
        &self,
        session: &Session,
        status_limits: CleanupStatusLimits,
        lane: crate::auto_cleanup::OwnershipReproofLane,
    ) -> Option<crate::events::FinishCleanupRecoveryProof> {
        let current = self.store.session(session.id).ok()?;
        let mut proof = self.finish_cleanup_recovery_intent(&current)?;

        let worktree_path = Path::new(&current.worktree_path);
        let path_metadata = std::fs::symlink_metadata(worktree_path).ok()?;
        if path_metadata.file_type().is_symlink() || !path_metadata.is_dir() {
            return None;
        }
        let canonical_path = worktree_path.canonicalize().ok()?;
        if canonical_path.to_str()? != proof.worktree_path
            || !self
                .is_broker_owned_worktree_checked(&current, worktree_path)
                .ok()?
        {
            return None;
        }
        let checkout = GitRepo::discover(&canonical_path).ok()?;
        let mut checkout_proof = checkout.finish_cleanup_recovery_proof(&proof.branch_ref)?;
        // Git can reconstruct the checkout identity while its metadata still
        // exists, but only the event carries the captured disposable roots.
        checkout_proof.schema_version = proof.schema_version;
        checkout_proof.disposable_ignored_root_prefixes =
            proof.disposable_ignored_root_prefixes.clone();
        if checkout.root() != canonical_path
            || !proof.equal_apart_from_volume_identity(&checkout_proof)
            || self.repo.resolve_ref(&proof.branch_ref).as_deref()
                != Some(proof.branch_tip.as_str())
        {
            return None;
        }
        // Only device numbers or volume UUIDs differ from the saved proof
        // (a remount since finish began, or a proof saved before UUIDs were
        // recorded). Identical device numbers keep the exact acceptance this
        // check always made, even when a recorded UUID cannot be read today;
        // a UUID that reads differently is still refused. Anything else must
        // pass the ownership re-proof every deletion lane shares, bound to
        // the head this proof recorded.
        if checkout_proof != proof {
            use crate::events::{CheckoutIdentityMatch, IDENTITY_VOLUME_UUID_UNAVAILABLE};
            let devices_unchanged = (
                proof.worktree_device,
                proof.git_pointer_device,
                proof.git_admin_device,
                proof.git_common_device,
            ) == (
                checkout_proof.worktree_device,
                checkout_proof.git_pointer_device,
                checkout_proof.git_admin_device,
                checkout_proof.git_common_device,
            );
            match proof
                .instance_witness()
                .compare_checkout_identity(&checkout_proof.instance_witness())
            {
                CheckoutIdentityMatch::Exact => {}
                CheckoutIdentityMatch::Differs(IDENTITY_VOLUME_UUID_UNAVAILABLE)
                    if devices_unchanged => {}
                _ => {
                    // `equal_apart_from_volume_identity` above already bound
                    // `proof.head` to the HEAD Git reported, and the re-proof
                    // binds it again (`recorded_head`, refusal `head_moved`)
                    // against the registration files it reads later. The
                    // repeat is deliberate: the first is the only HEAD
                    // binding on the exact path, and the later read catches a
                    // HEAD that moved after it, closer to the removal.
                    let reproof = self
                        .checkout_ownership_reproof(
                            lane,
                            &current,
                            worktree_path,
                            &proof.instance_witness(),
                            &checkout_proof.instance_witness(),
                            Some(proof.head.as_str()),
                            Some(status_limits.deadline),
                        )
                        .ok()?;
                    proof.ownership_reproof = Some(reproof);
                }
            }
        }
        let cleanup_policy = crate::AutoCleanupPolicy::load(self.main_root()).ok()?;
        if !checkout
            .has_only_unstaged_tracked_deletions_until_with_limits(
                &cleanup_policy,
                status_limits.deadline,
                status_limits.output_bytes,
                status_limits.path_fields,
            )
            .ok()?
            || !checkout
                .is_dirty_until_with_limits(
                    status_limits.deadline,
                    status_limits.output_bytes,
                    status_limits.path_fields,
                )
                .ok()?
        {
            return None;
        }

        let inventory = self.repo.worktree_inventory_for_run().ok()?;
        let matching_path = inventory
            .iter()
            .filter(|entry| entry.path.canonicalize().ok().as_ref() == Some(&canonical_path))
            .collect::<Vec<_>>();
        if matching_path.len() != 1 {
            return None;
        }
        let registration = matching_path[0];
        if registration.prunable
            || registration.bare
            || (registration.locked
                && registration.lock_reason.as_deref()
                    != Some(crate::git::BROKER_WORKTREE_LOCK_REASON))
            || registration.head.as_deref() != Some(proof.head.as_str())
            || registration.branch.as_deref() != Some(proof.branch_ref.as_str())
            || inventory
                .iter()
                .filter(|entry| entry.branch.as_deref() == Some(proof.branch_ref.as_str()))
                .count()
                != 1
        {
            return None;
        }

        let delivery_targets = self.cleanup_delivery_targets().ok()?;
        let (provenance, _) = self
            .cleanup_provenance(&current, &proof.head, &delivery_targets)
            .ok()?;
        if provenance.representation != CleanupRepresentation::Represented
            || self
                .refuse_live_checkout(current.id, worktree_path)
                .is_err()
        {
            return None;
        }
        Some(proof)
    }
}
