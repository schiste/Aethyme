//! Proving an interrupted cleanup left a removable orphan.

use super::*;

impl Broker {
    /// Validate a persisted finish removal after Git has already deregistered
    /// the checkout. The start event is written only after bounded cleanup
    /// eligibility has checked status under the lifecycle claim; its durable
    /// proof remains the authority when a partial removal has already deleted
    /// the worktree admin/index and fresh `git status` is no longer possible.
    /// The recorded root, pointer, admin directory, common directory, branch,
    /// and head identities bind that authority to this one checkout. A
    /// missing `.git` pointer is acceptable only under that exact proof,
    /// because a partial `remove_dir_all` may have unlinked it before dying.
    pub(in super::super) fn interrupted_finish_orphan_cleanup_proof(
        &self,
        session: &Session,
    ) -> Option<crate::events::FinishCleanupRecoveryProof> {
        self.interrupted_finish_orphan_cleanup_proof_in_lane(
            session,
            crate::auto_cleanup::OwnershipReproofLane::Quiet,
        )
    }

    /// [`Self::interrupted_finish_orphan_cleanup_proof`], counting its
    /// volume re-proof decisions in `lane` (only the cleanup that acts on
    /// the proof passes `Finish`).
    pub(super) fn interrupted_finish_orphan_cleanup_proof_in_lane(
        &self,
        _session: &Session,
        _lane: crate::auto_cleanup::OwnershipReproofLane,
    ) -> Option<crate::events::FinishCleanupRecoveryProof> {
        #[cfg(unix)]
        {
            self.interrupted_finish_orphan_cleanup_proof_unix(_session, _lane)
        }
        #[cfg(not(unix))]
        {
            None
        }
    }

    #[cfg(unix)]
    fn interrupted_finish_orphan_cleanup_proof_unix(
        &self,
        session: &Session,
        lane: crate::auto_cleanup::OwnershipReproofLane,
    ) -> Option<crate::events::FinishCleanupRecoveryProof> {
        use std::os::unix::fs::MetadataExt;

        let current = self.store.session(session.id).ok()?;
        let mut proof = self.finish_cleanup_recovery_intent(&current)?;
        if current.origin != SessionOrigin::Spawned
            || current.cleanup_state != crate::SessionCleanupState::Closed
            || current.worktree_path != session.worktree_path
            || current.branch != session.branch
        {
            return None;
        }
        let uuids = proof.volume_uuids.clone();
        let mut reproof = None;

        let worktree_path = Path::new(&current.worktree_path);
        let path_metadata = std::fs::symlink_metadata(worktree_path).ok()?;
        if path_metadata.file_type().is_symlink()
            || !path_metadata.is_dir()
            || path_metadata.ino() != proof.worktree_inode
            || !orphan_object_volume_matches(
                worktree_path,
                (path_metadata.dev(), path_metadata.ino()),
                proof.worktree_device,
                uuids.as_ref().map(|uuids| uuids.worktree),
                lane,
                &mut reproof,
            )
        {
            return None;
        }
        let (generation_device, generation_inode, generation_sha256) =
            crate::root_generation::read_path_with_identity(worktree_path)?;
        if (generation_device, generation_inode) != (path_metadata.dev(), path_metadata.ino())
            || proof.root_generation_sha256.as_deref() != Some(generation_sha256.as_str())
        {
            return None;
        }
        let canonical_path = worktree_path.canonicalize().ok()?;
        if canonical_path.to_str()? != proof.worktree_path
            || !self
                .is_broker_owned_worktree_root_checked(&current, worktree_path)
                .ok()?
        {
            return None;
        }

        let common_path = self.main_git_common_dir().ok()?.canonicalize().ok()?;
        let common_metadata = std::fs::symlink_metadata(&common_path).ok()?;
        if common_metadata.file_type().is_symlink()
            || !common_metadata.is_dir()
            || common_path.to_str()? != proof.git_common_path
            || common_metadata.ino() != proof.git_common_inode
            || !orphan_object_volume_matches(
                &common_path,
                (common_metadata.dev(), common_metadata.ino()),
                proof.git_common_device,
                uuids.as_ref().map(|uuids| uuids.git_common),
                lane,
                &mut reproof,
            )
        {
            return None;
        }
        let worktrees_path = common_path.join("worktrees");
        let worktrees_metadata = std::fs::symlink_metadata(&worktrees_path).ok()?;
        if worktrees_metadata.file_type().is_symlink() || !worktrees_metadata.is_dir() {
            return None;
        }
        let canonical_worktrees = worktrees_path.canonicalize().ok()?;
        let admin_path = Path::new(&proof.git_admin_path);
        let admin_name = admin_path.file_name()?;
        if !admin_path.is_absolute()
            || !matches!(admin_name.to_str(), Some(name) if !name.is_empty() && name != "." && name != "..")
            || canonical_worktrees.join(admin_name) != admin_path
        {
            return None;
        }
        match std::fs::symlink_metadata(admin_path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Ok(_) | Err(_) => return None,
        }

        let pointer_path = canonical_path.join(".git");
        match std::fs::symlink_metadata(&pointer_path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return None,
            Ok(_) => {
                let witness =
                    read_bounded_ownership_witness_with_metadata(&pointer_path).ok()??;
                if witness.metadata.ino() != proof.git_pointer_inode
                    || !orphan_object_volume_matches(
                        &pointer_path,
                        (witness.metadata.dev(), witness.metadata.ino()),
                        proof.git_pointer_device,
                        uuids.as_ref().map(|uuids| uuids.git_pointer),
                        lane,
                        &mut reproof,
                    )
                {
                    return None;
                }
                let pointer_text = std::str::from_utf8(&witness.bytes).ok()?;
                let pointed_admin = pointer_text
                    .lines()
                    .find_map(|line| line.strip_prefix("gitdir:"))?
                    .trim();
                let pointed_admin = PathBuf::from(pointed_admin);
                let pointed_admin = if pointed_admin.is_absolute() {
                    pointed_admin
                } else {
                    canonical_path.join(pointed_admin)
                };
                let pointed_admin_parent = pointed_admin.parent()?.canonicalize().ok()?;
                let pointed_admin = pointed_admin_parent.join(pointed_admin.file_name()?);
                if pointed_admin != admin_path {
                    return None;
                }
            }
        }

        let expected_branch_ref = format!("refs/heads/{}", current.branch);
        if proof.branch_ref != expected_branch_ref
            || proof.head != proof.branch_tip
            || self.repo.resolve_ref(&expected_branch_ref).as_deref()
                != Some(proof.branch_tip.as_str())
        {
            return None;
        }
        let inventory = self.repo.worktree_inventory().ok()?;
        if inventory.iter().any(|entry| {
            entry.branch.as_deref() == Some(expected_branch_ref.as_str())
                || entry.path == canonical_path
                || entry.path.canonicalize().ok().as_ref() == Some(&canonical_path)
        }) {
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
        if reproof.is_some() {
            lane.record_reproved();
        }
        proof.ownership_reproof = reproof;
        Some(proof)
    }
}
