//! Whether a recorded temporary still describes the log.

use super::*;

impl StagingResume {
    /// Whether `log` is the file staged (by device and inode) and still
    /// holds the staged bytes.
    pub(super) fn describes(&self, log: &std::fs::Metadata) -> bool {
        file_identity(log) == Some((self.device, self.inode)) && log.len() >= self.source_offset
    }
}

/// The recorded resumable temporary of the log at `log`, while the record
/// still describes the log and the temporary and is younger than
/// [`RESUME_SPARE_MAX_AGE_MS`]; a trim's stale-temporary sweep spares it.
/// An older record is cleared (only if unchanged since it was read) and its
/// temporary removed.
pub(in super::super) fn resumable_temporary(
    store: &crate::BrokerStore,
    log: &Path,
) -> Option<PathBuf> {
    let recorded = store.meta_get(UNATTENDED_TRIM_RESUME_KEY).ok()??;
    let resume = StagingResume::parse(&recorded)?;
    if expire_resume_if_old(&resume, log, crate::clock::epoch_ms()) {
        crate::warn_unrecorded(
            "clear an expired command metrics trim resume record",
            store
                .meta_compare_and_set(UNATTENDED_TRIM_RESUME_KEY, Some(&recorded), "")
                .map(drop),
        );
        return None;
    }
    recorded_temporary_if_valid(&resume, log)
}

/// Whether `left` and `right` are the same file (not the same version).
/// Without inode numbers nothing proves it, so staging is never published.
pub(super) fn same_file(left: &std::fs::Metadata, right: &std::fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        left.dev() == right.dev() && left.ino() == right.ino()
    }
    #[cfg(not(unix))]
    {
        let _ = (left, right);
        false
    }
}
