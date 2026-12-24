//! Shared bounded traversal core for pinned managed-storage roots.
//!
//! The public owner supplies the exact root binding and keeps its host lease
//! fresh around polls. Each poll budgets one directory read/queue operation
//! or one entry visit; the established deadline is cooperative and cannot
//! interrupt a blocking filesystem syscall. This module owns only the no-follow
//! inventory state; it does not reserve resources or create another owner.

use super::{
    HostResourceError, SCAN_MAX_DEPTH, SCAN_MAX_DURATION, SCAN_MAX_ENTRIES, managed_storage_refusal,
};
#[cfg(any(target_os = "macos", target_os = "linux"))]
use super::{
    cstring_from_os, device_id, ensure_same_identity, file_type, filesystem_identity, fstat,
    get_errno, io_failure, open_absolute_directory_nofollow, openat_directory, openat_regular,
    parse_filesystem_identity, same_identity, scan_refusal, set_errno, stat_at,
};
#[cfg(any(target_os = "macos", target_os = "linux"))]
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::time::Duration;
#[cfg(any(target_os = "macos", target_os = "linux"))]
use std::time::Instant;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(in crate::resources) use unix::InventoryScan;

#[path = "managed_storage_inventory_core/limits.rs"]
mod limits;
#[path = "managed_storage_inventory_core/pinned_identity.rs"]
mod pinned_identity;
#[path = "managed_storage_inventory_core/pinned_names.rs"]
mod pinned_names;
#[path = "managed_storage_inventory_core/pinned_open.rs"]
mod pinned_open;
#[path = "managed_storage_inventory_core/tree_receipt.rs"]
mod tree_receipt;
#[path = "managed_storage_inventory_core/tree_totals.rs"]
mod tree_totals;
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[path = "managed_storage_inventory_core/unix/mod.rs"]
mod unix;

#[derive(Debug)]
pub(in crate::resources) struct PinnedManagedStorageRoot {
    parent: PathBuf,
    leaf: std::ffi::OsString,
    materialization: String,
    parent_device: u64,
    parent_inode: u64,
    identity: String,
    filesystem_id: String,
}

#[derive(Clone, Copy, Debug)]
pub(in crate::resources) struct ScanLimits {
    max_entries: usize,
    max_depth: usize,
    max_duration: Duration,
}

#[derive(Debug, PartialEq, Eq)]
pub(in crate::resources) struct TreeInventory {
    allocated_bytes: u64,
    root_instance_id: Option<String>,
    entry_count: usize,
    inventory_digest: String,
    root_present: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub(in crate::resources) enum InventoryScanPoll {
    Pending,
    Complete(TreeInventory),
}
