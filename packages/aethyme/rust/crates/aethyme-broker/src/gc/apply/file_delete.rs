//! Deleting a reviewed file.

use super::*;

/// The outcome of one reviewed file step during apply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in super::super) enum GcFileStep {
    /// Done, or already in the reviewed end state.
    Completed { reclaimed_bytes: u64 },
    /// Retained on purpose and dropped from the journal, with the reason the
    /// apply report names. Nothing was deleted or rewritten.
    Skipped { reason: String },
    /// An I/O failure; the step stays first in the journal for a later run.
    Stopped { failure: String },
}

/// Delete a reviewed gate log only while its content still has the reviewed
/// hash. A changed file is retained and skipped, never deleted: deletion on a
/// mismatched hash would remove bytes nobody reviewed.
pub(in super::super) fn delete_reviewed_file(
    path: &Path,
    candidate: &GcFileCandidate,
) -> GcFileStep {
    let (before, after) = (candidate.bytes_before, candidate.bytes_after);
    let reclaimed_bytes = before.saturating_sub(after);
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return GcFileStep::Completed { reclaimed_bytes };
        }
        Err(error) => {
            return GcFileStep::Stopped {
                failure: format!("{}: {error}", candidate.path),
            };
        }
    };
    let observed = sha256(&bytes);
    if observed != candidate.before_sha256 {
        crate::phase_telemetry::add("gc_file_skipped_drifted", Duration::ZERO);
        return GcFileStep::Skipped {
            reason: format!(
                "content changed since the plan was reviewed (expected sha256 {}, observed {observed}); it was retained, not deleted",
                candidate.before_sha256
            ),
        };
    }
    match std::fs::remove_file(path) {
        Ok(()) => GcFileStep::Completed { reclaimed_bytes },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            GcFileStep::Completed { reclaimed_bytes }
        }
        Err(error) => GcFileStep::Stopped {
            failure: format!("{}: {error}", candidate.path),
        },
    }
}
