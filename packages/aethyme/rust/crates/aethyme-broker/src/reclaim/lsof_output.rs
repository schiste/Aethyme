//! Reading what the listing printed.

use super::*;

pub(super) fn incomplete_open_file_snapshot(reason: impl Into<String>) -> OpenFileSnapshot {
    OpenFileSnapshot::Incomplete {
        reason: reason.into(),
        observed: Vec::new(),
    }
}

pub(super) fn parse_lsof_output(
    successful_exit: bool,
    stdout: &[u8],
    stderr: &[u8],
    root: &Path,
) -> OpenFileSnapshot {
    let (observed, parse_error) = match parse_lsof_records(stdout, root) {
        Ok(open_files) => (open_files, None),
        Err((open_files, reason)) => (open_files, Some(reason)),
    };
    if !successful_exit {
        return OpenFileSnapshot::Incomplete {
            reason: "lsof exited unsuccessfully; its listing may be partial".into(),
            observed,
        };
    }
    if !stderr.is_empty() {
        return OpenFileSnapshot::Incomplete {
            reason: "lsof wrote diagnostics; completeness of its listing is unknown".into(),
            observed,
        };
    }
    match parse_error {
        None => OpenFileSnapshot::Complete(observed),
        Some(reason) => OpenFileSnapshot::Incomplete { reason, observed },
    }
}

#[cfg(unix)]
pub(super) fn path_from_lsof_bytes(bytes: &[u8]) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    Some(PathBuf::from(std::ffi::OsString::from_vec(bytes.to_vec())))
}

#[cfg(not(unix))]
pub(super) fn path_from_lsof_bytes(bytes: &[u8]) -> Option<PathBuf> {
    String::from_utf8(bytes.to_vec()).ok().map(PathBuf::from)
}
