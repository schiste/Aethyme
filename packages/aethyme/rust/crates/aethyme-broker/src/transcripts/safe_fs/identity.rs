//! File kind, owner and the stamp that identifies a file.

use super::*;

pub(super) fn is_dir(stat: &libc::stat) -> bool {
    stat.st_mode & libc::S_IFMT == libc::S_IFDIR
}

pub(super) fn is_regular(stat: &libc::stat) -> bool {
    stat.st_mode & libc::S_IFMT == libc::S_IFREG
}

pub(super) fn current_uid() -> u32 {
    // SAFETY: `geteuid` has no preconditions and cannot fail.
    unsafe { libc::geteuid() }
}

impl Stamp {
    pub(super) fn of(stat: &libc::stat) -> Self {
        Self {
            len: stat.st_size as u64,
            modified_sec: stat.st_mtime as i64,
            modified_nsec: stat.st_mtime_nsec as i64,
            inode: stat.st_ino as u64,
            device: stat.st_dev as u64,
        }
    }
}
