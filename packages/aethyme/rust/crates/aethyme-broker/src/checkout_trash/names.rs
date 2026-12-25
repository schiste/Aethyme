//! Rows, moved checkouts and C strings.

use super::*;

/// Recorded trash entries: trash directory path, then entry name.
pub(crate) type TrashRows = BTreeMap<PathBuf, BTreeMap<String, TrashRow>>;

/// A checkout moved into the trash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TrashedCheckout {
    pub(crate) trash_dir: PathBuf,
    pub(crate) entry: String,
    pub(crate) row: TrashRow,
    /// The Git registration (worktree admin directory) is gone. When it could
    /// not be removed, `git worktree prune` drops it later: it names a path
    /// that no longer exists.
    pub(crate) registration_removed: bool,
}

impl TrashedCheckout {
    #[cfg(test)]
    pub(crate) fn path(&self) -> PathBuf {
        self.trash_dir.join(&self.entry)
    }
}

pub(crate) fn c_name(name: &str) -> std::io::Result<CString> {
    CString::new(name).map_err(|_| std::io::Error::other("a name holds a NUL byte"))
}

pub(super) fn c_path(path: &Path) -> std::io::Result<CString> {
    CString::new(path.as_os_str().as_bytes())
        .map_err(|_| std::io::Error::other("a path holds a NUL byte"))
}

pub(crate) fn checked(result: libc::c_int) -> std::io::Result<libc::c_int> {
    if result < 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(result)
    }
}
