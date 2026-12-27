//! Renaming without replacing what is already there.

use super::*;

#[cfg(test)]
thread_local! {
    /// An errno the next exclusive renames of this thread fail with, as a
    /// filesystem without an exclusive rename would (`ENOTSUP`, `EINVAL`).
    /// With the names of the entries it applies to (empty: every entry).
    static RENAME_ERRNO_FOR_TEST: std::cell::RefCell<Option<(i32, Vec<String>)>> =
        const { std::cell::RefCell::new(None) };
}

/// Make this thread's exclusive renames fail with `errno` (`None` clears).
#[cfg(test)]
pub(crate) fn fail_renames_for_test(errno: Option<i32>) {
    RENAME_ERRNO_FOR_TEST.with(|cell| *cell.borrow_mut() = errno.map(|errno| (errno, Vec::new())));
}

/// Make this thread's exclusive renames of the entries named `names` fail
/// with `errno`; other entries rename normally.
#[cfg(test)]
pub(crate) fn fail_renames_of_for_test(errno: i32, names: Vec<String>) {
    RENAME_ERRNO_FOR_TEST.with(|cell| *cell.borrow_mut() = Some((errno, names)));
}

/// The exclusive rename into the trash, its failure classified. There is no
/// fallback to a plain rename: a filesystem without an exclusive rename
/// (`ENOTSUP`, `EINVAL`) keeps the entry, counted as `rename.unsupported`.
pub(super) fn exclusive_rename(
    from_dir: RawFd,
    from: &str,
    to_dir: RawFd,
    to: &str,
) -> Result<(), Refusal> {
    #[cfg(test)]
    if let Some(errno) = RENAME_ERRNO_FOR_TEST.with(|cell| {
        cell.borrow()
            .as_ref()
            .filter(|(_, names)| names.is_empty() || names.iter().any(|name| name == from))
            .map(|(errno, _)| *errno)
    }) {
        return Err(rename_refusal(&std::io::Error::from_raw_os_error(errno)));
    }
    crate::checkout_trash::rename_noreplace(from_dir, from, to_dir, to)
        .map_err(|error| rename_refusal(&error))
}

fn rename_refusal(error: &std::io::Error) -> Refusal {
    if error.raw_os_error() == Some(libc::EXDEV) {
        Refusal::CrossesDevice
    } else {
        Refusal::Failed(MoveFailure::io(MoveStep::Rename, error))
    }
}
