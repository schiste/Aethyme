//! Opening the store and migrating its schema.

use super::{
    EnvironmentStore, SCHEMA, STORE_SCHEMA_VERSION, StoreError, default_store_path,
    timings_enabled_from_env,
};
use rusqlite::{Connection, OpenFlags, params};
use std::path::Path;

impl EnvironmentStore {
    /// Open writable, creating the database and its directory if needed.
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|source| StoreError::Io {
                path: parent.into(),
                source,
            })?;
            crate::host_state::protect_host_state_path(parent, true).map_err(|source| {
                StoreError::Io {
                    path: parent.into(),
                    source,
                }
            })?;
        }
        let conn = Connection::open(path)?;
        crate::host_state::protect_host_state_path(path, false).map_err(|source| {
            StoreError::Io {
                path: path.into(),
                source,
            }
        })?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        Self::check_version(&conn)?;
        conn.pragma_update(None, "journal_mode", "wal")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.execute_batch(SCHEMA)?;
        // v1 -> v2: additive column. Older binaries ignore it.
        let has_main_root = conn
            .prepare("SELECT 1 FROM pragma_table_info('environments') WHERE name = 'main_root'")?
            .exists([])?;
        if !has_main_root {
            conn.execute_batch("ALTER TABLE environments ADD COLUMN main_root TEXT")?;
        }
        conn.execute(
            "INSERT INTO meta(key, value) VALUES ('schema_version', ?1)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value
             WHERE CAST(meta.value AS INTEGER) < CAST(excluded.value AS INTEGER)",
            params![STORE_SCHEMA_VERSION.to_string()],
        )?;
        Ok(Self {
            conn,
            record_timings: timings_enabled_from_env(),
        })
    }

    pub fn open_default() -> Result<Self, StoreError> {
        Self::open(&default_store_path()?)
    }

    /// Open for reading without creating anything. `None` when no
    /// environment has ever been recorded on this host.
    pub fn open_read_only(path: &Path) -> Result<Option<Self>, StoreError> {
        match std::fs::symlink_metadata(path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(source) => {
                return Err(StoreError::Io {
                    path: path.into(),
                    source,
                });
            }
            Ok(metadata) if metadata.file_type().is_file() => {}
            Ok(_) => {
                return Err(StoreError::Io {
                    path: path.into(),
                    source: std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        "environments database path is not a regular file",
                    ),
                });
            }
        }
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        Self::check_version(&conn)?;
        let current = conn
            .prepare("SELECT 1 FROM pragma_table_info('environments') WHERE name = 'main_root'")?
            .exists([])?;
        if !current {
            // An existing store from an older binary: bring it forward once
            // (additive only), then read. A missing store is still never
            // created by a read.
            drop(conn);
            drop(Self::open(path)?);
            return Self::open_read_only(path);
        }
        Ok(Some(Self {
            conn,
            record_timings: timings_enabled_from_env(),
        }))
    }

    pub fn open_default_read_only() -> Result<Option<Self>, StoreError> {
        Self::open_read_only(&default_store_path()?)
    }
}
