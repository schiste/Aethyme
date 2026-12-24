//! File operations confined beneath a validated root.
//!
//! Transcripts hold secrets, and the lane removes originals unattended, so
//! every create, read, link and unlink goes through a [`Root`]:
//! - the root itself must exist, be a real directory (never a symbolic
//!   link) and be owned by the current user;
//! - every path below it is walked one component at a time with
//!   `openat(O_DIRECTORY | O_NOFOLLOW)`, so no symbolic link inside the root
//!   is ever followed, and each directory must be on the root's device, so
//!   no mount point is crossed;
//! - files are opened with `O_NOFOLLOW`, and an entry is only acted on when
//!   `fstatat(AT_SYMLINK_NOFOLLOW)` shows a regular file on the root's
//!   device;
//! - new files are created with `O_CREAT | O_EXCL | O_NOFOLLOW` and mode
//!   0600, new directories with mode 0700, and a directory an archive is
//!   written into is narrowed to 0700;
//! - publication is `linkat`, which never replaces an existing entry.

// `stat` field types differ between Linux and macOS; the casts below are
// no-ops on one platform and widenings on the other.
#![allow(clippy::unnecessary_cast)]

use std::ffi::{CString, OsStr};
use std::fs::File;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

mod create;
mod descend;
mod durability;
mod identity;
mod inspect;
mod remove;
mod root;
mod syscalls;
mod temp;

pub(crate) use durability::full_sync;
pub(crate) use durability::full_sync_fallbacks;
use identity::current_uid;
use identity::is_dir;
use identity::is_regular;
use root::open_directory_at;
use syscalls::c_name;
use syscalls::check;
use syscalls::fstat;
use syscalls::unique_name;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Times `F_FULLFSYNC` was refused and plain `fsync` stood in (macOS).
static FULL_SYNC_FALLBACKS: AtomicU64 = AtomicU64::new(0);

/// The identity of a file at one moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Stamp {
    pub len: u64,
    pub modified_sec: i64,
    pub modified_nsec: i64,
    pub inode: u64,
    pub device: u64,
}

/// A validated directory everything else is confined beneath.
#[derive(Debug)]
pub(crate) struct Root {
    path: PathBuf,
    fd: OwnedFd,
    device: u64,
}

/// One directory beneath a [`Root`], opened without following links.
#[derive(Debug)]
pub(crate) struct Dir {
    fd: OwnedFd,
    device: u64,
}

/// A temporary file that is removed on drop unless it was published.
pub(crate) struct TempFile<'a> {
    dir: &'a Dir,
    pub name: CString,
    pub file: File,
    armed: bool,
}

impl Drop for TempFile<'_> {
    fn drop(&mut self) {
        if self.armed {
            super::best_effort(self.dir.unlink(&self.name));
        }
    }
}
