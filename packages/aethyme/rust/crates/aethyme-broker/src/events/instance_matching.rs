//! Compare a saved checkout identity with the current one.

use super::*;

impl SpawnedWorktreeInstanceWitness {
    /// Filesystem object identity alone, without generation equality, for
    /// recognizing an already removed historical alias. Mount-number changes
    /// on a saved UUID are not evidence of a different checkout object.
    pub(crate) fn same_checkout_objects(&self, current: &Self) -> bool {
        self.same_git_common(current)
            && Self::same_object(
                self.worktree_device,
                self.worktree_inode,
                self.volume_uuids.as_ref().map(|v| v.worktree),
                current.worktree_device,
                current.worktree_inode,
                current.volume_uuids.as_ref().map(|v| v.worktree),
            )
            && Self::same_object(
                self.git_pointer_device,
                self.git_pointer_inode,
                self.volume_uuids.as_ref().map(|v| v.git_pointer),
                current.git_pointer_device,
                current.git_pointer_inode,
                current.volume_uuids.as_ref().map(|v| v.git_pointer),
            )
            && Self::same_object(
                self.git_admin_device,
                self.git_admin_inode,
                self.volume_uuids.as_ref().map(|v| v.git_admin),
                current.git_admin_device,
                current.git_admin_inode,
                current.volume_uuids.as_ref().map(|v| v.git_admin),
            )
    }

    /// Identity for reviewing artifact-use markers, which removes only a
    /// marker and never a checkout. macOS renumbers mounts, so a witness saved
    /// without volume UUIDs can differ from today's device numbers while
    /// naming the same objects. The random root generation written at spawn
    /// already binds this checkout, so such a witness compares paths, inodes
    /// and that generation here. A saved UUID must still match, and a witness
    /// without a generation stays unsupported. Reclaiming a checkout keeps the
    /// exact checks in [`Self::matches_current_instance`].
    pub(crate) fn matches_instance_for_marker_review(&self, current: &Self) -> bool {
        let same = |saved_inode: u64,
                    saved_uuid: Option<[u8; 16]>,
                    current_inode: u64,
                    current_uuid: Option<[u8; 16]>| {
            saved_inode == current_inode
                && saved_uuid.is_none_or(|saved| current_uuid == Some(saved))
        };
        let saved = self.volume_uuids.as_ref();
        let observed = current.volume_uuids.as_ref();
        self.is_supported()
            && current.is_supported()
            && self.worktree_path == current.worktree_path
            && self.git_admin_path == current.git_admin_path
            && self.git_common_path == current.git_common_path
            && self.root_generation_sha256 == current.root_generation_sha256
            && same(
                self.worktree_inode,
                saved.map(|v| v.worktree),
                current.worktree_inode,
                observed.map(|v| v.worktree),
            )
            && same(
                self.git_pointer_inode,
                saved.map(|v| v.git_pointer),
                current.git_pointer_inode,
                observed.map(|v| v.git_pointer),
            )
            && same(
                self.git_admin_inode,
                saved.map(|v| v.git_admin),
                current.git_admin_inode,
                observed.map(|v| v.git_admin),
            )
            && same(
                self.git_common_inode,
                saved.map(|v| v.git_common),
                current.git_common_inode,
                observed.map(|v| v.git_common),
            )
    }

    /// The filesystem half of every ownership re-proof: how this saved
    /// identity relates to today's observation of the same four objects.
    /// Paths, inodes and the random root generation must be unchanged. When
    /// device numbers differ, a volume UUID saved for an object must equal
    /// today's UUID of that object (an unknown UUID today is a refusal, never
    /// a fallback); a witness saved without UUIDs must keep the four objects'
    /// device-sharing pattern. Neither non-exact answer is authority on its
    /// own: the Git registration proof in `auto_cleanup` must also hold.
    pub(crate) fn compare_checkout_identity(&self, current: &Self) -> CheckoutIdentityMatch {
        use CheckoutIdentityMatch::{DeviceRenumber, Differs, Exact, VolumeUuid};
        if !self.is_supported() {
            return Differs(IDENTITY_SAVED_UNSUPPORTED);
        }
        if !current.is_supported() {
            return Differs(IDENTITY_CURRENT_UNSUPPORTED);
        }
        if self.worktree_path != current.worktree_path
            || self.git_admin_path != current.git_admin_path
            || self.git_common_path != current.git_common_path
        {
            return Differs(IDENTITY_PATH_CHANGED);
        }
        if self.root_generation_sha256 != current.root_generation_sha256 {
            return Differs(IDENTITY_GENERATION_CHANGED);
        }
        if self.worktree_inode != current.worktree_inode
            || self.git_pointer_inode != current.git_pointer_inode
            || self.git_admin_inode != current.git_admin_inode
            || self.git_common_inode != current.git_common_inode
        {
            return Differs(IDENTITY_INODE_CHANGED);
        }
        let saved_devices = self.devices();
        let current_devices = current.devices();
        match (&self.volume_uuids, &current.volume_uuids) {
            (Some(saved), Some(observed)) if saved != observed => {
                Differs(IDENTITY_VOLUME_UUID_DIFFERS)
            }
            (Some(_), None) => Differs(IDENTITY_VOLUME_UUID_UNAVAILABLE),
            _ if saved_devices == current_devices => Exact,
            (Some(_), Some(_)) => VolumeUuid,
            (None, _) => {
                let same_sharing = (0..4).all(|left| {
                    (0..4).all(|right| {
                        (saved_devices[left] == saved_devices[right])
                            == (current_devices[left] == current_devices[right])
                    })
                });
                if same_sharing {
                    DeviceRenumber
                } else {
                    Differs(IDENTITY_DEVICE_SHARING_CHANGED)
                }
            }
        }
    }

    fn devices(&self) -> [u64; 4] {
        [
            self.worktree_device,
            self.git_pointer_device,
            self.git_admin_device,
            self.git_common_device,
        ]
    }
}

/// How a saved checkout identity relates to today's observation of the same
/// objects ([`SpawnedWorktreeInstanceWitness::compare_checkout_identity`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CheckoutIdentityMatch {
    /// Paths, devices, inodes, generation and any recorded UUIDs are equal.
    Exact,
    /// Only device numbers differ, and every object's saved volume UUID
    /// equals today's: the volume was remounted.
    VolumeUuid,
    /// Only device numbers differ on a record saved without volume UUIDs,
    /// and the four objects kept their device-sharing pattern.
    DeviceRenumber,
    /// Anything else; the first differing condition.
    Differs(&'static str),
}

pub(crate) const IDENTITY_SAVED_UNSUPPORTED: &str =
    "the saved spawn identity is not a supported record";

pub(crate) const IDENTITY_CURRENT_UNSUPPORTED: &str =
    "today's checkout identity is not a supported record";

pub(crate) const IDENTITY_PATH_CHANGED: &str = "a recorded checkout or Git path changed";

pub(crate) const IDENTITY_GENERATION_CHANGED: &str = "the spawn root generation changed";

pub(crate) const IDENTITY_INODE_CHANGED: &str = "a recorded inode changed";

pub(crate) const IDENTITY_VOLUME_UUID_DIFFERS: &str = "a recorded volume UUID differs";

pub(crate) const IDENTITY_VOLUME_UUID_UNAVAILABLE: &str =
    "a recorded volume UUID cannot be observed today";

pub(crate) const IDENTITY_DEVICE_SHARING_CHANGED: &str =
    "the device-sharing pattern of the four objects changed";
