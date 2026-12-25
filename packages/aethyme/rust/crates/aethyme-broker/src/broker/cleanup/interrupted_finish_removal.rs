//! Resuming an interrupted finish cleanup.

use super::*;

impl Broker {
    pub(super) fn resume_interrupted_finish_cleanup(
        &mut self,
        session: &Session,
        expected_proof: &crate::events::FinishCleanupRecoveryProof,
        status_limits: CleanupStatusLimits,
    ) -> Result<(), BrokerOpError> {
        let worktree_path = PathBuf::from(&session.worktree_path);
        self.refuse_live_checkout(session.id, &worktree_path)?;
        if self.interrupted_finish_cleanup_proof_with_status_limits(session, status_limits)
            != Some(expected_proof.clone())
        {
            return Err(BrokerOpError::DirtyWorktree {
                id: session.id,
                reason: "the interrupted finish cleanup identity or safety checks changed; inspect the worktree before retrying".into(),
            });
        }

        let policy = crate::AutoCleanupPolicy::load(self.main_root()).map_err(|reason| {
            BrokerOpError::DirtyWorktree {
                id: session.id,
                reason,
            }
        })?;
        if let Some(reason) = crate::auto_cleanup::ignored_content_reason(&worktree_path, &policy)
            .map_err(|reason| BrokerOpError::DirtyWorktree {
            id: session.id,
            reason,
        })? {
            return Err(BrokerOpError::DirtyWorktree {
                id: session.id,
                reason,
            });
        }

        // `--force` is confined to this validated interrupted finish. The
        // exact registered checkout, represented head, and unstaged-deletion
        // only status were rechecked immediately above. Preserve Git's
        // refusal if its registration or the directory changed after the
        // proof; the generic orphan fallback is not authorized here.
        self.remove_registered_checkout(session, &worktree_path, true)?;
        match std::fs::symlink_metadata(&worktree_path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Ok(_) => {
                return Err(BrokerOpError::DirtyWorktree {
                    id: session.id,
                    reason: "the interrupted finish worktree path still exists after Git removal"
                        .into(),
                });
            }
            Err(source) => {
                return Err(BrokerError::Io {
                    path: worktree_path.clone(),
                    source,
                }
                .into());
            }
        }

        self.refuse_live_checkout(session.id, &worktree_path)?;
        let current = self.store.session(session.id)?;
        if current.cleanup_state != crate::SessionCleanupState::Closed
            || current.origin != SessionOrigin::Spawned
            || current.worktree_path != session.worktree_path
            || current.branch != session.branch
        {
            return Err(BrokerOpError::DirtyWorktree {
                id: session.id,
                reason: "the session is no longer the same closed cleanup owner".into(),
            });
        }
        let inventory = self.repo.worktree_inventory()?;
        if inventory
            .iter()
            .any(|entry| entry.branch.as_deref() == Some(expected_proof.branch_ref.as_str()))
        {
            return Err(BrokerOpError::DirtyWorktree {
                id: session.id,
                reason: "the session branch is now checked out by a registered worktree".into(),
            });
        }
        let delivery_targets = self.cleanup_delivery_targets()?;
        let (provenance, _) =
            self.cleanup_provenance(&current, &expected_proof.head, &delivery_targets)?;
        if provenance.representation != CleanupRepresentation::Represented {
            return Err(BrokerOpError::DirtyWorktree {
                id: session.id,
                reason: "the session head is no longer represented on a delivery target".into(),
            });
        }
        self.repo
            .delete_branch_ref_checked(&session.branch, &expected_proof.branch_tip)?;
        self.mark_removed_checkout_sessions_cleaned(&[session.id], session.id)?;
        // Reported once, by the removal it authorized.
        self.cleanup_ownership_reproof
            .set(expected_proof.ownership_reproof);
        Ok(())
    }

