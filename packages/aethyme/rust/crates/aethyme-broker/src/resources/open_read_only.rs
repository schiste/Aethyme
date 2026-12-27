//! Opening read-only, and reading one lease state.

use super::*;

impl HostResourceCoordinator {
    pub fn open_read_only(path: &Path) -> Result<Self, HostResourceError> {
        let open_path = HostResourceDatabaseIdentity::absolute_path(path)?;
        if !open_path.exists() {
            let conn = Connection::open_in_memory()?;
            conn.execute_batch(SCHEMA)?;
            return Ok(Self {
                conn,
                path: path.into(),
                database_identity: None,
                last_wait: None,
            });
        }
        let identity_before_open = HostResourceDatabaseIdentity::capture_if_present(&open_path)?
            .ok_or_else(|| {
                HostResourceError::InvalidRequest(
                    "host resource database disappeared before read-only open".into(),
                )
            })?;
        let conn = Connection::open_with_flags(&open_path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let database_identity = HostResourceDatabaseIdentity::capture(&open_path)?;
        if identity_before_open != database_identity {
            return Err(HostResourceError::InvalidRequest(
                "host resource database path changed while SQLite was opening it".into(),
            ));
        }
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        validate_schema(&conn)?;
        Ok(Self {
            conn,
            path: path.into(),
            database_identity: Some(database_identity),
            last_wait: None,
        })
    }

    pub fn db_path(&self) -> &Path {
        &self.path
    }

    /// The state and generation of one lease, and whether its recorded
    /// holder process is provably gone (`false` when no holder pid was
    /// recorded or the pid answers), read without touching any other state;
    /// `None` when no lease has that id.
    pub(crate) fn lease_state(
        &self,
        lease_id: &str,
    ) -> Result<Option<(HostLeaseState, u64, bool)>, HostResourceError> {
        let row = self
            .conn
            .query_row(
                "SELECT state, generation, holder_pid FROM resource_leases WHERE lease_id = ?1",
                [lease_id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, Option<i64>>(2)?,
                    ))
                },
            )
            .optional()?;
        match row {
            Some((state, generation, holder_pid)) => Ok(Some((
                HostLeaseState::parse(&state)?,
                generation as u64,
                holder_pid.is_some_and(holder_process_is_gone),
            ))),
            None => Ok(None),
        }
    }
}
