//! Opening the coordinator, writable or read-only.

use super::*;

impl HostResourceCoordinator {
    pub fn open_default() -> Result<Self, HostResourceError> {
        Self::open(&default_host_resource_db_path()?)
    }

    pub fn open(path: &Path) -> Result<Self, HostResourceError> {
        Self::open_with_busy_timeout(path, std::time::Duration::from_secs(5))
    }

    /// Open a writable coordinator with a caller-bounded SQLite lock wait.
    /// Ordinary host-resource clients keep the five-second default above;
    /// short inline maintenance lanes can use a smaller timeout so database
    /// contention does not outlive their own deadline.
    pub(crate) fn open_with_busy_timeout(
        path: &Path,
        busy_timeout: std::time::Duration,
    ) -> Result<Self, HostResourceError> {
        // Anchor relative paths once, then pass that exact absolute path to
        // SQLite and every identity check. Resolving the relative path again
        // after open would let a process-wide cwd change bind the token to a
        // different file than the connection opened.
        let open_path = HostResourceDatabaseIdentity::absolute_path(path)?;
        if let Some(parent) = open_path.parent() {
            std::fs::create_dir_all(parent).map_err(|source| HostResourceError::Io {
                path: parent.into(),
                source,
            })?;
            crate::host_state::protect_host_state_path(parent, true).map_err(|source| {
                HostResourceError::Io {
                    path: parent.into(),
                    source,
                }
            })?;
        }
        let identity_before_open = HostResourceDatabaseIdentity::capture_if_present(&open_path)?;
        let mut conn = Connection::open(&open_path)?;
        let database_identity = HostResourceDatabaseIdentity::capture(&open_path)?;
        if identity_before_open
            .as_ref()
            .is_some_and(|identity| identity != &database_identity)
        {
            return Err(HostResourceError::InvalidRequest(
                "host resource database path changed while SQLite was opening it".into(),
            ));
        }
        crate::host_state::protect_host_state_path(&open_path, false).map_err(|source| {
            HostResourceError::Io {
                path: open_path.clone(),
                source,
            }
        })?;
        conn.busy_timeout(busy_timeout)?;
        preflight_existing_store_versions(&conn)?;
        conn.pragma_update(None, "journal_mode", "wal")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        open_schema::ensure(&mut conn)?;
        validate_schema(&conn)?;
        validate_managed_storage_schema_supported(&conn)?;
        Ok(Self {
            conn,
            path: path.into(),
            database_identity: Some(database_identity),
            last_wait: None,
        })
    }

    /// Open without touching durable state. A missing registry is represented
    /// by an initialized in-memory database, so first-use planning stays pure.
    pub fn open_read_only_default() -> Result<Self, HostResourceError> {
        Self::open_read_only(&default_host_resource_db_path()?)
    }
}
