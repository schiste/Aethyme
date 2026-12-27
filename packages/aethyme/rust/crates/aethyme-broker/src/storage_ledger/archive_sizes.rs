//! Measured archive sizes and the file that keeps them.

use super::*;

/// One measured archive in [`ArchiveBoundState`]: a complete archive
/// never changes, so its size, measured once, stays valid while the same
/// archive (same path, same creation time) is there.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MeasuredArchiveSize {
    pub created_at_ms: i64,
    pub bytes: u64,
}

/// An archive the broker cannot vouch for, in [`ArchiveBoundState`]: its
/// content may change, so it is walked again whenever a pass reaches it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnownedArchiveSize {
    /// What the last completed walk found, if any: counted in the total of
    /// a pass that could not walk it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
    /// When that walk completed; `0` once a later walk failed. Past
    /// [`UNOWNED_SIZE_FRESH_MS`] the bytes still count, but the total is
    /// not known.
    #[serde(default)]
    pub measured_at_ms: i64,
    /// When a walk was last tried: the one tried longest ago goes first, so
    /// one that is always too large cannot hold back the others.
    #[serde(default)]
    pub tried_at_ms: i64,
}

/// How long the size of an archive the broker cannot vouch for stands in for
/// a new walk: it may have grown since.
pub const UNOWNED_SIZE_FRESH_MS: i64 = 24 * 60 * 60 * 1_000;

impl UnownedArchiveSize {
    /// Whether the size is recent enough for a known total.
    pub fn fresh(&self, now_ms: i64) -> bool {
        self.bytes.is_some()
            && now_ms >= self.measured_at_ms
            && now_ms - self.measured_at_ms < UNOWNED_SIZE_FRESH_MS
    }
}

pub(super) fn recovery_archive_sizes_path(host_state: &Path, repository: &str) -> PathBuf {
    use sha2::Digest as _;
    // Beside the usage record, with an extension the usage reader skips.
    host_state
        .join(RECOVERY_ARCHIVE_USAGE_DIRECTORY)
        .join(format!(
            "{:x}.archive-sizes",
            sha2::Sha256::digest(repository.as_bytes())
        ))
}