    pub(super) fn resume_interrupted_finish_orphan_cleanup(
        &mut self,
        session: &Session,
        expected_proof: &crate::events::FinishCleanupRecoveryProof,
    ) -> Result<(), BrokerOpError> {
        let worktree_path = PathBuf::from(&session.worktree_path);
        self.refuse_live_checkout(session.id, &worktree_path)?;
        if self.interrupted_finish_orphan_cleanup_proof(session) != Some(expected_proof.clone()) {
            return Err(BrokerOpError::DirtyWorktree {
                id: session.id,
                reason: "the interrupted orphan cleanup identity or safety checks changed; inspect the remaining files before retrying".into(),
            });
        }

        let policy = crate::AutoCleanupPolicy::load(self.main_root()).map_err(|reason| {
            BrokerOpError::DirtyWorktree {
                id: session.id,
                reason,
            }
        })?;
        if policy.strict {
            return Err(BrokerOpError::DirtyWorktree {
                id: session.id,
                reason: "strict cleanup preserves interrupted orphan residue; Git metadata is unavailable to classify it, so remove it manually".into(),
            });
        }

        // Older finish intents could authorize arbitrary ignored directories.
        // Recheck every surviving prefix against the current policy before an
        // orphan retry; a durable old intent does not override new safeguards.
        let mut current_proof = expected_proof.clone();
        if current_proof.ownership_reproof.is_some() {
            // The proof was just re-proven by volume UUID: bind the removal's
            // fd-level identity checks to today's device numbers of those
            // same objects, re-proven once more here.
            rebind_orphan_proof_devices(&mut current_proof, &worktree_path).map_err(|reason| {
                BrokerOpError::DirtyWorktree {
                    id: session.id,
                    reason: format!(
                        "the interrupted orphan cleanup identity changed after its re-proof; preserved it for inspection: {reason}"
                    ),
                }
            })?;
        }
        current_proof.disposable_ignored_root_prefixes.clear();
        for prefix in &expected_proof.disposable_ignored_root_prefixes {
            let path = worktree_path.join(prefix.trim_end_matches('/'));
            match std::fs::symlink_metadata(&path) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Ok(metadata) if metadata.is_dir() => {}
                _ => {
                    return Err(BrokerOpError::DirtyWorktree {
                        id: session.id,
                        reason: format!(
                            "ignored cleanup prefix {prefix} cannot be safely verified"
                        ),
                    });
                }
            }
            // The checkout's `.git` file may be gone, and the metadata partly
            // removed: judge what is left against this repository's store.
            let jj_residue = crate::vcs::is_workspace_metadata_path(prefix)
                && crate::vcs::is_shared_workspace_residue(self.main_root(), &worktree_path);
            if !jj_residue {
                crate::auto_cleanup::classify_ignored(&worktree_path, prefix, &policy).map_err(
                    |reason| BrokerOpError::DirtyWorktree {
                        id: session.id,
                        reason,
                    },
                )?;
            }
            current_proof
                .disposable_ignored_root_prefixes
                .push(prefix.clone());
        }

        self.forget_jj_workspace_before_cleanup(session, &worktree_path)?;
        if let Err(reason) =
            remove_authorized_orphan_tree(&self.repo, &worktree_path, &current_proof)
        {
            return Err(BrokerOpError::DirtyWorktree {
                id: session.id,
                reason: format!(
                    "interrupted orphan removal preserved unverified residue and retained the branch and session for retry: {reason}"
                ),
            });
        }
        require_worktree_path_absent(&worktree_path, session.id)?;
        self.refuse_live_checkout(session.id, &worktree_path)?;
        let current = self.store.session(session.id)?;
        if current.cleanup_state != crate::SessionCleanupState::Closed
            || current.origin != SessionOrigin::Spawned
            || current.worktree_path != session.worktree_path
            || current.branch != session.branch
        {
            return Err(BrokerOpError::DirtyWorktree {
                id: session.id,
                reason: "the session is no longer the same closed orphan cleanup owner".into(),
            });
        }
        self.ensure_orphan_branch_not_checked_out(
            session.id,
            &expected_proof.branch_ref,
            &expected_proof.branch_tip,
            None,
        )?;
        let delivery_targets = self.cleanup_delivery_targets()?;
        let (provenance, _) =
            self.cleanup_provenance(&current, &expected_proof.head, &delivery_targets)?;
        if provenance.representation != CleanupRepresentation::Represented {
            return Err(BrokerOpError::DirtyWorktree {
                id: session.id,
                reason: "the session head is no longer represented on a delivery target".into(),
            });
        }
        self.repo
            .delete_branch_ref_checked(&session.branch, &expected_proof.branch_tip)?;
        self.mark_removed_checkout_sessions_cleaned(&[session.id], session.id)?;
        // Reported once, by the removal it authorized.
        self.cleanup_ownership_reproof
            .set(expected_proof.ownership_reproof);
        Ok(())
    }
}
