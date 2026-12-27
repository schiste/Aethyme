//! Turning domain errors into CLI failures.

use super::*;

pub(super) fn sqlite(error: rusqlite::Error) -> Failure {
    Failure::domain("sqlite", error.to_string())
}

pub(super) fn io(error: std::io::Error) -> Failure {
    Failure::domain("io", error.to_string())
}

pub(in super::super) fn observe(root: &Path) -> Result<CollaborationSnapshot, Failure> {
    let enabled = require_enabled(root)?;
    inspect_for_repository(root, &enabled.project)
        .map_err(|e| Failure::domain(e.code(), e.to_string()))?
        .ok_or_else(|| {
            Failure::refused(
                "not_initialized",
                "no Local state exists",
                next_action_for("not_initialized").unwrap_or_default(),
            )
        })
}

pub(super) fn require_table(snapshot: &CollaborationSnapshot, table: &str) -> Result<(), Failure> {
    if !snapshot.has_table(table) {
        return Err(Failure::refused(
            "migration_required",
            "this read-only view predates the requested Local package",
            "open existing state with an explicitly requested mutation, then inspect again",
        ));
    }
    Ok(())
}
