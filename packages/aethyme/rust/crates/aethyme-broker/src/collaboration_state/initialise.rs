//! Creating and migrating the state database.

use super::*;

/// Create the schema on first open; on later opens check that this binary
/// may read it and that it belongs to `project`. Returns the schema version.
pub(super) fn initialise(
    connection: &mut Connection,
    project: &ProjectKey,
    path: &Path,
) -> Result<i64, CollaborationStateError> {
    let sqlite = |source| sqlite(path, source);
    let has_meta: bool = connection
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'meta'",
            [],
            |_| Ok(true),
        )
        .optional()
        .map_err(sqlite)?
        .unwrap_or(false);
    if !has_meta {
        let tables: i64 = connection
            .query_row("SELECT count(*) FROM sqlite_master", [], |row| row.get(0))
            .map_err(sqlite)?;
        if tables != 0 {
            return Err(CollaborationStateError::NotACollaborationDatabase {
                path: path.to_path_buf(),
            });
        }
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sqlite)?;
        transaction
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS meta (
                     key TEXT PRIMARY KEY NOT NULL,
                     value TEXT NOT NULL
                 ) STRICT;",
            )
            .map_err(sqlite)?;
        for (key, value) in [
            // The version 1 layout; MIGRATIONS and the floor below bring it
            // up to date.
            ("schema_version", "1".to_string()),
            ("min_compatible_schema", "1".to_string()),
            ("project_key", project.as_str().to_string()),
        ] {
            transaction
                .execute(
                    "INSERT OR IGNORE INTO meta (key, value) VALUES (?1, ?2)",
                    (key, value),
                )
                .map_err(sqlite)?;
        }
        transaction.commit().map_err(sqlite)?;
    }
    let meta = |key: &str| -> Result<Option<String>, CollaborationStateError> {
        connection
            .query_row("SELECT value FROM meta WHERE key = ?1", [key], |row| {
                row.get(0)
            })
            .optional()
            .map_err(sqlite)
    };
    let number = |key: &str| -> Result<i64, CollaborationStateError> {
        meta(key)?
            .and_then(|value| value.parse().ok())
            .ok_or_else(|| CollaborationStateError::NotACollaborationDatabase {
                path: path.to_path_buf(),
            })
    };
    let found = number("schema_version")?;
    let min_compatible = number("min_compatible_schema")?;
    if min_compatible > COLLABORATION_STATE_SCHEMA_VERSION {
        return Err(CollaborationStateError::SchemaTooNew {
            path: path.to_path_buf(),
            found,
            min_compatible,
        });
    }
    let owner =
        meta("project_key")?.ok_or_else(|| CollaborationStateError::NotACollaborationDatabase {
            path: path.to_path_buf(),
        })?;
    if owner != project.as_str() {
        return Err(CollaborationStateError::ProjectMismatch {
            path: path.to_path_buf(),
            expected: project.as_str().to_string(),
            found: owner,
        });
    }
    let mut found = found;
    for &(version, sql) in MIGRATIONS {
        if version <= found {
            continue;
        }
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sqlite)?;
        // Another process may have migrated while this one waited for the lock.
        let current: i64 = transaction
            .query_row(
                "SELECT CAST(value AS INTEGER) FROM meta WHERE key = 'schema_version'",
                [],
                |row| row.get(0),
            )
            .map_err(sqlite)?;
        if current < version {
            transaction.execute_batch(sql).map_err(sqlite)?;
            transaction
                .execute(
                    "UPDATE meta SET value = ?1 WHERE key = 'schema_version'",
                    [version.to_string()],
                )
                .map_err(sqlite)?;
        }
        transaction.commit().map_err(sqlite)?;
        found = found.max(version);
    }
    // Never lowered: a store another binary raised further keeps its floor.
    connection
        .execute(
            "UPDATE meta SET value = ?1
             WHERE key = 'min_compatible_schema' AND CAST(value AS INTEGER) < ?2",
            rusqlite::params![MIN_COMPATIBLE_SCHEMA.to_string(), MIN_COMPATIBLE_SCHEMA],
        )
        .map_err(sqlite)?;
    Ok(found)
}
