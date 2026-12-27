//! Inspecting a store without changing it.

use super::*;

impl CollaborationSnapshot {
    pub(crate) fn connection(&self) -> &Connection {
        &self.connection
    }

    /// Whether the stored schema has `table` (an older store may not).
    pub(crate) fn has_table(&self, table: &str) -> bool {
        self.connection
            .query_row(
                "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1",
                [table],
                |_| Ok(()),
            )
            .optional()
            .ok()
            .flatten()
            .is_some()
    }
}

/// `project`'s database for `main_root`, opened read-only after the same
/// location and permission checks as [`open_for_repository`], or `None`
/// when it does not exist yet. Nothing is created, migrated or changed.
pub fn inspect_for_repository(
    main_root: &Path,
    project: &ProjectKey,
) -> Result<Option<CollaborationSnapshot>, CollaborationStateError> {
    let (_, project_dir, exists) = locate_for_repository(main_root, project)?;
    if !exists {
        return Ok(None);
    }
    inspect_at(project_dir, project).map(Some)
}

/// Open an existing repository project's collaboration store read-only.
/// Unlike [`open_for_repository`], this never creates, configures or migrates
/// state; it is used when an operation must verify a peer binding without
/// writing to that project's database.
pub(crate) fn inspect_store_for_repository(
    main_root: &Path,
    project: &ProjectKey,
) -> Result<Option<CollaborationStore>, CollaborationStateError> {
    let (_, project_dir, exists) = locate_for_repository(main_root, project)?;
    if !exists {
        return Ok(None);
    }
    let snapshot = inspect_at(project_dir, project)?;
    Ok(Some(CollaborationStore {
        project: project.clone(),
        project_dir: snapshot.project_dir,
        connection: snapshot.connection,
        durability: snapshot.durability,
        schema_version: snapshot.schema_version,
    }))
}
