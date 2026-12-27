use super::*;
use std::ffi::CString;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};

mod directories;
mod inventory;
mod marker_files;
mod publication;
mod random;
mod syncing;

use directories::c_name;
use directories::checked_stat_identity_cast;
pub(super) use directories::open_verified_directory;
pub(super) use directories::verify_directory_name;
pub(super) use inventory::inspect_marker_inventory;
pub(super) use inventory::marker_temporary_names;
use marker_files::open_marker_file;
pub(super) use marker_files::read_marker_file;
use marker_files::stat_at;
pub(super) use publication::create_temporary_marker;
pub(super) use publication::new_uuid_v4;
pub(super) use publication::publish_temporary;
use random::random_bytes;
use random::random_hex;
pub(super) use syncing::sync_directory;
pub(super) use syncing::sync_marker_file;
pub(super) use syncing::unlink_temporary;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct DirectoryIdentity {
    device: u64,
    inode: u64,
    uid: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct FileIdentity {
    pub(super) device: u64,
    pub(super) inode: u64,
    pub(super) uid: u32,
    pub(super) mode: u32,
    pub(super) links: u64,
    pub(super) size: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct MarkerFile {
    pub(super) name: String,
    pub(super) identity: FileIdentity,
    pub(super) uuid: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct MarkerInventory {
    pub(super) target: Option<MarkerFile>,
    pub(super) temporaries: Vec<MarkerFile>,
}
