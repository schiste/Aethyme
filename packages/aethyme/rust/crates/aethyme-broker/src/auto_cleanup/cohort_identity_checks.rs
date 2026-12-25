//! Whether a checkout on disk is still the one its cohort proved.

use super::*;

impl ClosedArtifactCheckoutCohort {
    /// Whether a spawn witness in this verified cohort saw `device` on this
    /// repository's own `.git`. It is durable evidence that a legacy marker's
    /// saved primary device number named this repository's volume.
    pub(crate) fn witnesses_primary_git_device(&self, primary_root: &Path, device: u64) -> bool {
        let git_common = primary_root.join(".git");
        self.sessions.iter().any(|session| {
            session
                .spawned_instance_witness
                .as_ref()
                .is_some_and(|witness| {
                    witness.git_common_device == device
                        && Path::new(&witness.git_common_path) == git_common
                })
        })
    }

    /// Whether a spawn witness in this verified cohort saw `device` on this
    /// exact checkout root object. A legacy marker saved the checkout's
    /// mount-scoped device number; macOS renumbers it on remount, so the
    /// witness, not the live mount, is the evidence that it named this checkout.
    pub(crate) fn witnesses_checkout_root_device(
        &self,
        checkout_root: &Path,
        device: u64,
        inode: u64,
    ) -> bool {
        self.sessions.iter().any(|session| {
            session
                .spawned_instance_witness
                .as_ref()
                .is_some_and(|witness| {
                    witness.worktree_device == device
                        && witness.worktree_inode == inode
                        && Path::new(&witness.worktree_path) == checkout_root
                })
        })
    }

    /// The final mutation guard: the checkout is still the instance this
    /// cohort proved. A cohort that needed an ownership re-proof accepts only
    /// the same re-proof's filesystem half again (unchanged paths, inodes and
    /// root generation under the same kind of device change); its Git half
    /// was made when the cohort was built, moments before.
    pub(crate) fn matches_checkout_instance(&self, checkout: &GitRepo) -> bool {
        self.worktree.as_path() == checkout.root()
            && self
                .sessions
                .iter()
                .find(|session| session.id == self.owner_session_id)
                .and_then(|session| session.spawned_instance_witness.as_ref())
                .is_some_and(|expected| {
                    checkout
                        .spawned_worktree_instance_witness()
                        .as_ref()
                        .is_some_and(|current| {
                            cohort_identity_still_holds(self.ownership_reproof, expected, current)
                        })
                })
    }
}

/// The final-guard rule of [`ClosedArtifactCheckoutCohort::matches_checkout_instance`]:
/// an exact witness match, or the same kind of re-proof the cohort recorded.
/// A cohort proven exactly never accepts a later renumber, and a re-proven
/// cohort never accepts another kind of device change or changed objects.
pub(super) fn cohort_identity_still_holds(
    cohort_reproof: Option<&'static str>,
    expected: &crate::events::SpawnedWorktreeInstanceWitness,
    current: &crate::events::SpawnedWorktreeInstanceWitness,
) -> bool {
    use crate::events::CheckoutIdentityMatch;
    expected.matches_current_instance(current)
        || matches!(
            (cohort_reproof, expected.compare_checkout_identity(current)),
            (
                Some(OWNERSHIP_REPROOF_DEVICE_RENUMBER),
                CheckoutIdentityMatch::DeviceRenumber
            ) | (
                Some(OWNERSHIP_REPROOF_VOLUME_UUID),
                CheckoutIdentityMatch::VolumeUuid
            )
        )
}
