//! Open a database by path.

use super::*;

impl BrokerStore {
    pub(super) fn open_current_repository_path(
        repo_root: &Path,
        path: &Path,
    ) -> Result<Option<Self>, BrokerError> {
        let repository_root = canonical_main_root(repo_root)?;
        let path = path.to_path_buf();
        if !path.is_file() {
            return Ok(None);
        }
        // Validate the read-only repository identity before graph-fence
        // enrollment or SQLite opens the database. A malformed/incomplete
        // UUID publication prefix must not leave repository or DB side effects
        // when this observational open refuses.
        let binding_scope = super::super::repository_identity::RepositoryBindingScope::capture(
            &repository_root,
            &path,
        )?;
        enroll_repository_graph_fence(&repository_root)?;
        // No `SQLITE_OPEN_CREATE`: an absent database stays absent even if it
        // is deleted between the check above and this open.
        let mut conn = Connection::open_with_flags(
            &path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        crate::db_busy::configure_writer(&mut conn, &path)?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        if schema::current_version(&conn)? != crate::SCHEMA_VERSION {
            return Ok(None);
        }
        Ok(Some(Self {
            conn,
            binding_scope: Some(binding_scope),
            path,
            _snapshot_dir: None,
        }))
    }

    /// Open (creating and migrating if needed) a broker database at an
    /// explicit path. Parent directories are created.
    ///
    /// The very first open of a database is contended in a way steady-state
    /// opens are not: the delete→WAL journal-mode switch takes an exclusive
    /// lock that `busy_timeout` does not reliably cover, so simultaneous
    /// fresh openers can see SQLITE_BUSY — and on macOS the mid-switch
    /// shm/wal transition can surface as SQLITE_IOERR. Both are transient
    /// and resolve as soon as one opener wins, so retry with backoff
    /// instead of failing the losing agents.
    pub fn open(db_path: &Path) -> Result<Self, BrokerError> {
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent).map_err(|source| BrokerError::Io {
                path: parent.to_path_buf(),
                source,
            })?;
        }
        let mut attempt: u64 = 0;
        loop {
            match Self::open_once(db_path) {
                Ok(store) => return Ok(store),
                Err(err) if attempt < OPEN_RETRIES && is_transient_open_error(&err) => {
                    attempt += 1;
                    std::thread::sleep(std::time::Duration::from_millis(25 * attempt));
                }
                Err(err) => return Err(err),
            }
        }
    }

    pub(in super::super) fn open_once(db_path: &Path) -> Result<Self, BrokerError> {
        let mut conn = Connection::open(db_path)?;
        crate::db_busy::configure_writer(&mut conn, db_path)?;
        // WAL: readers never block the writer and vice versa. NORMAL sync
        // is durable-enough for operational state (a crash may lose the
        // last transaction, never corrupt).
        conn.pragma_update(None, "journal_mode", "wal")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        schema::migrate(&conn)?;
        Ok(Self {
            conn,
            path: db_path.to_path_buf(),
            _snapshot_dir: None,
            binding_scope: None,
        })
    }
}
