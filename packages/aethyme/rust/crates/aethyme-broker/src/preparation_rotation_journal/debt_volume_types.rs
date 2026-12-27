//! The tables and limits of debt volume bindings.

use super::*;

/// Stable volume bindings for rotation debts. Additive at schema version 3,
/// like `rotation_root_volume`: older binaries never read it. One row per
/// cache root and repository binds the volume UUID observed for the debt with
/// payload digest `payload_sha256` to the exact cache-root identity bytes the
/// debt recorded (`root_identity`, device number included). A new debt for
/// the same repository replaces the row, and a completed recovery removes it
/// (`forget_debt_volume`). Until then it outlives the debt row: in-cache stage
/// proofs of that debt can remain after the journal row is completed, and
/// they name the same saved device.
pub(super) const DEBT_VOLUME_TABLE: &str = "CREATE TABLE IF NOT EXISTS rotation_debt_volume(
    root_path BLOB NOT NULL CHECK(length(root_path) BETWEEN 1 AND 4096),
    repository TEXT NOT NULL CHECK(length(repository)=64),
    payload_sha256 BLOB NOT NULL CHECK(length(payload_sha256)=32),
    root_identity BLOB NOT NULL CHECK(length(root_identity) BETWEEN 1 AND 512),
    volume_uuid BLOB NOT NULL CHECK(length(volume_uuid)=16),
    rule TEXT NOT NULL CHECK(length(rule) BETWEEN 1 AND 64),
    recorded_at_ms INTEGER NOT NULL,
    PRIMARY KEY(root_path, repository)
 ) WITHOUT ROWID;";

/// Filesystem keys (device number and filesystem ID) a cache root was seen
/// under while recovery wrote rotation records, each with the volume UUID it
/// had then. Additive like the other volume tables. Records written during a
/// re-proven recovery carry the live key; if the volume is renumbered again
/// before the debt completes, this row is what proves that key too.
pub(super) const VOLUME_KEY_TABLE: &str = "CREATE TABLE IF NOT EXISTS rotation_volume_key(
    root_path BLOB NOT NULL CHECK(length(root_path) BETWEEN 1 AND 4096),
    filesystem_key TEXT NOT NULL CHECK(length(filesystem_key) BETWEEN 3 AND 160),
    volume_uuid BLOB NOT NULL CHECK(length(volume_uuid)=16),
    recorded_at_ms INTEGER NOT NULL,
    PRIMARY KEY(root_path, filesystem_key)
 ) WITHOUT ROWID;";

/// Rows kept at most in `rotation_debt_volume`. Orphans of removed roots are
/// pruned first; at the cap, the oldest bindings no journaled debt row holds
/// any more (leaked when a completed recovery never retired them) make room.
/// With at most [`MAX_DEBT_ROWS`] debt rows a full table always holds such a
/// binding, so the refusal that follows is defensive only.
pub(super) const MAX_DEBT_VOLUME_ROWS: i64 = 4 * MAX_DEBT_ROWS;

/// Unprotected keys kept per cache root and volume UUID in
/// `rotation_volume_key`; see [`prune_unprotected_volume_keys`].
pub(super) const MAX_VOLUME_KEYS_PER_ROOT: i64 = 16;

/// Hard bound on the keys of one cache root and volume UUID while a pending
/// debt protects them from pruning. A key past it is not recorded, so the
/// recovery that needed it refuses instead of the table growing.
pub(super) const MAX_PROTECTED_VOLUME_KEYS: i64 = 16 * MAX_VOLUME_KEYS_PER_ROOT;

/// One debt's volume binding, read without mutating the journal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DebtVolumeBinding {
    pub(crate) payload_sha256: [u8; 32],
    /// The cache-root identity bytes the debt recorded when it was bound.
    pub(crate) root_identity: Vec<u8>,
    pub(crate) volume_uuid: [u8; 16],
    /// The rule that proved the volume when the binding was written.
    pub(crate) rule: String,
}

impl DebtVolumeBinding {
    /// Whether this binding was recorded for exactly `payload`.
    pub(crate) fn names_payload(&self, payload: &[u8]) -> bool {
        self.payload_sha256.as_slice() == Sha256::digest(payload).as_slice()
    }
}
