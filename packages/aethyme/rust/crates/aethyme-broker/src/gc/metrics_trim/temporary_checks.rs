//! Whether a file is the temporary that was recorded.

use super::*;

/// Whether the file at `path` was last modified at least `age` before
/// `now`. A missing file or an unreadable time is not.
pub(super) fn modified_at_least(path: &Path, age: Duration, now: std::time::SystemTime) -> bool {
    std::fs::symlink_metadata(path)
        .and_then(|metadata| metadata.modified())
        .ok()
        .and_then(|modified| now.duration_since(modified).ok())
        .is_some_and(|elapsed| elapsed >= age)
}

/// `resume`'s temporary, while the record still describes the log at `log`
/// and the temporary.
pub(super) fn recorded_temporary_if_valid(resume: &StagingResume, log: &Path) -> Option<PathBuf> {
    let temporary = resume.temporary_path(log)?;
    let log_metadata = std::fs::symlink_metadata(log).ok()?;
    let temporary_metadata = std::fs::symlink_metadata(&temporary).ok()?;
    (log_metadata.is_file()
        && resume.describes(&log_metadata)
        && temporary_metadata.is_file()
        && temporary_metadata.len() == resume.staged_bytes)
        .then_some(temporary)
}

/// The device and inode number of `metadata`, where the platform has them.
pub(super) fn file_identity(metadata: &std::fs::Metadata) -> Option<(u64, u64)> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some((metadata.dev(), metadata.ino()))
    }
    #[cfg(not(unix))]
    {
        let _ = metadata;
        None
    }
}

/// SHA-256 (hex) of the first [`RESUME_FINGERPRINT_BYTES`] of `source` and
/// of as many ending at `offset`, with `offset` itself.
pub(super) fn source_fingerprint(source: &mut File, offset: u64) -> io::Result<String> {
    let mut digest = Sha256::new();
    digest.update(offset.to_le_bytes());
    let window = offset.min(RESUME_FINGERPRINT_BYTES);
    for start in [0, offset - window] {
        source.seek(SeekFrom::Start(start))?;
        let mut bytes = Vec::with_capacity(usize::try_from(window).unwrap_or(0));
        Read::take(&mut *source, window).read_to_end(&mut bytes)?;
        if bytes.len() as u64 != window {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "the command metrics log is shorter than what was staged",
            ));
        }
        digest.update(&bytes);
    }
    Ok(format!("{:x}", digest.finalize()))
}
