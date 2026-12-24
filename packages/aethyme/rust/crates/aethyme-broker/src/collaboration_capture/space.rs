//! Estimating a capture and checking free space.

use super::*;

/// Bytes a capture of `request` may write: every blob of both trees, before
/// deduplication, plus overhead. Runs Git exactly as the archive does (no
/// lazy fetch, no prompts, no caller-supplied repository variables), after
/// refusing a partial clone, so estimating cannot fetch or read another
/// repository. A tree Git cannot list is an error, never a small estimate.
pub(super) fn estimate_bytes(request: &CaptureRequest) -> Result<u64, ArchiveError> {
    refuse_partial_clone(&request.repository)?;
    let mut total = RESERVATION_OVERHEAD_BYTES;
    for commit in [&request.base, &request.result] {
        let output = archive_git(&request.repository)
            .args(["ls-tree", "-r", "-l", "-z", "--full-tree", commit.as_str()])
            .stdin(std::process::Stdio::null())
            .output()
            .map_err(|error| ArchiveError::Git {
                detail: format!("could not run git ls-tree: {error}"),
            })?;
        if !output.status.success() {
            return Err(ArchiveError::SourceUnavailable {
                oid: commit.as_str().to_string(),
                detail: format!(
                    "git ls-tree could not list the tree: {}",
                    String::from_utf8_lossy(&output.stderr).trim()
                ),
            });
        }
        for record in output.stdout.split(|b| *b == 0) {
            // "<mode> <type> <oid> <size>\t<path>"
            let header = record.split(|b| *b == b'\t').next().unwrap_or_default();
            if let Some(size) = String::from_utf8_lossy(header)
                .split_whitespace()
                .nth(3)
                .and_then(|size| size.parse::<u64>().ok())
            {
                total = total.saturating_add(size);
            }
        }
    }
    Ok(total)
}

pub(super) fn free_bytes(path: &Path) -> Result<u64, CaptureError> {
    use std::os::unix::ffi::OsStrExt;

    let io = |source| CaptureError::Io {
        path: path.to_path_buf(),
        source,
    };
    let c_path = std::ffi::CString::new(path.as_os_str().as_bytes())
        .map_err(|_| io(std::io::Error::from(std::io::ErrorKind::InvalidInput)))?;
    // SAFETY: statvfs is a plain struct of integers, for which all-zero is
    // valid; the call only writes into it.
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `c_path` is NUL-terminated and `stat` is writable.
    if unsafe { libc::statvfs(c_path.as_ptr(), &mut stat) } != 0 {
        return Err(io(std::io::Error::last_os_error()));
    }
    #[allow(clippy::unnecessary_cast)]
    Ok((stat.f_bavail as u64).saturating_mul(stat.f_frsize as u64))
}

/// What [`begin`] found or recorded.
pub(super) enum Begun {
    Row(OperationRow),
    /// The preflight found the source incomplete; nothing was reserved.
    Incomplete(CaptureOutcome),
}

/// Record a pre-intent failure on an existing row (a retry), or nothing for
/// a new operation, and classify it like a copy failure.
pub(super) fn preflight_failure(
    store: &mut CollaborationStore,
    request: &CaptureRequest,
    existing: bool,
    error: ArchiveError,
) -> Result<Begun, CaptureError> {
    let (state, outcome) = if error.is_incomplete() {
        ("incomplete", Ok(()))
    } else if is_refusal(&error) {
        (
            "refused",
            Err(CaptureError::Refused {
                operation_id: request.operation_id.as_str().to_string(),
                code: error.code().to_string(),
                detail: bounded(&error.to_string()),
            }),
        )
    } else {
        (
            "failed",
            Err(archive_failure(&request.operation_id, &error)),
        )
    };
    if existing {
        set_state(
            store,
            &request.operation_id,
            state,
            Some((error.code(), &error.to_string())),
        )?;
    }
    outcome.map(|()| {
        Begun::Incomplete(CaptureOutcome::Incomplete {
            operation_id: request.operation_id.clone(),
            code: error.code().to_string(),
            detail: bounded(&error.to_string()),
        })
    })
}
