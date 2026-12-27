//! Bounded reading of a checkout's ownership witness.

use super::*;

/// Read the two small files used as ownership witnesses without following a
/// replacement symlink or blocking on a FIFO. A witness that is not a
/// bounded regular file is a conclusive non-match; other I/O errors remain
/// unavailable so callers can preserve their retry state.
pub(super) fn read_bounded_ownership_witness(path: &Path) -> Result<Option<Vec<u8>>, GitError> {
    Ok(read_bounded_ownership_witness_with_metadata(path)?.map(|witness| witness.bytes))
}

pub(super) fn read_bounded_ownership_witness_with_metadata(
    path: &Path,
) -> Result<Option<BoundedOwnershipWitness>, GitError> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_OPEN_REPARSE_POINT: open the reparse point itself so the
        // handle metadata below can reject it without following its target.
        options.custom_flags(0x0020_0000);
    }
    let file = match options.open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        #[cfg(unix)]
        Err(error) if error.raw_os_error() == Some(libc::ELOOP) => return Ok(None),
        Err(error) => return Err(ownership_inspection_error(path, "open", error)),
    };
    let metadata = file
        .metadata()
        .map_err(|error| ownership_inspection_error(path, "inspect opened", error))?;
    if !metadata.file_type().is_file() || metadata.len() > WORKTREE_OWNERSHIP_WITNESS_MAX_BYTES {
        return Ok(None);
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.take(WORKTREE_OWNERSHIP_WITNESS_MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| ownership_inspection_error(path, "read", error))?;
    if bytes.len() as u64 > WORKTREE_OWNERSHIP_WITNESS_MAX_BYTES {
        return Ok(None);
    }
    Ok(Some(BoundedOwnershipWitness { bytes, metadata }))
}

pub(super) fn ownership_inspection_error(
    path: &Path,
    action: &str,
    error: std::io::Error,
) -> GitError {
    GitError::UntrustedOutput {
        detail: format!(
            "could not {action} worktree ownership path {}: {error}",
            path.display()
        ),
    }
}
