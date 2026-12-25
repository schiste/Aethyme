//! Bounds of one removal.

use super::*;

/// How many times a directory refilled by a concurrent writer is swept
/// again before the error is reported.
pub(super) const TREE_REMOVAL_ATTEMPTS: usize = 3;

/// Recovery manifests can be larger than ordinary marker files, but
/// retaining an unbounded marker in memory would make cleanup itself an
/// unbounded allocation. Refuse before mutation when it exceeds this cap.
pub(super) const MAX_WITNESS_RESTORE_BYTES: u64 = 16 * 1024 * 1024;
