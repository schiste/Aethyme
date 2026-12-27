//! Counting what a hash read.

use super::*;

/// The entry count in an index file's header (bytes 8 to 12, big-endian).
pub(super) fn index_entry_count(index: &Path) -> Option<u64> {
    let mut header = [0_u8; 12];
    let mut file = std::fs::File::open(index).ok()?;
    file.read_exact(&mut header).ok()?;
    header
        .starts_with(b"DIRC")
        .then_some(u64::from(u32::from_be_bytes([
            header[8], header[9], header[10], header[11],
        ])))
}

pub(super) fn count_nul_records(bytes: &[u8]) -> u64 {
    bytes.iter().filter(|byte| **byte == 0).count() as u64
}

/// Add one tree hash's file counts to the command's `tree_hash_files`
/// attachment (totals for the whole command, so the last write is complete).
pub(super) fn record_tree_hash_files(tracked: u64, untracked: u64) {
    let tracked = TREE_HASH_TRACKED_FILES.fetch_add(tracked, Ordering::Relaxed) + tracked;
    let untracked = TREE_HASH_UNTRACKED_FILES.fetch_add(untracked, Ordering::Relaxed) + untracked;
    let hashes = TREE_HASHES.fetch_add(1, Ordering::Relaxed) + 1;
    crate::phase_telemetry::attach(
        "tree_hash_files",
        serde_json::json!({
            "hashes": hashes,
            "tracked_entries": tracked,
            "untracked_files": untracked,
        }),
    );
}
