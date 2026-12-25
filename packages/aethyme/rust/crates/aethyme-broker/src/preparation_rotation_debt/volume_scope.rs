//! The scope in which a renumbered volume is accepted.

use super::*;

/// Holds a [`VolumeProof`] for one recovery call and restores the previous
/// one when dropped, including on early return or panic, so scopes nest.
pub(super) struct RenumberedVolumeScope(pub(super) Option<VolumeProof>);

impl RenumberedVolumeScope {
    pub(super) fn enter(proof: VolumeProof) -> Self {
        Self(Some(VOLUME_PROOF.with(|current| current.replace(proof))))
    }
}

impl Drop for RenumberedVolumeScope {
    fn drop(&mut self) {
        if let Some(previous) = self.0.take() {
            VOLUME_PROOF.with(|current| *current.borrow_mut() = previous);
        }
    }
}
