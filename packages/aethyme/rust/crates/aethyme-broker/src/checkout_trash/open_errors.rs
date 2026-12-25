//! Why a trash could not be opened.

use super::*;

/// Why a failed system call failed, as a counter-safe cause name: the
/// process ran out of descriptors, the volume is full or read-only, the
/// filesystem does not support the call, permission was denied, and so on.
/// Never a path or an id, so it can name a metric key.
pub(crate) fn errno_cause(error: &std::io::Error) -> &'static str {
    let Some(errno) = error.raw_os_error() else {
        return if error.kind() == std::io::ErrorKind::Unsupported {
            "unsupported"
        } else {
            "unknown"
        };
    };
    // Comparisons, not a `match`: several of these share a value on one
    // platform (`ENOTSUP` and `EOPNOTSUPP` on Linux) and differ on another.
    if errno == libc::EMFILE || errno == libc::ENFILE {
        "too_many_open_files"
    } else if errno == libc::ENOSPC || errno == libc::EDQUOT {
        "no_space"
    } else if errno == libc::ENOTSUP
        || errno == libc::EOPNOTSUPP
        || errno == libc::ENOSYS
        || errno == libc::EINVAL
    {
        "unsupported"
    } else if errno == libc::EACCES || errno == libc::EPERM {
        "denied"
    } else if errno == libc::EROFS {
        "read_only"
    } else if errno == libc::ENOENT {
        "not_found"
    } else if errno == libc::EEXIST || errno == libc::ENOTEMPTY {
        "exists"
    } else if errno == libc::EBUSY {
        "busy"
    } else if errno == libc::EIO {
        "io"
    } else if errno == libc::EXDEV {
        "crosses_device"
    } else if errno == libc::ENOTDIR || errno == libc::ELOOP {
        "not_a_directory"
    } else if errno == libc::EINTR {
        "interrupted"
    } else {
        "other"
    }
}

/// Why [`open_trash_classified`] refused: the message, and its cause as a
/// counter-safe name ([`errno_cause`], or `not_private` / `foreign_marker`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TrashOpenError {
    pub(crate) message: String,
    pub(crate) cause: &'static str,
}

impl TrashOpenError {
    pub(super) fn io(context: &str, error: &std::io::Error) -> Self {
        Self {
            message: format!("{context}: {error}"),
            cause: errno_cause(error),
        }
    }
}
