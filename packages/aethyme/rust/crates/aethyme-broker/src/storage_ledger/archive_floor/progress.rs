//! How far the floor is from being met.

use super::*;

/// Progress towards the floor on one volume: the free space read before
/// any removal (`None` when it cannot be read) plus the bytes removed since,
/// and the bytes of the archives no rule kept in advance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FloorProgress {
    pub(super) free_before: Option<u64>,
    pub(super) floor: u64,
    pub(super) freed: u64,
    pub(super) removable: u64,
}

impl FloorProgress {
    pub fn new(free_before: Option<u64>, floor: u64) -> Self {
        Self {
            free_before,
            floor,
            freed: 0,
            removable: 0,
        }
    }

    /// The progress on `archives`, counting what they could free at most.
    pub fn for_archives(archives: &[FloorArchive], free_before: Option<u64>, floor: u64) -> Self {
        Self {
            removable: archives
                .iter()
                .filter(|archive| !archive.protected)
                .fold(0, |sum: u64, archive| sum.saturating_add(archive.bytes)),
            ..Self::new(free_before, floor)
        }
    }

    /// Whether every archive no rule keeps in advance could not close a
    /// quarter of the shortfall the volume started with.
    pub fn cannot_close(&self) -> bool {
        self.free_before.is_some_and(|free| {
            let shortfall = self.floor.saturating_sub(free);
            shortfall > 0 && self.removable.saturating_mul(4) < shortfall
        })
    }

    /// Whether the projected free space is still below the floor. An
    /// unreadable volume is never short: nothing is removed on a guess.
    pub fn short(&self) -> bool {
        self.free_before
            .is_some_and(|free| free.saturating_add(self.freed) < self.floor)
    }
}
