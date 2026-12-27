//! Which archives the floor selects, and in what order.

use super::*;

/// One archive on the volume, as the floor sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FloorArchive {
    /// The manifest's creation time (epoch ms).
    pub created_ms: u64,
    /// Its measured size.
    pub bytes: u64,
    /// A rule known before any Git read keeps it: the owner's keep marker,
    /// its promised minimum retention, no creation time, or still being
    /// written.
    pub protected: bool,
}

/// The order removals are tried in: the unprotected archives, oldest first
/// by creation (ties by position), whichever repository each belongs to.
pub fn floor_order(archives: &[FloorArchive]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..archives.len())
        .filter(|&index| !archives[index].protected)
        .collect();
    order.sort_by_key(|&index| (archives[index].created_ms, index));
    order
}

/// The archives the floor removes, assuming each removal frees its measured
/// size, and why it stops: oldest first, protected ones never, and no more
/// once the projected free space reaches the floor.
pub fn select(archives: &[FloorArchive], free: Option<u64>, floor: u64) -> (Vec<usize>, FloorStop) {
    let mut progress = FloorProgress::for_archives(archives, free, floor);
    let mut chosen = Vec::new();
    for index in floor_order(archives) {
        if !progress.short() {
            break;
        }
        chosen.push(index);
        progress.record(archives[index].bytes);
    }
    (chosen, progress.stop(false))
}
