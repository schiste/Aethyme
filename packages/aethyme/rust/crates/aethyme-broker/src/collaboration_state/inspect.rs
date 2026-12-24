//! Inspecting and opening at a location.

use super::*;

/// [`inspect_for_repository`] for a located project directory that holds a
/// database.
pub(crate) fn inspect_at(
    project_dir: PathBuf,
    project: &ProjectKey,
) -> Result<CollaborationSnapshot, CollaborationStateError> {
    if let Some(root) = project_dir.parent() {
        check_private(root)?;
    }
    check_private(&project_dir)?;
    let database = project_dir.join(STATE_DATABASE);
    let sqlite = |source| sqlite(&database, source);
    let connection = Connection::open_with_flags(
        &database,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(sqlite)?;
    connection
        .busy_timeout(std::time::Duration::from_secs(2))
        .map_err(sqlite)?;
    let meta = |key: &str| -> Result<Option<String>, CollaborationStateError> {
        connection
            .query_row("SELECT value FROM meta WHERE key = ?1", [key], |row| {
                row.get(0)
            })
            .optional()
            .map_err(|error| match error {
                rusqlite::Error::SqliteFailure(_, Some(ref message))
                    if message.contains("no such table") =>
                {
                    CollaborationStateError::NotACollaborationDatabase {
                        path: database.clone(),
                    }
                }
                other => sqlite(other),
            })
    };
    let number = |key: &str| -> Result<i64, CollaborationStateError> {
        meta(key)?
            .and_then(|value| value.parse().ok())
            .ok_or_else(|| CollaborationStateError::NotACollaborationDatabase {
                path: database.clone(),
            })
    };
    let schema_version = number("schema_version")?;
    let min_compatible_schema = number("min_compatible_schema")?;
    if min_compatible_schema > COLLABORATION_STATE_SCHEMA_VERSION {
        return Err(CollaborationStateError::SchemaTooNew {
            path: database,
            found: schema_version,
            min_compatible: min_compatible_schema,
        });
    }
    match meta("project_key")? {
        Some(owner) if owner == project.as_str() => {}
        Some(owner) => {
            return Err(CollaborationStateError::ProjectMismatch {
                path: database,
                expected: project.as_str().to_string(),
                found: owner,
            });
        }
        None => return Err(CollaborationStateError::NotACollaborationDatabase { path: database }),
    }
    let journal_mode: String = connection
        .pragma_query_value(None, "journal_mode", |row| row.get(0))
        .map_err(sqlite)?;
    let durability = assess(&project_dir, journal_mode, 2, cfg!(target_os = "macos"));
    Ok(CollaborationSnapshot {
        project_dir,
        schema_version,
        min_compatible_schema,
        needs_migration: schema_version < COLLABORATION_STATE_SCHEMA_VERSION,
        durability,
        connection,
    })
}

/// Open `project`'s state under `<host state>/collaboration`, checked
/// against every root [`forbidden_roots`] lists for `main_root`.
///
/// Like worktree placement, an implicit host state directory is withheld
/// from a repository under the system temporary directory, so a scratch
/// clone or test fixture never writes durable state into the real one.
pub fn open_for_repository(
    main_root: &Path,
    project: &ProjectKey,
) -> Result<CollaborationStore, CollaborationStateError> {
    if !crate::host_state::host_state_dir_is_explicit()
        && crate::host_state::path_is_ephemeral(main_root)
    {
        return Err(CollaborationStateError::EphemeralRepository {
            repository: main_root.to_path_buf(),
        });
    }
    CollaborationStore::open(
        &CollaborationRoot::resolve()?,
        project,
        &forbidden_roots(main_root),
    )
}
