//! Writing a reconstructed tree to disk.

use super::*;

#[cfg(unix)]
pub(super) fn materialize(
    store: &CollaborationStore,
    snapshot: &SourceSnapshot,
    dest: &Path,
) -> Result<(), ArchiveError> {
    materialize_with_reader(snapshot, dest, None, |digest| read_object(store, digest))
}

#[cfg(unix)]
pub(super) fn materialize_bounded(
    store: &CollaborationStore,
    snapshot: &SourceSnapshot,
    dest: &Path,
    limits: ReconstructionLimits,
) -> Result<(), ArchiveError> {
    validate_reconstruction_shape(snapshot, limits)?;
    materialize_with_reader(snapshot, dest, Some(limits.max_output_bytes), |digest| {
        let size = object_size(store, digest)?;
        if size > limits.max_file_bytes as u64 {
            return Err(reconstruction_limit(
                "file_bytes",
                size,
                limits.max_file_bytes,
            ));
        }
        read_object_bounded(store, digest, limits.max_file_bytes)
    })
}

#[cfg(not(unix))]
pub(super) fn materialize(
    _store: &CollaborationStore,
    _snapshot: &SourceSnapshot,
    _dest: &Path,
) -> Result<(), ArchiveError> {
    Err(ArchiveError::Git {
        detail: "materialization is supported on Unix only".into(),
    })
}

#[cfg(not(unix))]
pub(super) fn materialize_bounded(
    _store: &CollaborationStore,
    _snapshot: &SourceSnapshot,
    _dest: &Path,
    _limits: ReconstructionLimits,
) -> Result<(), ArchiveError> {
    Err(ArchiveError::Git {
        detail: "materialization is supported on Unix only".into(),
    })
}
