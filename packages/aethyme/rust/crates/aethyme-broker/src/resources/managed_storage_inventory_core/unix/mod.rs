//! Traversal of a pinned root on Unix hosts.

use super::*;
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashSet};
use std::ffi::{CStr, CString, OsStr};
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;

mod frames;
mod scan;
mod scanner;

use frames::DirectoryFrame;
use frames::DirectoryStream;

pub(in crate::resources) struct InventoryScan<'a> {
    root: &'a PinnedManagedStorageRoot,
    parent_fd: OwnedFd,
    parent_before: libc::stat,
    leaf_c: CString,
    leaf_path: PathBuf,
    initial_root_stat: Option<libc::stat>,
    root_instance_id: Option<String>,
    scanner: TreeScanner,
    finished: bool,
}

pub(super) struct TreeScanner {
    pub(super) device: u64,
    pub(super) limits: ScanLimits,
    pub(super) deadline: Instant,
    pub(super) entry_count: usize,
    pub(super) pending_entries: usize,
    pub(super) allocated_bytes: u64,
    pub(super) seen_inodes: HashSet<(u64, u64)>,
    pub(super) digest: Sha256,
    pub(super) frames: Vec<DirectoryFrame>,
}
