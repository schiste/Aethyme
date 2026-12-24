//! Writing and removing journals.

use super::*;

pub(super) fn outcomes_conflict(observed: OperationStatus, recorded: OperationStatus) -> bool {
    matches!(
        (outcome_class(observed), outcome_class(recorded)),
        (Some(left), Some(right)) if left != right
    )
}

/// Atomic, durable publication: a synced temporary in the same directory,
/// renamed over the target, then the directory synced so the entry survives
/// a crash.
pub(super) fn write_durably(path: &Path, bytes: &[u8]) -> io::Result<()> {
    crate::atomic_file::with_synced_temporary(path, bytes, |temporary| {
        std::fs::rename(temporary, path)
    })?;
    #[cfg(unix)]
    if let Some(parent) = path.parent() {
        std::fs::File::open(parent)?.sync_all()?;
    }
    Ok(())
}

pub(super) fn write_journal(path: &Path, journal: &OutcomeJournal) -> io::Result<()> {
    write_durably(
        path,
        &serde_json::to_vec_pretty(journal).map_err(io::Error::other)?,
    )
}

pub(super) fn remove_journal(path: &Path) {
    match std::fs::remove_file(path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => eprintln!(
            "warning: aethyme could not remove the recorded outcome journal {}: {error}",
            path.display()
        ),
    }
}
