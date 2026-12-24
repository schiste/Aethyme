//! Read-only opening for cache garbage collection.

use super::{
    CACHE_GC_SQLITE_WAIT, ENVIRONMENTS_DB, EnvironmentStore, STORE_SCHEMA_VERSION, StoreError,
};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use std::path::Path;
use std::time::Instant;

impl EnvironmentStore {
    /// Open the environment store for cache-GC reads without applying the
    /// normal additive schema migration. The queried fields exist in schema
    /// v1 and v2; an absent database is represented by an empty in-memory
    /// reader and never created under host state.
    pub(crate) fn open_cache_gc_read_only_in(
        host_state: &Path,
        deadline: Option<Instant>,
    ) -> Result<Self, StoreError> {
        let path = host_state.join(ENVIRONMENTS_DB);
        match Self::open_cache_gc_read_only_until(&path, deadline)? {
            Some(store) => Ok(store),
            None => {
                let conn = Connection::open_in_memory()?;
                conn.execute_batch(
                    "CREATE TABLE environments (
                       env_id TEXT, phase TEXT, spec_snapshot_json TEXT
                     );",
                )?;
                Ok(Self {
                    conn,
                    record_timings: false,
                })
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn open_cache_gc_read_only(path: &Path) -> Result<Option<Self>, StoreError> {
        Self::open_cache_gc_read_only_until(path, None)
    }

    pub(super) fn open_cache_gc_read_only_until(
        path: &Path,
        deadline: Option<Instant>,
    ) -> Result<Option<Self>, StoreError> {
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
        let wait = deadline.map_or(CACHE_GC_SQLITE_WAIT, |deadline| {
            deadline
                .saturating_duration_since(Instant::now())
                .min(CACHE_GC_SQLITE_WAIT)
        });
        conn.busy_timeout(wait)?;
        if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            return Err(StoreError::CacheGcDeadline);
        }
        Self::check_version(&conn)?;
        if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            return Err(StoreError::CacheGcDeadline);
        }
        let version: Option<String> = conn
            .query_row(
                "SELECT value FROM meta WHERE key = ?1",
                params!["schema_version"],
                |row| row.get(0),
            )
            .optional()?;
        let version = version
            .ok_or_else(|| {
                StoreError::Corrupt("environment store schema version is missing".into())
            })?
            .parse::<i64>()
            .map_err(|_| {
                StoreError::Corrupt("environment store schema version is invalid".into())
            })?;
        if !(1..=STORE_SCHEMA_VERSION).contains(&version) {
            return Err(StoreError::Corrupt(format!(
                "unsupported environment store schema version {version}"
            )));
        }
        // Preparing the query also verifies the exact legacy-compatible
        // columns before any cache candidates can be authorized.
        conn.prepare("SELECT env_id, phase, spec_snapshot_json FROM environments LIMIT 0")?;
        if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            return Err(StoreError::CacheGcDeadline);
        }
        Ok(Some(Self {
            conn,
            record_timings: false,
        }))
    }
}
