use super::*;

/// Session ids bound into one [`BrokerStore::session_statuses`] query: well
/// under SQLite's smallest host-parameter limit (999).
const SESSION_STATUS_CHUNK: usize = 500;

/// One live session's own live lease paths (none unless the session is live).
pub(super) const SESSION_OWN_LIVE_LEASE_PATHS_SQL: &str = "SELECT DISTINCT mine.path
     FROM leases mine JOIN sessions own_session ON own_session.id = mine.session_id
     WHERE mine.session_id = ?1 AND mine.released_at IS NULL
       AND (mine.expires_at IS NULL OR mine.expires_at > ?2)
       AND own_session.status IN ('active', 'idle', 'stale')
     ORDER BY mine.path";

/// Other live sessions' live leases on exactly one path, through the
/// live-lease path index.
const PEER_LIVE_LEASES_AT_PATH_SQL: &str = "SELECT peer.session_id, peer.path
     FROM leases peer JOIN sessions peer_session ON peer_session.id = peer.session_id
     WHERE peer.released_at IS NULL AND peer.path = ?1
       AND peer.session_id <> ?2
       AND (peer.expires_at IS NULL OR peer.expires_at > ?3)
       AND peer_session.status IN ('active', 'idle', 'stale')";

/// Other live sessions' live leases whose path sorts in `[?1, ?2)`, through
/// the live-lease path index.
const PEER_LIVE_LEASES_IN_PATH_RANGE_SQL: &str = "SELECT peer.session_id, peer.path
     FROM leases peer JOIN sessions peer_session ON peer_session.id = peer.session_id
     WHERE peer.released_at IS NULL AND peer.path >= ?1 AND peer.path < ?2
       AND peer.session_id <> ?3
       AND (peer.expires_at IS NULL OR peer.expires_at > ?4)
       AND peer_session.status IN ('active', 'idle', 'stale')";

/// One session's checkout path and liveness (see
/// [`BrokerStore::session_checkout_rows`]).
#[derive(Debug, Clone)]
pub(crate) struct SessionCheckoutRow {
    pub(crate) worktree_path: String,
    pub(crate) status: SessionStatus,
    pub(crate) cleanup_state: SessionCleanupState,
    pub(crate) last_activity_at: i64,
    /// The device (and, where captured, stable volume UUID) the spawn witness
    /// saw the checkout on; `None` for a session with no readable witness.
    pub(crate) recorded_device: Option<u64>,
    pub(crate) recorded_volume_uuid: Option<[u8; 16]>,
}

fn replace_implicit_leases_in_tx(
    tx: &Transaction<'_>,
    session_id: i64,
    paths: &[String],
    now: i64,
) -> Result<(), BrokerError> {
    let existing: Vec<(i64, String, Option<i64>)> = {
        let mut stmt = tx.prepare(
            "SELECT id, path, released_at FROM leases
                 WHERE session_id = ?1 AND kind = 'implicit'
                 ORDER BY id",
        )?;
        stmt.query_map([session_id], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })?
        .collect::<Result<_, _>>()?
    };
    let desired: std::collections::BTreeSet<&str> = paths.iter().map(String::as_str).collect();
    let retained: std::collections::BTreeSet<String> = existing
        .iter()
        .filter(|(_, path, released_at)| released_at.is_none() && desired.contains(path.as_str()))
        .map(|(_, path, _)| path.clone())
        .collect();
    for (lease_id, path, released_at) in existing {
        if retained.contains(&path) {
            continue;
        }
        if released_at.is_none() {
            record_lease_releases_in_tx(
                tx,
                session_id,
                Some(&path),
                Some("implicit"),
                now,
                "implicit_lease_replaced",
                true,
            )?;
        }
        tx.execute("DELETE FROM leases WHERE id = ?1", [lease_id])?;
    }
    {
        let mut inserted = std::collections::BTreeSet::new();
        let mut stmt = tx.prepare(
            "INSERT INTO leases (session_id, path, kind, created_at)
                 VALUES (?1, ?2, 'implicit', ?3)",
        )?;
        for path in paths {
            if retained.contains(path) || !inserted.insert(path.as_str()) {
                continue;
            }
            stmt.execute(params![session_id, path, now])?;
        }
    }
    Ok(())
}

fn write_session_base_observation(
    tx: &Transaction<'_>,
    session_id: i64,
    value: &crate::broker::SessionBaseObservation,
) -> Result<(), BrokerError> {
    let value = serde_json::to_string(value)
        .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))?;
    tx.execute(
        "INSERT INTO meta (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![
            crate::broker::SessionBaseObservation::meta_key(session_id),
            value
        ],
    )?;
    Ok(())
}

fn delete_session_base_observation(
    tx: &Transaction<'_>,
    session_id: i64,
) -> Result<(), BrokerError> {
    tx.execute(
        "DELETE FROM meta WHERE key = ?1",
        [crate::broker::SessionBaseObservation::meta_key(session_id)],
    )?;
    Ok(())
}

/// Capability proving that a database belongs to the private fresh-stage
/// bootstrap path. Only this module can construct it, after it has established
/// exclusive stage ownership and before publishing the final database name.
pub(super) struct FreshDatabaseStagePermit {
    _private: (),
}

#[cfg(unix)]
pub(super) fn fresh_database_stage_permit() -> FreshDatabaseStagePermit {
    FreshDatabaseStagePermit { _private: () }
}

#[cfg(test)]
pub(super) fn test_fresh_database_stage_permit() -> FreshDatabaseStagePermit {
    FreshDatabaseStagePermit { _private: () }
}

fn canonical_main_root(repo_root: &Path) -> Result<PathBuf, BrokerError> {
    let repo = crate::git::GitRepo::discover(repo_root).map_err(|error| {
        BrokerError::InvalidRepositoryWorktreeBinding(format!(
            "could not resolve repository root: {error}"
        ))
    })?;
    let main_root = repo.main_root().map_err(|error| {
        BrokerError::InvalidRepositoryWorktreeBinding(format!(
            "could not resolve main repository root: {error}"
        ))
    })?;
    std::fs::canonicalize(&main_root).map_err(|source| BrokerError::Io {
        path: main_root,
        source,
    })
}

fn session_abandonment_snapshot_matches(expected: &Session, current: &Session) -> bool {
    expected.id == current.id
        && expected.cleanup_state == crate::SessionCleanupState::Open
        && current.cleanup_state == crate::SessionCleanupState::Open
        && expected.status == current.status
        && expected.created_at == current.created_at
        && expected.updated_at == current.updated_at
        && expected.last_activity_at == current.last_activity_at
        && expected.pid == current.pid
        && expected.worktree_path == current.worktree_path
}

impl BrokerStore {
    /// Whether this store cannot write: a read-only snapshot (opened
    /// read-only or `query_only`). An unreadable answer counts as read-only,
    /// so a caller skips its write rather than attempt it.
    pub(crate) fn is_read_only(&self) -> bool {
        !matches!(
            self.conn
                .query_row("PRAGMA query_only", [], |row| row.get::<_, i64>(0)),
            Ok(0)
        ) || self
            .conn
            .is_readonly(rusqlite::DatabaseName::Main)
            .unwrap_or(true)
    }

    /// A controller may outlive a compatible open and then wait behind an
    /// upgrade. Re-read compatibility before changing checkout ownership.
    pub(crate) fn require_live_schema_compatible(&self) -> Result<(), BrokerError> {
        schema::require_live_schema_compatible(&self.conn)
    }

    /// Open (creating and migrating if needed) the broker database for a
    /// repository root: `<repo>/.aethyme/broker.db`, or wherever
    /// [`crate::BROKER_DB_ENV`] points.
    pub fn open_in_repo(repo_root: &Path) -> Result<Self, BrokerError> {
        let repository_root = {
            let _span = crate::phase_telemetry::span("store_resolve_root");
            canonical_main_root(repo_root)?
        };
        let path = crate::broker_db_path(&repository_root)?;
        Self::open_resolved_repository(repository_root, &path)
    }

    #[cfg(test)]
    fn open_repository_path(repo_root: &Path, path: &Path) -> Result<Self, BrokerError> {
        Self::open_resolved_repository(canonical_main_root(repo_root)?, path)
    }

    fn open_resolved_repository(
        repository_root: PathBuf,
        path: &Path,
    ) -> Result<Self, BrokerError> {
        // Complete the strict, read-only marker and repository-scope checks
        // before graph-fence enrollment can write any repository metadata.
        // An ordinary open must refuse an interrupted marker publication
        // without changing the checkout on its way to that refusal.
        let binding_scope = {
            let _span = crate::phase_telemetry::span("store_identity_capture");
            super::repository_identity::RepositoryBindingScope::capture(&repository_root, path)?
        };
        {
            let _span = crate::phase_telemetry::span("store_graph_fence");
            enroll_repository_graph_fence(&repository_root)?;
        }
        let mut store = {
            let _span = crate::phase_telemetry::span("store_verified_open");
            super::fresh_database::open_in_repo(&repository_root, path)?
        };
        let _span = crate::phase_telemetry::span("store_binding_and_event_flush");
        if store.binding_scope.is_none() {
            store.binding_scope = Some(binding_scope);
        }
        store.ensure_repository_binding_scope()?;
        if let Err(error) = store.flush_broker_event_sink(&repository_root) {
            crate::warn_unrecorded(
                "retry pending broker event JSONL mirror",
                Err::<(), _>(error),
            );
        }
        Ok(store)
    }

    /// Open only an existing schema-54 database for explicit worktree-root
    /// recovery. This path can inspect a fully validated UUID publication
    /// prefix but never settles it; ordinary and snapshot opens retain their
    /// strict marker refusal.
    pub(crate) fn open_for_explicit_root_recovery(repo_root: &Path) -> Result<Self, BrokerError> {
        let repository_root = canonical_main_root(repo_root)?;
        let path = crate::broker_db_path(&repository_root)?;
        let mut store =
            super::fresh_database::open_existing_for_explicit_recovery(&repository_root, &path)?;
        store.ensure_repository_binding_scope()?;
        Ok(store)
    }

    /// Open the current broker schema without creating, migrating, or
    /// reconciling any persisted state. Compatibility diagnostics use this
    /// path so an observational command cannot become the write that upgrades
    /// storage or refreshes a session.
    pub fn open_snapshot_in_repo(repo_root: &Path) -> Result<Self, BrokerError> {
        let repository_root = canonical_main_root(repo_root)?;
        let path = crate::broker_db_path(&repository_root)?;
        let mut store = Self::open_snapshot_at(&path)?;
        store.binding_scope = Some(super::repository_identity::RepositoryBindingScope::capture(
            &repository_root,
            &path,
        )?);
        Ok(store)
    }

    /// Open a read-only snapshot for one exact repository database path.
    /// Storage inventory uses this instead of the ambient broker DB override,
    /// then requires the selected binding row to carry the full captured owner
    /// identity before it can authorize root cleanup.
    pub(crate) fn open_snapshot_at_in_repo(
        repo_root: &Path,
        database_path: &Path,
    ) -> Result<Self, BrokerError> {
        let repository_root = canonical_main_root(repo_root)?;
        let scope = super::repository_identity::RepositoryBindingScope::capture(
            &repository_root,
            database_path,
        )?;
        let mut store = Self::open_snapshot_at(database_path)?;
        store.binding_scope = Some(scope.clone());
        let binding = store.repository_worktree_binding()?;
        if binding.repository_root.as_deref() != Some(scope.repository_root.as_path())
            || binding.git_common_dir.as_deref() != Some(scope.git_common_dir.as_path())
            || binding.repository_key.as_deref() != Some(scope.repository_key.as_str())
            || binding.broker_db_path.as_deref() != Some(scope.broker_db_path.as_path())
            || binding.repository_uuid != scope.repository_uuid
        {
            return Err(BrokerError::InvalidRepositoryWorktreeBinding(
                "owner snapshot binding does not match the selected repository identity".into(),
            ));
        }
        Ok(store)
    }

    /// Open an exact broker database path read-only, without applying the
    /// process-wide repository-database override. Host storage inventory uses
    /// this when joining several repositories' ledgers: one test or embedding
    /// override must not make every owner appear to share the same database.
    pub fn open_snapshot_at(path: &Path) -> Result<Self, BrokerError> {
        let path = path.to_path_buf();
        if !path.is_file() {
            let conn = Connection::open_in_memory()?;
            schema::migrate(&conn)?;
            conn.pragma_update(None, "query_only", true)?;
            return Ok(Self {
                conn,
                path,
                _snapshot_dir: None,
                binding_scope: None,
            });
        }
        let conn = Connection::open_with_flags(
            &path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        crate::db_busy::install_handler(&conn, &path)?;
        let found = schema::current_version(&conn)?;
        if found > crate::SCHEMA_VERSION && schema::newer_schema_is_compatible(&conn, found)? {
            conn.pragma_update(None, "query_only", true)?;
            return Ok(Self {
                conn,
                path,
                _snapshot_dir: None,
                binding_scope: None,
            });
        }
        if found > crate::SCHEMA_VERSION {
            return Err(BrokerError::SchemaTooNew {
                found,
                supported: crate::SCHEMA_VERSION,
            });
        }
        if found < crate::BROKER_STORAGE_MINIMUM_SCHEMA {
            return Err(BrokerError::SnapshotSchemaMismatch {
                found,
                minimum: crate::BROKER_STORAGE_MINIMUM_SCHEMA,
                maximum: crate::SCHEMA_VERSION,
            });
        }
        if found == crate::SCHEMA_VERSION {
            conn.pragma_update(None, "query_only", true)?;
            return Ok(Self {
                conn,
                path,
                _snapshot_dir: None,
                binding_scope: None,
            });
        }

        // SQLite's VACUUM INTO reads a transactionally consistent image,
        // including WAL contents, into a separate file without altering the
        // source. Migrations then run only on that disposable copy.
        let snapshot_dir = tempfile::tempdir().map_err(|source| BrokerError::Io {
            path: std::env::temp_dir(),
            source,
        })?;
        let snapshot_path = snapshot_dir.path().join("broker-snapshot.db");
        conn.execute("VACUUM INTO ?1", [snapshot_path.to_string_lossy().as_ref()])?;
        drop(conn);
        let snapshot = Connection::open(&snapshot_path)?;
        crate::db_busy::install_handler(&snapshot, &path)?;
        schema::migrate(&snapshot)?;
        snapshot.pragma_update(None, "query_only", true)?;
        Ok(Self {
            conn: snapshot,
            path,
            _snapshot_dir: Some(snapshot_dir),
            binding_scope: None,
        })
    }

    /// Open the repository database only when its persisted schema is already
    /// current. Unlike [`Self::open_snapshot_in_repo`], this path never creates
    /// an in-memory database or a migrated temporary copy. Readiness uses it to
    /// keep the absence and age of broker state observable facts.
    pub(crate) fn open_current_read_only_in_repo(repo_root: &Path) -> Result<Self, BrokerError> {
        let repository_root = canonical_main_root(repo_root)?;
        let path = crate::broker_db_path(&repository_root)?;
        Self::open_current_read_only(path, |path| {
            super::repository_identity::RepositoryBindingScope::capture(&repository_root, path)
        })
    }

    /// For the hook's advisory path only. The caller supplies a conventional
    /// main checkout and Git common directory proven by the linked checkout's
    /// bidirectional registration. An unbound or different database falls
    /// back to ordinary Git discovery.
    pub(crate) fn open_hook_snapshot(main_root: &Path, common: &Path) -> Result<Self, BrokerError> {
        let path = crate::broker_db_path(main_root)?;
        let scope = super::repository_identity::RepositoryBindingScope::from_resolved(
            main_root.to_path_buf(),
            common.to_path_buf(),
            &path,
            false,
        )?;
        let store = Self::open_current_read_only(path, |_| Ok(scope.clone()))?;
        let binding = store.repository_worktree_binding()?;
        if binding.repository_root.as_deref() != Some(main_root)
            || binding.git_common_dir.as_deref() != Some(common)
            || binding.broker_db_path.as_deref() != Some(scope.broker_db_path.as_path())
            || binding.repository_key.as_deref() != Some(scope.repository_key.as_str())
            || scope.repository_uuid.is_none()
            || binding.repository_uuid != scope.repository_uuid
        {
            return Err(BrokerError::InvalidRepositoryWorktreeBinding(
                "hook snapshot does not match a bound repository".into(),
            ));
        }
        Ok(store)
    }

    fn open_current_read_only(
        path: PathBuf,
        scope: impl FnOnce(
            &Path,
        )
            -> Result<super::repository_identity::RepositoryBindingScope, BrokerError>,
    ) -> Result<Self, BrokerError> {
        let conn = Connection::open_with_flags(
            &path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        crate::db_busy::install_handler(&conn, &path)?;
        let found = schema::current_version(&conn)?;
        if found != crate::SCHEMA_VERSION {
            return Err(BrokerError::SnapshotSchemaMismatch {
                found,
                minimum: crate::SCHEMA_VERSION,
                maximum: crate::SCHEMA_VERSION,
            });
        }
        conn.pragma_update(None, "query_only", true)?;
        Ok(Self {
            conn,
            binding_scope: Some(scope(&path)?),
            path,
            _snapshot_dir: None,
        })
    }

    /// Open a repository's broker database for a best-effort write, or decline.
    ///
    /// `Ok(None)` means there is nothing this binary may safely write to: no
    /// database exists yet, or the one that does is at a different schema
    /// version. Neither is an error. The caller is telemetry, and telemetry
    /// must never be the write that brings a repository's broker state into
    /// existence or moves it forward.
    ///
    /// #163: a test binary's working directory is its crate directory inside a
    /// real checkout, so the post-command metric hook resolved the developer's
    /// live database through `main_root()` and called `migrate` on it. On a
    /// branch that added a migration, `cargo test --workspace` moved the shared
    /// database ahead of every installed binary on the machine -- silently, and
    /// before the branch merged. Declining is the fix rather than redirecting,
    /// because the redirect ([`crate::BROKER_DB_ENV`]) only helps a harness that
    /// remembers to set it, and the developer in the bug report had not.
    pub fn open_current_in_repo(repo_root: &Path) -> Result<Option<Self>, BrokerError> {
        let repository_root = canonical_main_root(repo_root)?;
        let path = crate::broker_db_path(&repository_root)?;
        Self::open_current_repository_path(&repository_root, &path)
    }

    fn open_current_repository_path(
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
        let binding_scope =
            super::repository_identity::RepositoryBindingScope::capture(&repository_root, &path)?;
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

    pub(super) fn open_once(db_path: &Path) -> Result<Self, BrokerError> {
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

    pub fn db_path(&self) -> &Path {
        &self.path
    }

    /// SQLite integrity check ("ok" when the database is healthy).
    pub fn integrity_check(&self) -> Result<String, BrokerError> {
        Ok(self
            .conn
            .query_row("PRAGMA integrity_check", [], |row| row.get(0))?)
    }

    // ── sessions ──────────────────────────────────────────────────────

    /// Register a session (adopt an existing worktree, or record a spawn).
    /// Also emits a `session.registered` event in the same transaction.
    pub fn register_session(&mut self, new: &NewSession) -> Result<Session, BrokerError> {
        self.register_session_with_leases(new, &[])
    }

    /// Register a session and materialize its planned explicit leases in one
    /// immediate transaction. Another session's overlapping lease never
    /// refuses a planned lease; the broker reports it instead.
    pub fn register_session_with_leases(
        &mut self,
        new: &NewSession,
        planned_paths: &[String],
    ) -> Result<Session, BrokerError> {
        self.register_session_with_context_and_leases(
            new,
            &SessionContext::default(),
            planned_paths,
        )
    }

    pub fn register_session_with_context_and_leases(
        &mut self,
        new: &NewSession,
        context: &SessionContext,
        planned_paths: &[String],
    ) -> Result<Session, BrokerError> {
        self.register_session_with_optional_spawn_witness(new, context, planned_paths, None, None)
    }

    pub(crate) fn register_session_with_context_and_leases_and_base_observation(
        &mut self,
        new: &NewSession,
        context: &SessionContext,
        planned_paths: &[String],
        base_observation: &crate::broker::SessionBaseObservation,
    ) -> Result<Session, BrokerError> {
        self.register_session_with_optional_spawn_witness(
            new,
            context,
            planned_paths,
            None,
            Some(base_observation),
        )
    }

    /// Register a freshly spawned session and its optional, spawn-time
    /// worktree identity witness in the same transaction as the session row.
    /// `None` is valid on unsupported platforms and deliberately leaves the
    /// session ineligible for automatic checkout removal.
    pub(crate) fn register_spawned_session_with_context_and_leases_and_base_observation(
        &mut self,
        new: &NewSession,
        context: &SessionContext,
        planned_paths: &[String],
        witness: Option<&crate::events::SpawnedWorktreeInstanceWitness>,
        base_observation: Option<&crate::broker::SessionBaseObservation>,
    ) -> Result<Session, BrokerError> {
        if new.origin != SessionOrigin::Spawned {
            return Err(BrokerError::InvalidSpawnedWorktreeInstanceWitness(
                "spawn registration requires a spawned session".into(),
            ));
        }
        if let Some(witness) = witness
            && (!witness.is_supported()
                || witness.worktree_path != new.worktree_path
                || !witness
                    .root_generation_sha256
                    .as_deref()
                    .is_some_and(crate::root_generation::valid_digest))
        {
            return Err(BrokerError::InvalidSpawnedWorktreeInstanceWitness(
                "captured identity does not match the spawned worktree path or lacks a valid root-generation marker".into(),
            ));
        }
        self.register_session_with_optional_spawn_witness(
            new,
            context,
            planned_paths,
            witness,
            base_observation,
        )
    }

    fn register_session_with_optional_spawn_witness(
        &mut self,
        new: &NewSession,
        context: &SessionContext,
        planned_paths: &[String],
        witness: Option<&crate::events::SpawnedWorktreeInstanceWitness>,
        base_observation: Option<&crate::broker::SessionBaseObservation>,
    ) -> Result<Session, BrokerError> {
        let now = now_ms();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let id = insert_session(&tx, new, context, now)?;
        if let Some(base_observation) = base_observation {
            write_session_base_observation(&tx, id, base_observation)?;
        }
        if let Some(witness) = witness {
            let witness_json = serde_json::to_string(witness).map_err(|error| {
                BrokerError::InvalidSpawnedWorktreeInstanceWitness(format!("session {id}: {error}"))
            })?;
            tx.execute(
                "INSERT INTO spawned_worktree_instances (session_id, witness_json)
                 VALUES (?1, ?2)",
                params![id, witness_json],
            )?;
        }
        insert_session_context_event(&tx, id, context, now)?;
        insert_planned_explicit_leases(&tx, id, planned_paths, now)?;
        tx.commit()?;
        self.session(id)
    }

    /// Read only a persisted spawn-time identity. Missing rows mean that the
    /// broker has no durable instance proof; callers must not infer one from
    /// the worktree currently at the recorded path.
    pub(crate) fn spawned_worktree_instance_witness(
        &self,
        session_id: i64,
    ) -> Result<Option<crate::events::SpawnedWorktreeInstanceWitness>, BrokerError> {
        let witness_json: Option<String> = self
            .conn
            .query_row(
                "SELECT witness_json FROM spawned_worktree_instances WHERE session_id = ?1",
                [session_id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(witness_json) = witness_json else {
            return Ok(None);
        };
        let witness = serde_json::from_str(&witness_json).map_err(|error| {
            BrokerError::InvalidSpawnedWorktreeInstanceWitness(format!(
                "session {session_id}: {error}"
            ))
        })?;
        Ok(Some(witness))
    }

    pub fn session(&self, id: i64) -> Result<Session, BrokerError> {
        self.conn
            .query_row(
                &format!("{SESSION_SELECT} WHERE id = ?1"),
                [id],
                session_from_row,
            )
            .optional()?
            .ok_or(BrokerError::SessionNotFound(id))?
    }

    /// The status of every session among `ids`, as [`Self::session`] reports
    /// it (a closed or cleaned cleanup state wins over the stored status), in
    /// one query per `SESSION_STATUS_CHUNK` ids instead of one per session.
    /// An id that names no session is absent from the map. Any row that does
    /// not parse fails the whole read, so a caller that falls back to
    /// [`Self::session`] per id sees exactly the per-id answers.
    pub(crate) fn session_statuses(
        &self,
        ids: &[i64],
    ) -> Result<BTreeMap<i64, SessionStatus>, BrokerError> {
        let mut statuses = BTreeMap::new();
        for chunk in ids.chunks(SESSION_STATUS_CHUNK) {
            let placeholders = vec!["?"; chunk.len()].join(", ");
            let mut stmt = self.conn.prepare(&format!(
                "SELECT id, status, cleanup_state FROM sessions WHERE id IN ({placeholders})"
            ))?;
            let rows = stmt.query_map(rusqlite::params_from_iter(chunk.iter()), |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?;
            for row in rows {
                let (id, stored_status, cleanup_state) = row?;
                let status = match SessionCleanupState::parse(&cleanup_state)? {
                    SessionCleanupState::Closed => SessionStatus::Closed,
                    SessionCleanupState::Cleaned => SessionStatus::Cleaned,
                    SessionCleanupState::Open => SessionStatus::parse(&stored_status)?,
                };
                statuses.insert(id, status);
            }
        }
        Ok(statuses)
    }

    /// The non-cleaned session registered for exactly this worktree
    /// path, if any — what `adopt` consults to give a useful answer
    /// instead of a bare constraint violation.
    /// Closed spawned sessions whose checkout has not been recorded as removed,
    /// after `after_id`, oldest first, at most `limit`.
    pub(crate) fn closed_spawned_sessions_after(
        &self,
        after_id: i64,
        limit: usize,
    ) -> Result<Vec<Session>, BrokerError> {
        let mut stmt = self.conn.prepare(&format!(
            "{SESSION_SELECT} WHERE origin = 'spawned' AND cleanup_state = 'closed'
               AND id > ?1 ORDER BY id LIMIT ?2"
        ))?;
        let rows = stmt.query_map(
            params![after_id, i64::try_from(limit).unwrap_or(i64::MAX)],
            session_from_row,
        )?;
        let mut sessions = Vec::new();
        for row in rows {
            sessions.push(row??);
        }
        Ok(sessions)
    }

    /// Spawned sessions recorded as cleaned, after `after_id`, oldest first,
    /// at most `limit`: the leftover-folder lap's pages (most have no folder
    /// left; the caller checks).
    pub(crate) fn cleaned_spawned_sessions_after(
        &self,
        after_id: i64,
        limit: usize,
    ) -> Result<Vec<Session>, BrokerError> {
        let mut stmt = self.conn.prepare(&format!(
            "{SESSION_SELECT} WHERE origin = 'spawned' AND cleanup_state = 'cleaned'
               AND id > ?1 ORDER BY id LIMIT ?2"
        ))?;
        let rows = stmt.query_map(
            params![after_id, i64::try_from(limit).unwrap_or(i64::MAX)],
            session_from_row,
        )?;
        let mut sessions = Vec::new();
        for row in rows {
            sessions.push(row??);
        }
        Ok(sessions)
    }

    /// Spawned sessions recorded as cleaned at or after `since_ms` (their
    /// cleaned time, else their close time, else their last update), at most
    /// `limit`: the sessions whose tombstones are still young.
    pub(crate) fn cleaned_spawned_sessions_since(
        &self,
        since_ms: i64,
        limit: usize,
    ) -> Result<Vec<Session>, BrokerError> {
        let mut stmt = self.conn.prepare(&format!(
            "{SESSION_SELECT} WHERE origin = 'spawned' AND cleanup_state = 'cleaned'
               AND COALESCE(cleanup_completed_at, closed_at, updated_at) >= ?1
               ORDER BY id LIMIT ?2"
        ))?;
        let rows = stmt.query_map(
            params![since_ms, i64::try_from(limit).unwrap_or(i64::MAX)],
            session_from_row,
        )?;
        let mut sessions = Vec::new();
        for row in rows {
            sessions.push(row??);
        }
        Ok(sessions)
    }

    /// Sessions created at or after `since_ms`.
    pub(crate) fn count_sessions_created_since(&self, since_ms: i64) -> Result<usize, BrokerError> {
        let count: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM sessions WHERE created_at >= ?1",
            params![since_ms],
            |row| row.get(0),
        )?;
        Ok(usize::try_from(count).unwrap_or(0))
    }

    /// Spawned sessions that are no longer open (closed or cleaned), oldest
    /// close first, at most `limit`: the strip pass's candidates, whose
    /// checkout folders may still exist.
    pub(crate) fn closed_spawned_sessions_oldest_closed_first(
        &self,
        limit: usize,
    ) -> Result<Vec<Session>, BrokerError> {
        let mut stmt = self.conn.prepare(&format!(
            "{SESSION_SELECT} WHERE origin = 'spawned' AND cleanup_state IN ('closed', 'cleaned')
               ORDER BY COALESCE(closed_at, updated_at), id LIMIT ?1"
        ))?;
        let rows = stmt.query_map(
            params![i64::try_from(limit).unwrap_or(i64::MAX)],
            session_from_row,
        )?;
        let mut sessions = Vec::new();
        for row in rows {
            sessions.push(row??);
        }
        Ok(sessions)
    }

    /// Sessions whose close was recorded at or after `since_ms`.
    pub(crate) fn count_sessions_closed_since(&self, since_ms: i64) -> Result<usize, BrokerError> {
        let count: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM sessions WHERE closed_at IS NOT NULL AND closed_at >= ?1",
            params![since_ms],
            |row| row.get(0),
        )?;
        Ok(usize::try_from(count).unwrap_or(0))
    }

    /// Whether an open session other than `session_id` names `worktree_path`.
    pub(crate) fn other_open_session_at_path(
        &self,
        session_id: i64,
        worktree_path: &str,
    ) -> Result<bool, BrokerError> {
        self.conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sessions
                 WHERE worktree_path = ?1 AND id <> ?2 AND cleanup_state = 'open')",
                params![worktree_path, session_id],
                |row| row.get(0),
            )
            .map_err(Into::into)
    }

    /// Whether any session row, cleaned ones included, records one of
    /// `worktree_paths`. Uses `sessions_by_worktree_path` (v65).
    pub(crate) fn any_session_records_worktree(
        &self,
        worktree_paths: &[&str],
    ) -> Result<bool, BrokerError> {
        for path in worktree_paths {
            let found = self
                .conn
                .query_row(
                    "SELECT 1 FROM sessions WHERE worktree_path = ?1 LIMIT 1",
                    params![path],
                    |_| Ok(()),
                )
                .optional()?;
            if found.is_some() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Every session recorded for `worktree_path`, whatever its state,
    /// oldest first. Uses `sessions_by_worktree_path` (v65).
    pub(crate) fn sessions_at_worktree_path(
        &self,
        worktree_path: &str,
    ) -> Result<Vec<Session>, BrokerError> {
        let mut stmt = self.conn.prepare(&format!(
            "{SESSION_SELECT} WHERE worktree_path = ?1 ORDER BY id"
        ))?;
        let rows = stmt.query_map(params![worktree_path], session_from_row)?;
        let mut sessions = Vec::new();
        for row in rows {
            sessions.push(row??);
        }
        Ok(sessions)
    }

    /// The latest session recorded for `worktree_path`, whatever its state.
    pub(crate) fn latest_session_for_worktree_any_state(
        &self,
        worktree_path: &str,
    ) -> Result<Option<Session>, BrokerError> {
        self.conn
            .query_row(
                &format!("{SESSION_SELECT} WHERE worktree_path = ?1 ORDER BY id DESC LIMIT 1"),
                params![worktree_path],
                session_from_row,
            )
            .optional()?
            .transpose()
    }

    pub fn session_for_worktree(
        &self,
        worktree_path: &str,
    ) -> Result<Option<Session>, BrokerError> {
        self.conn
            .query_row(
                &format!(
                    "{SESSION_SELECT} WHERE worktree_path = ?1 AND status != 'cleaned'
                     ORDER BY id DESC LIMIT 1"
                ),
                params![worktree_path],
                session_from_row,
            )
            .optional()?
            .transpose()
    }

    /// The most recent session closed with its worktree kept at
    /// `worktree_path`, the predecessor a re-adoption succeeds (issue #294).
    pub fn closed_session_for_worktree(
        &self,
        worktree_path: &str,
    ) -> Result<Option<Session>, BrokerError> {
        self.conn
            .query_row(
                &format!(
                    "{SESSION_SELECT} WHERE worktree_path = ?1 AND cleanup_state = 'closed'
                     ORDER BY id DESC LIMIT 1"
                ),
                params![worktree_path],
                session_from_row,
            )
            .optional()?
            .transpose()
    }

    /// Change an open session's task text and nothing else: unlike reuse, the
    /// diff base and ownership stay. Returns the task it replaced. Writing the
    /// same text again records nothing.
    pub fn set_session_task(&mut self, id: i64, task: &str) -> Result<Option<String>, BrokerError> {
        let now = now_ms();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let previous: Option<String> = tx
            .query_row(
                "SELECT task FROM sessions WHERE id = ?1 AND status != 'cleaned'",
                [id],
                |row| row.get(0),
            )
            .optional()?
            .ok_or(BrokerError::SessionNotFound(id))?;
        if previous.as_deref() == Some(task) {
            return Ok(previous);
        }
        tx.execute(
            "UPDATE sessions SET task = ?2, last_activity_at = ?3,
                                 updated_at = MAX(updated_at + 1, ?3)
             WHERE id = ?1",
            params![id, task, now],
        )?;
        insert_event(
            &tx,
            now,
            crate::events::SESSION_TASK_UPDATED,
            Some(id),
            Some(&crate::events::session_task_updated_payload(
                previous.as_deref(),
                task,
            )),
        )?;
        tx.commit()?;
        Ok(previous)
    }

    /// The task this session began with, when it was updated since. A reuse
    /// with a follow-up task begins a new one, so earlier updates are ignored.
    pub fn original_session_task(&self, id: i64) -> Result<Option<String>, BrokerError> {
        Ok(self
            .conn
            .query_row(
                "SELECT json_extract(payload_json, '$.previous') FROM events
                 WHERE session_id = ?1 AND kind = ?2
                   AND id > COALESCE((SELECT MAX(id) FROM events
                                      WHERE session_id = ?1 AND kind = ?3
                                        AND json_extract(payload_json, '$.task') IS NOT NULL), 0)
                 ORDER BY id LIMIT 1",
                params![
                    id,
                    crate::events::SESSION_TASK_UPDATED,
                    crate::events::SESSION_REUSED
                ],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten())
    }

    /// Point an existing session at a follow-up task: new task text (when
    /// given), an optional explicitly-safe diff-base refresh, and activity
    /// touched. Plain active reuse preserves the ownership boundary.
    /// Emits `session.reused`.
    pub fn reuse_session(
        &mut self,
        id: i64,
        task: Option<&str>,
        diff_base: Option<&str>,
        agent_identity: Option<&str>,
    ) -> Result<Session, BrokerError> {
        self.reuse_session_with_leases(id, task, diff_base, agent_identity, &[])
    }

    pub fn reuse_session_with_leases(
        &mut self,
        id: i64,
        task: Option<&str>,
        diff_base: Option<&str>,
        agent_identity: Option<&str>,
        planned_paths: &[String],
    ) -> Result<Session, BrokerError> {
        self.reuse_session_with_context_and_leases(
            id,
            task,
            diff_base,
            agent_identity,
            &SessionContext::default(),
            planned_paths,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn reuse_session_with_context_and_leases(
        &mut self,
        id: i64,
        task: Option<&str>,
        diff_base: Option<&str>,
        agent_identity: Option<&str>,
        context: &SessionContext,
        planned_paths: &[String],
    ) -> Result<Session, BrokerError> {
        self.reuse_session_with_context_and_leases_and_base_observation(
            super::SessionReuseOptions {
                id,
                task,
                diff_base,
                agent_identity,
                context,
                planned_paths,
                base_observation: None,
            },
        )
    }

    pub(crate) fn reuse_session_with_context_and_leases_and_base_observation(
        &mut self,
        options: super::SessionReuseOptions<'_>,
    ) -> Result<Session, BrokerError> {
        let super::SessionReuseOptions {
            id,
            task,
            diff_base,
            agent_identity,
            context,
            planned_paths,
            base_observation,
        } = options;
        let now = now_ms();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let changed = tx.execute(
            "UPDATE sessions SET task = COALESCE(?2, task), diff_base = COALESCE(?3, diff_base),
                                 agent_identity = COALESCE(?4, agent_identity),
                                 repository_name = COALESCE(?5, repository_name),
                                 tab_name = CASE WHEN short_name IS NULL
                                                 THEN COALESCE(?6, tab_name)
                                                 ELSE tab_name END,
                                 ai_provider = COALESCE(?7, ai_provider),
                                 short_name = COALESCE(?8, short_name),
                                 status = 'active', last_activity_at = ?9,
                                 updated_at = MAX(updated_at + 1, ?9)
             WHERE id = ?1 AND status != 'cleaned'",
            params![
                id,
                task,
                diff_base,
                agent_identity,
                context.repository_name,
                context.tab_name,
                context.ai_provider,
                context.short_name,
                now,
            ],
        )?;
        if changed == 0 {
            return Err(BrokerError::SessionNotFound(id));
        }
        if let Some(base_observation) = base_observation {
            write_session_base_observation(&tx, id, base_observation)?;
        }
        insert_event(
            &tx,
            now,
            crate::events::SESSION_REUSED,
            Some(id),
            Some(&crate::events::session_reused_payload(task, diff_base)),
        )?;
        insert_session_context_event(&tx, id, context, now)?;
        insert_planned_explicit_leases(&tx, id, planned_paths, now)?;
        tx.commit()?;
        self.session(id)
    }

    /// The session that took over `session_id`'s checkout when `start --adopt
    /// --replace-stale` replaced it, or `None` when it was not replaced.
    ///
    /// Replacements record [`crate::events::SESSION_REPLACED`]. Earlier binaries wrote
    /// no such event, so a replaced record is also recognised by what its one
    /// transaction left behind: the predecessor was cleaned at the very
    /// millisecond its successor was created, at the identical recorded path.
    /// Physical cleanup removes the checkout first and cannot share that
    /// timestamp with a new session at the same path; an ambiguous match is
    /// `None`.
    pub(crate) fn session_replacement_successor(
        &self,
        session_id: i64,
    ) -> Result<Option<i64>, BrokerError> {
        let recorded: Option<String> = self
            .conn
            .query_row(
                "SELECT payload_json FROM events
                 WHERE session_id = ?1 AND kind = ?2
                 ORDER BY id DESC LIMIT 1",
                params![session_id, crate::events::SESSION_REPLACED],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        if let Some(payload) = recorded {
            return Ok(serde_json::from_str::<serde_json::Value>(&payload)
                .ok()
                .and_then(|value| value.get("successor_session_id")?.as_i64()));
        }
        let mut stmt = self.conn.prepare(
            "SELECT successor.id FROM sessions AS replaced
             JOIN sessions AS successor
               ON successor.worktree_path = replaced.worktree_path
              AND successor.created_at = replaced.cleanup_completed_at
              AND successor.id > replaced.id
             WHERE replaced.id = ?1
               AND replaced.status = 'cleaned'
               AND replaced.cleanup_state = 'cleaned'
             LIMIT 2",
        )?;
        let successors = stmt
            .query_map([session_id], |row| row.get::<_, i64>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(match successors.as_slice() {
            [only] => Some(*only),
            _ => None,
        })
    }

    /// Atomically close one stale session, register its replacement, and
    /// claim the reviewed path plan. The replaced session's leases are
    /// deleted in this same transaction.
    pub fn replace_session_with_leases(
        &mut self,
        replaced_id: i64,
        new: &NewSession,
        planned_paths: &[String],
    ) -> Result<Session, BrokerError> {
        self.replace_session_with_context_and_leases(
            replaced_id,
            new,
            &SessionContext::default(),
            planned_paths,
        )
    }

    pub fn replace_session_with_context_and_leases(
        &mut self,
        replaced_id: i64,
        new: &NewSession,
        context: &SessionContext,
        planned_paths: &[String],
    ) -> Result<Session, BrokerError> {
        self.replace_session_with_context_and_leases_and_base_observation(
            super::SessionReplacementOptions {
                replaced_id,
                new,
                context,
                planned_paths,
                base_observation: None,
            },
        )
    }

    pub(crate) fn replace_session_with_context_and_leases_and_base_observation(
        &mut self,
        options: super::SessionReplacementOptions<'_>,
    ) -> Result<Session, BrokerError> {
        let super::SessionReplacementOptions {
            replaced_id,
            new,
            context,
            planned_paths,
            base_observation,
        } = options;
        let now = now_ms();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let changed = tx.execute(
            "UPDATE sessions
             SET status = 'cleaned', cleanup_state = 'cleaned', closed_at = ?2,
                 cleanup_completed_at = ?2, updated_at = ?2
             WHERE id = ?1 AND status != 'cleaned'",
            params![replaced_id, now],
        )?;
        if changed == 0 {
            return Err(BrokerError::SessionNotFound(replaced_id));
        }
        record_lease_releases_in_tx(&tx, replaced_id, None, None, now, "session_replaced", true)?;
        delete_session_base_observation(&tx, replaced_id)?;
        release_checkpoint_pin_in_tx(&tx, replaced_id, now)?;
        tx.execute("DELETE FROM leases WHERE session_id = ?1", [replaced_id])?;
        tx.execute(
            "DELETE FROM session_foreign_files WHERE session_id = ?1",
            [replaced_id],
        )?;
        insert_event(&tx, now, "session.cleaned", Some(replaced_id), None)?;
        let id = insert_session(&tx, new, context, now)?;
        // "Cleaned" here retires the record, not the checkout: the successor
        // keeps working in it. Record the handover so cleanup can tell this
        // alias from a cleaned session whose own checkout may still exist.
        insert_event(
            &tx,
            now,
            crate::events::SESSION_REPLACED,
            Some(replaced_id),
            Some(&serde_json::json!({ "successor_session_id": id }).to_string()),
        )?;
        if let Some(base_observation) = base_observation {
            write_session_base_observation(&tx, id, base_observation)?;
        }
        insert_session_context_event(&tx, id, context, now)?;
        insert_planned_explicit_leases(&tx, id, planned_paths, now)?;
        tx.commit()?;
        self.session(id)
    }

    /// Record host-facing session identity without changing ownership or
    /// liveness. Values supplied by a later Chau7 snapshot replace stale
    /// values; omitted values preserve what registration already knew.
    pub fn update_session_context(
        &mut self,
        id: i64,
        context: &SessionContext,
    ) -> Result<Session, BrokerError> {
        if context.is_empty() {
            return self.session(id);
        }
        let now = now_ms();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let changed = tx.execute(
            "UPDATE sessions
             SET repository_name = COALESCE(?2, repository_name),
                 tab_name = CASE WHEN short_name IS NULL
                                 THEN COALESCE(?3, tab_name) ELSE tab_name END,
                 ai_provider = COALESCE(?4, ai_provider),
                 short_name = COALESCE(?5, short_name),
                 updated_at = ?6
             WHERE id = ?1",
            params![
                id,
                context.repository_name,
                context.tab_name,
                context.ai_provider,
                context.short_name,
                now,
            ],
        )?;
        if changed == 0 {
            return Err(BrokerError::SessionNotFound(id));
        }
        insert_session_context_event(&tx, id, context, now)?;
        tx.commit()?;
        self.session(id)
    }

    /// Every session, cleaned ones included, that ever worked on `branch`,
    /// newest first: owner resolution (#1238) maps a landed branch back to
    /// the sessions that produced it long after they finished.
    pub fn sessions_on_branch(&self, branch: &str) -> Result<Vec<Session>, BrokerError> {
        let mut stmt = self.conn.prepare(&format!(
            "{SESSION_SELECT} WHERE branch = ?1 ORDER BY id DESC"
        ))?;
        let rows = stmt.query_map([branch], session_from_row)?;
        let mut sessions = Vec::new();
        for row in rows {
            sessions.push(row??);
        }
        Ok(sessions)
    }

    /// [`Self::sessions_on_branch`] for every branch of `branches` in one
    /// table scan, each branch's sessions newest first. A branch no session
    /// ever worked on has no entry. The `sessions` table has no index on
    /// `branch`, so asking branch by branch scans it once per branch.
    pub(crate) fn sessions_on_branches(
        &self,
        branches: &std::collections::BTreeSet<&str>,
    ) -> Result<std::collections::BTreeMap<String, Vec<Session>>, BrokerError> {
        let mut stmt = self
            .conn
            .prepare(&format!("{SESSION_SELECT} ORDER BY id DESC"))?;
        let mut rows = stmt.query([])?;
        let mut sessions = std::collections::BTreeMap::<String, Vec<Session>>::new();
        while let Some(row) = rows.next()? {
            // Of another branch's row only the branch name is read.
            let branch: String = row.get("branch")?;
            if branches.contains(branch.as_str()) {
                sessions
                    .entry(branch)
                    .or_default()
                    .push(session_from_row(row)??);
            }
        }
        Ok(sessions)
    }

    /// All sessions not yet cleaned, oldest first.
    pub fn live_sessions(&self) -> Result<Vec<Session>, BrokerError> {
        let mut stmt = self.conn.prepare(&format!(
            "{SESSION_SELECT} WHERE status <> 'cleaned' ORDER BY id"
        ))?;
        let rows = stmt.query_map([], session_from_row)?;
        let mut sessions = Vec::new();
        for row in rows {
            sessions.push(row??);
        }
        Ok(sessions)
    }

    /// The id and checkout path of every open session (active, idle or
    /// stale). Closed and cleaned sessions are stored as `status =
    /// 'cleaned'` and are left out: their checkout is only ever removed,
    /// never put back at its path.
    pub(crate) fn open_session_worktree_paths(&self) -> Result<Vec<(i64, String)>, BrokerError> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, worktree_path FROM sessions WHERE status <> 'cleaned'")?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut paths = Vec::new();
        for row in rows {
            paths.push(row?);
        }
        Ok(paths)
    }

    /// Recorded liveness only, without loading other sessions or worktrees.
    pub(crate) fn recorded_stale_session_count(
        &self,
        except: Option<i64>,
    ) -> Result<u64, BrokerError> {
        Ok(self.conn.query_row(
            "SELECT COUNT(*) FROM sessions WHERE status = 'stale' AND id IS NOT ?1",
            [except],
            |row| row.get(0),
        )?)
    }

    /// Highest open-session identity for bounded abandonment maintenance.
    /// The fixed high-water mark lets the caller finish a finite lap even as
    /// new sessions are inserted.
    pub(crate) fn open_session_max_id(&self) -> Result<i64, BrokerError> {
        self.conn
            .query_row(
                "SELECT COALESCE(MAX(id), 0) FROM sessions WHERE cleanup_state = 'open'",
                [],
                |row| row.get(0),
            )
            .map_err(BrokerError::from)
    }

    /// Read one bounded open-session page for abandonment maintenance. The
    /// limit is capped so callers cannot accidentally turn this into a full
    /// inventory scan.
    pub(crate) fn open_session_page(
        &self,
        after: i64,
        through: i64,
        limit: usize,
    ) -> Result<Vec<Session>, BrokerError> {
        let mut stmt = self.conn.prepare(&format!(
            "{SESSION_SELECT} WHERE cleanup_state = 'open' AND id > ?1 AND id <= ?2
             ORDER BY id LIMIT ?3"
        ))?;
        let rows = stmt.query_map(
            params![after, through, limit.clamp(1, 128) as i64],
            session_from_row,
        )?;
        let mut sessions = Vec::new();
        for row in rows {
            sessions.push(row??);
        }
        Ok(sessions)
    }

    /// Every session's checkout path and liveness, whatever its state, and
    /// nothing else of its row: the whole-inventory artifact-use reconciler
    /// maps checkout keys back to sessions with it. A cleaned or closed
    /// session reports that state, as [`Session::status`] does.
    pub(crate) fn session_checkout_rows(&self) -> Result<Vec<SessionCheckoutRow>, BrokerError> {
        let mut stmt = self.conn.prepare(
            "SELECT s.id, s.worktree_path, s.status, s.cleanup_state, s.last_activity_at, \
                    w.witness_json \
             FROM sessions s LEFT JOIN spawned_worktree_instances w ON w.session_id = s.id",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, Option<String>>(5)?,
            ))
        })?;
        let mut sessions = Vec::new();
        for row in rows {
            let (_, worktree_path, status, cleanup_state, last_activity_at, witness_json) = row?;
            let witness = witness_json.and_then(|json| {
                serde_json::from_str::<crate::events::SpawnedWorktreeInstanceWitness>(&json).ok()
            });
            let cleanup_state = SessionCleanupState::parse(&cleanup_state)?;
            let status = match cleanup_state {
                SessionCleanupState::Closed => SessionStatus::Closed,
                SessionCleanupState::Cleaned => SessionStatus::Cleaned,
                SessionCleanupState::Open => SessionStatus::parse(&status)?,
            };
            sessions.push(SessionCheckoutRow {
                worktree_path,
                status,
                cleanup_state,
                last_activity_at,
                recorded_device: witness.as_ref().map(|witness| witness.worktree_device),
                recorded_volume_uuid: witness
                    .as_ref()
                    .and_then(|witness| witness.volume_uuids.as_ref())
                    .map(|uuids| uuids.worktree),
            });
        }
        Ok(sessions)
    }

    /// All sessions already closed in broker state, oldest first.
    ///
    /// Cleanup planning uses this separate query so normal live-session
    /// surfaces remain bounded to identities that can still act.
    pub fn cleaned_sessions(&self) -> Result<Vec<Session>, BrokerError> {
        let mut stmt = self.conn.prepare(&format!(
            "{SESSION_SELECT} WHERE status = 'cleaned' ORDER BY id"
        ))?;
        let rows = stmt.query_map([], session_from_row)?;
        let mut sessions = Vec::new();
        for row in rows {
            sessions.push(row??);
        }
        Ok(sessions)
    }

    pub(crate) fn cleaned_session_max_id(&self) -> Result<i64, BrokerError> {
        Ok(self.conn.query_row(
            "SELECT COALESCE(MAX(id), 0) FROM sessions WHERE status = 'cleaned'",
            [],
            |row| row.get(0),
        )?)
    }

    /// Read one bounded keyset page without decoding the rest of the history.
    pub(crate) fn cleaned_session_page(
        &self,
        after: i64,
        through: Option<i64>,
        limit: usize,
    ) -> Result<Vec<Session>, BrokerError> {
        let mut stmt = self.conn.prepare(&format!(
            "{SESSION_SELECT} WHERE status = 'cleaned' AND id > ?1
             AND (?2 IS NULL OR id <= ?2) ORDER BY id LIMIT ?3"
        ))?;
        let rows = stmt.query_map(
            params![after, through, limit.min(32) as i64],
            session_from_row,
        )?;
        let mut sessions = Vec::new();
        for row in rows {
            sessions.push(row??);
        }
        Ok(sessions)
    }

    /// Complete protection projection used by the pagination regression.
    #[cfg(test)]
    pub(crate) fn live_session_worktrees(&self) -> Result<Vec<(i64, String)>, BrokerError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, worktree_path FROM sessions WHERE status <> 'cleaned' ORDER BY id",
        )?;
        let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// Recovery needs all roots, including owners outside the current page.
    pub(crate) fn session_worktree_paths(&self) -> Result<Vec<String>, BrokerError> {
        let mut stmt = self
            .conn
            .prepare("SELECT DISTINCT worktree_path FROM sessions")?;
        let rows = stmt.query_map([], |row| row.get(0))?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub(crate) fn sessions_missing_repository_contract(&self) -> Result<Vec<Session>, BrokerError> {
        let mut stmt = self.conn.prepare(&format!(
            "{SESSION_SELECT} WHERE status <> 'cleaned' AND deployment_state_digest IS NULL ORDER BY id"
        ))?;
        let rows = stmt.query_map([], session_from_row)?;
        let mut sessions = Vec::new();
        for row in rows {
            sessions.push(row??);
        }
        Ok(sessions)
    }

    /// Fill the repository contract for a live pre-v9 session exactly once.
    /// The deployment digest is the presence marker because repository schema
    /// and gate digest are both legitimately nullable.
    pub fn backfill_session_repository_contract(
        &mut self,
        id: i64,
        contract: &crate::RepositoryContract,
    ) -> Result<bool, BrokerError> {
        let changed = self.conn.execute(
            "UPDATE sessions
             SET repository_schema = ?2, deployment_state_digest = ?3,
                 aethyme_version = ?4, gate_definition_digest = ?5,
                 repository_contract_backfilled = 1, updated_at = ?6
             WHERE id = ?1 AND status != 'cleaned' AND deployment_state_digest IS NULL",
            params![
                id,
                contract.repository_schema,
                contract.deployment_state_digest,
                contract.aethyme_version,
                contract.gate_definition_digest,
                now_ms(),
            ],
        )?;
        Ok(changed == 1)
    }

    pub fn touch_session_activity(&mut self, id: i64, at_ms: i64) -> Result<(), BrokerError> {
        let changed = self.conn.execute(
            "UPDATE sessions SET last_activity_at = ?2,
                                 updated_at = MAX(updated_at + 1, ?3)
             WHERE id = ?1 AND cleanup_state = 'open' AND status != 'cleaned'",
            params![id, at_ms, now_ms()],
        )?;
        if changed == 0 {
            let exists: bool = self.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM sessions WHERE id = ?1)",
                [id],
                |row| row.get(0),
            )?;
            return Err(if exists {
                BrokerError::SessionNotOpen(id)
            } else {
                BrokerError::SessionNotFound(id)
            });
        }
        Ok(())
    }

    /// Transition a session's status; emits `session.<status>` in the same
    /// transaction. `exit_code` is recorded for `Exited`.
    pub fn set_session_status(
        &mut self,
        id: i64,
        status: SessionStatus,
        exit_code: Option<i64>,
    ) -> Result<(), BrokerError> {
        self.set_session_status_with_cleanup_request(id, status, exit_code, None, false)
    }

    /// Transition a session and, when requested by the terminal caller,
    /// record its delayed automatic-cleanup obligation in the same database
    /// transaction. The caller supplies the policy grace duration; the due
    /// timestamp is derived from the close timestamp written here.
    pub(crate) fn set_session_status_with_cleanup_request(
        &mut self,
        id: i64,
        status: SessionStatus,
        exit_code: Option<i64>,
        cleanup_grace_hours: Option<u32>,
        compact_checkout: bool,
    ) -> Result<(), BrokerError> {
        self.set_session_status_with_cleanup_and_duplicate(
            id,
            status,
            exit_code,
            cleanup_grace_hours,
            compact_checkout,
            None,
        )
    }

    pub(crate) fn set_session_status_with_cleanup_and_duplicate(
        &mut self,
        id: i64,
        status: SessionStatus,
        exit_code: Option<i64>,
        cleanup_grace_hours: Option<u32>,
        compact_checkout: bool,
        duplicate_of: Option<i64>,
    ) -> Result<(), BrokerError> {
        let now = now_ms();
        let tx = self.conn.transaction()?;
        if status == SessionStatus::Closed {
            let existing: Option<(String, String, Option<i64>)> = tx
                .query_row(
                    "SELECT cleanup_state, origin, closed_at FROM sessions WHERE id = ?1",
                    [id],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            let Some((cleanup_state, origin, closed_at)) = existing else {
                return Err(BrokerError::SessionNotFound(id));
            };
            if cleanup_state == "cleaned" {
                tx.commit()?;
                return Ok(());
            }
            // An explicit repeated close repairs a missing outbox row without
            // moving the original close timestamp or emitting duplicate
            // lifecycle events. The outbox upsert itself is idempotent.
            if cleanup_state == "closed" {
                if origin == SessionOrigin::Spawned.as_str()
                    && let (Some(grace_hours), Some(closed_at)) = (cleanup_grace_hours, closed_at)
                {
                    crate::store::cleanup_cohort::enqueue_checkout_cleanup_in_tx(
                        &tx,
                        id,
                        closed_at,
                        grace_hours,
                        compact_checkout,
                    )?;
                }
                tx.commit()?;
                return Ok(());
            }
        }
        // `closed_at` records the first close and is never moved: cleanup
        // after a state-only close, or a second close, must not overwrite it.
        // Retention and the closed-worktree grace period are measured from
        // it, and overwriting it once stamped 97 sessions' close times with
        // the minute a bulk cleanup ran.
        let (stored_status, cleanup_state, closed_at, cleanup_completed_at) = match status {
            SessionStatus::Closed => ("cleaned", "closed", Some(now), None),
            SessionStatus::Cleaned => ("cleaned", "cleaned", Some(now), Some(now)),
            _ => (status.as_str(), "open", None, None),
        };
        let changed = tx.execute(
            "UPDATE sessions SET status = ?2, exit_code = COALESCE(?3, exit_code),
                                 updated_at = ?4, cleanup_state = ?5,
                                 closed_at = COALESCE(closed_at, ?6),
                                 cleanup_completed_at = ?7
             WHERE id = ?1",
            params![
                id,
                stored_status,
                exit_code,
                now,
                cleanup_state,
                closed_at,
                cleanup_completed_at
            ],
        )?;
        if changed == 0 {
            return Err(BrokerError::SessionNotFound(id));
        }
        // A closed session has no more working time ahead of it, so its open
        // period of attention ends now. Left open, it would keep accruing
        // nothing while `session_activity_totals` reported an interval that
        // never resolves.
        if matches!(status, SessionStatus::Closed | SessionStatus::Cleaned) {
            close_open_activity_in_tx(&tx, id, now)?;
        }
        // `cleaned` is terminal (reuse_session excludes it), so the
        // session's leases can never matter again — drop them in the same
        // transaction. Without this every cleaned session leaves its last
        // implicit-lease snapshot behind forever (722 orphaned rows for
        // ~25 sessions observed in the 2026-07-17 dogfood database).
        if status.is_closed() {
            record_lease_releases_in_tx(&tx, id, None, None, now, "session_closed", true)?;
            delete_session_base_observation(&tx, id)?;
            release_checkpoint_pin_in_tx(&tx, id, now)?;
            tx.execute("DELETE FROM leases WHERE session_id = ?1", [id])?;
            tx.execute(
                "DELETE FROM session_foreign_files WHERE session_id = ?1",
                [id],
            )?;
        }
        insert_event(
            &tx,
            now,
            &format!("session.{}", status.as_str()),
            Some(id),
            exit_code
                .map(crate::events::session_exit_payload)
                .as_deref(),
        )?;
        if status == SessionStatus::Closed
            && let Some(peer) = duplicate_of
        {
            insert_event(
                &tx,
                now,
                crate::events::DUPLICATE_WORK_AVOIDED,
                Some(id),
                Some(&serde_json::json!({"other_session_id": peer}).to_string()),
            )?;
        }
        if status == SessionStatus::Closed
            && let Some(grace_hours) = cleanup_grace_hours
        {
            let (origin, closed_at): (String, i64) = tx.query_row(
                "SELECT origin, closed_at FROM sessions WHERE id = ?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            if origin == SessionOrigin::Spawned.as_str() {
                crate::store::cleanup_cohort::enqueue_checkout_cleanup_in_tx(
                    &tx,
                    id,
                    closed_at,
                    grace_hours,
                    compact_checkout,
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Close an abandoned session only if the evidence observed before the
    /// lifecycle claim is still current. The immediate transaction makes the
    /// session, holder event, and active lease comparisons atomic with the
    /// terminal event/status writes.
    #[cfg(test)]
    pub(crate) fn abandon_session_if_unchanged(
        &mut self,
        expected_session: &Session,
        expected_holder_event_id: Option<i64>,
        expected_active_leases: &[Lease],
        observed_at_ms: i64,
        abandoned_payload: &str,
    ) -> Result<bool, BrokerError> {
        self.abandon_session_if_unchanged_with_cleanup_request(
            expected_session,
            expected_holder_event_id,
            expected_active_leases,
            observed_at_ms,
            abandoned_payload,
            None,
            false,
        )
    }

    // Each parameter is a distinct observed authority input to this transactional CAS.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn abandon_session_if_unchanged_with_cleanup_request(
        &mut self,
        expected_session: &Session,
        expected_holder_event_id: Option<i64>,
        expected_active_leases: &[Lease],
        observed_at_ms: i64,
        abandoned_payload: &str,
        cleanup_grace_hours: Option<u32>,
        compact_checkout: bool,
    ) -> Result<bool, BrokerError> {
        // Do not let a held SQLite writer lock stall an unattended maintenance
        // pass while it owns the repository lifecycle claim. This short CAS is
        // attempted once; the caller records a typed deferral and the durable
        // cursor can retry on its next lap.
        self.conn.busy_timeout(std::time::Duration::ZERO)?;
        let transition = (|| {
            let tx = self
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let Some(current) = tx
                .query_row(
                    &format!("{SESSION_SELECT} WHERE id = ?1"),
                    [expected_session.id],
                    session_from_row,
                )
                .optional()?
                .transpose()?
            else {
                return Ok(false);
            };
            if !session_abandonment_snapshot_matches(expected_session, &current) {
                return Ok(false);
            }

            let current_holder_event_id: Option<i64> = tx.query_row(
                "SELECT MAX(id) FROM events WHERE session_id = ?1 AND kind = ?2",
                params![expected_session.id, crate::events::SESSION_HOLDER_BOUND],
                |row| row.get(0),
            )?;
            if current_holder_event_id != expected_holder_event_id {
                return Ok(false);
            }

            let current_active_leases = {
                let mut stmt = tx.prepare(&format!(
                    "{LEASE_SELECT} WHERE session_id = ?1
                       AND released_at IS NULL
                       AND (expires_at IS NULL OR expires_at > ?2)
                     ORDER BY id"
                ))?;
                let rows =
                    stmt.query_map(params![expected_session.id, observed_at_ms], lease_from_row)?;
                let mut leases = Vec::new();
                for row in rows {
                    leases.push(row??);
                }
                leases
            };
            if current_active_leases != expected_active_leases {
                return Ok(false);
            }

            let closed_at = now_ms();
            let changed = tx.execute(
                "UPDATE sessions
                 SET status = 'cleaned', cleanup_state = 'closed',
                     closed_at = COALESCE(closed_at, ?2),
                     cleanup_completed_at = NULL, updated_at = ?2
                 WHERE id = ?1 AND status = ?3 AND cleanup_state = 'open'
                   AND created_at = ?4 AND updated_at = ?5 AND last_activity_at = ?6
                   AND pid IS ?7 AND worktree_path = ?8",
                params![
                    expected_session.id,
                    closed_at,
                    expected_session.status.as_str(),
                    expected_session.created_at,
                    expected_session.updated_at,
                    expected_session.last_activity_at,
                    expected_session.pid,
                    expected_session.worktree_path,
                ],
            )?;
            if changed != 1 {
                return Ok(false);
            }

            if expected_session.origin == SessionOrigin::Spawned
                && let Some(grace_hours) = cleanup_grace_hours
            {
                crate::store::cleanup_cohort::enqueue_checkout_cleanup_in_tx(
                    &tx,
                    expected_session.id,
                    closed_at,
                    grace_hours,
                    compact_checkout,
                )?;
            }

            insert_event(
                &tx,
                closed_at,
                "session.abandoned",
                Some(expected_session.id),
                Some(abandoned_payload),
            )?;
            close_open_activity_in_tx(&tx, expected_session.id, closed_at)?;
            record_lease_releases_in_tx(
                &tx,
                expected_session.id,
                None,
                None,
                closed_at,
                "session_abandoned",
                true,
            )?;
            delete_session_base_observation(&tx, expected_session.id)?;
            release_checkpoint_pin_in_tx(&tx, expected_session.id, closed_at)?;
            tx.execute(
                "DELETE FROM leases WHERE session_id = ?1",
                [expected_session.id],
            )?;
            tx.execute(
                "DELETE FROM session_foreign_files WHERE session_id = ?1",
                [expected_session.id],
            )?;
            insert_event(
                &tx,
                closed_at,
                "session.cleaned",
                Some(expected_session.id),
                None,
            )?;
            tx.commit()?;
            Ok(true)
        })();
        let transition = match transition {
            Err(BrokerError::Sqlite(error))
                if matches!(
                    error.sqlite_error_code(),
                    Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
                ) =>
            {
                Err(BrokerError::SessionRetirementDatabaseBusy)
            }
            transition => transition,
        };
        crate::db_busy::install_handler(&self.conn, &self.path)?;
        transition
    }

    /// Atomically close a successfully finished session and persist its
    /// redacted structured handoff after snapshotting leases upstream.
    pub fn finish_session(&mut self, id: i64, handoff_payload: &str) -> Result<(), BrokerError> {
        self.finish_session_with_cleanup_request(id, handoff_payload, None, false)
    }

    pub(crate) fn finish_session_with_cleanup_request(
        &mut self,
        id: i64,
        handoff_payload: &str,
        cleanup_grace_hours: Option<u32>,
        compact_checkout: bool,
    ) -> Result<(), BrokerError> {
        let now = now_ms();
        let tx = self.conn.transaction()?;
        let changed = tx.execute(
            "UPDATE sessions
             SET status = 'cleaned', cleanup_state = 'closed', closed_at = ?2,
                 cleanup_completed_at = NULL, updated_at = ?2
             WHERE id = ?1 AND cleanup_state = 'open'",
            params![id, now],
        )?;
        if changed == 0 {
            let existing: Option<(String, String, Option<i64>)> = tx
                .query_row(
                    "SELECT cleanup_state, origin, closed_at FROM sessions WHERE id = ?1",
                    [id],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            let Some((cleanup_state, origin, closed_at)) = existing else {
                return Err(BrokerError::SessionNotFound(id));
            };
            if cleanup_state == "closed"
                && origin == SessionOrigin::Spawned.as_str()
                && let (Some(grace_hours), Some(closed_at)) = (cleanup_grace_hours, closed_at)
            {
                crate::store::cleanup_cohort::enqueue_checkout_cleanup_in_tx(
                    &tx,
                    id,
                    closed_at,
                    grace_hours,
                    compact_checkout,
                )?;
            }
            if cleanup_state == "closed" || cleanup_state == "cleaned" {
                tx.commit()?;
                return Ok(());
            }
            return Err(BrokerError::SessionNotOpen(id));
        }
        delete_session_base_observation(&tx, id)?;
        release_checkpoint_pin_in_tx(&tx, id, now)?;
        release_session_leases_in_tx(&tx, id, now, "finish")?;
        tx.execute(
            "DELETE FROM session_foreign_files WHERE session_id = ?1",
            [id],
        )?;
        insert_event(
            &tx,
            now,
            &format!("session.{}", SessionStatus::Closed.as_str()),
            Some(id),
            None,
        )?;
        close_open_activity_in_tx(&tx, id, now)?;
        insert_event(
            &tx,
            now,
            crate::events::SESSION_FINISHED,
            Some(id),
            Some(handoff_payload),
        )?;
        if let Some(grace_hours) = cleanup_grace_hours {
            let origin: String =
                tx.query_row("SELECT origin FROM sessions WHERE id = ?1", [id], |row| {
                    row.get(0)
                })?;
            if origin == SessionOrigin::Spawned.as_str() {
                crate::store::cleanup_cohort::enqueue_checkout_cleanup_in_tx(
                    &tx,
                    id,
                    now,
                    grace_hours,
                    compact_checkout,
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Durably close a session and journal that physical cleanup is about to
    /// begin. The final redacted handoff is appended separately after the Git
    /// outcome is known, so a crash leaves an explicit recoverable boundary.
    pub fn begin_finish_cleanup(
        &mut self,
        id: i64,
        cleanup_payload: &str,
    ) -> Result<(), BrokerError> {
        self.begin_finish_cleanup_with_cleanup_request(id, cleanup_payload, None, false)
    }

    pub(crate) fn begin_finish_cleanup_with_cleanup_request(
        &mut self,
        id: i64,
        cleanup_payload: &str,
        cleanup_grace_hours: Option<u32>,
        compact_checkout: bool,
    ) -> Result<(), BrokerError> {
        let now = now_ms();
        let tx = self.conn.transaction()?;
        let state: Option<String> = tx
            .query_row(
                "SELECT cleanup_state FROM sessions WHERE id = ?1",
                [id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(state) = state else {
            return Err(BrokerError::SessionNotFound(id));
        };
        if state == "cleaned" {
            delete_session_base_observation(&tx, id)?;
            tx.commit()?;
            return Ok(());
        }
        if state == "open" {
            tx.execute(
                "UPDATE sessions
                 SET status = 'cleaned', cleanup_state = 'closed', closed_at = ?2,
                     cleanup_completed_at = NULL, updated_at = ?2
                 WHERE id = ?1",
                params![id, now],
            )?;
            if let Some(grace_hours) = cleanup_grace_hours {
                let origin: String =
                    tx.query_row("SELECT origin FROM sessions WHERE id = ?1", [id], |row| {
                        row.get(0)
                    })?;
                if origin == SessionOrigin::Spawned.as_str() {
                    crate::store::cleanup_cohort::enqueue_checkout_cleanup_in_tx(
                        &tx,
                        id,
                        now,
                        grace_hours,
                        compact_checkout,
                    )?;
                }
            }
            delete_session_base_observation(&tx, id)?;
            release_checkpoint_pin_in_tx(&tx, id, now)?;
            release_session_leases_in_tx(&tx, id, now, "finish")?;
            tx.execute(
                "DELETE FROM session_foreign_files WHERE session_id = ?1",
                [id],
            )?;
            insert_event(&tx, now, "session.closed", Some(id), None)?;
        } else if state == "closed"
            && let Some(grace_hours) = cleanup_grace_hours
        {
            let (origin, closed_at): (String, Option<i64>) = tx.query_row(
                "SELECT origin, closed_at FROM sessions WHERE id = ?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            if origin == SessionOrigin::Spawned.as_str()
                && let Some(closed_at) = closed_at
            {
                crate::store::cleanup_cohort::enqueue_checkout_cleanup_in_tx(
                    &tx,
                    id,
                    closed_at,
                    grace_hours,
                    compact_checkout,
                )?;
            }
        }
        insert_event(
            &tx,
            now,
            crate::events::SESSION_FINISH_CLEANUP_STARTED,
            Some(id),
            Some(cleanup_payload),
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Latest durable intent for an explicit finish cleanup. Older events
    /// remain readable, but their missing recovery proof cannot authorize
    /// resuming a worktree whose contents have already changed.
    pub fn latest_session_finish_cleanup_started_event(
        &self,
        id: i64,
    ) -> Result<Option<Event>, BrokerError> {
        self.conn
            .query_row(
                "SELECT id, schema_version, ts, kind, session_id, payload_json
                 FROM events
                 WHERE session_id = ?1 AND kind = ?2
                 ORDER BY id DESC LIMIT 1",
                params![id, crate::events::SESSION_FINISH_CLEANUP_STARTED],
                event_from_row,
            )
            .optional()
            .map_err(BrokerError::from)
    }

    pub fn record_finished_handoff(
        &mut self,
        id: i64,
        handoff_payload: &str,
    ) -> Result<(), BrokerError> {
        let now = now_ms();
        let tx = self.conn.transaction()?;
        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM sessions WHERE id = ?1)",
            [id],
            |row| row.get(0),
        )?;
        if !exists {
            return Err(BrokerError::SessionNotFound(id));
        }
        insert_event(
            &tx,
            now,
            crate::events::SESSION_FINISHED,
            Some(id),
            Some(handoff_payload),
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Replace the adoption-time foreign-file snapshot for a session.
    /// These are files that were already untracked when the session began,
    /// so later submit/exec checks can distinguish "mine" from inherited
    /// worktree clutter.
    pub fn set_session_foreign_files(
        &mut self,
        session_id: i64,
        paths: &[String],
    ) -> Result<(), BrokerError> {
        let now = now_ms();
        let tx = self.conn.transaction()?;
        tx.execute(
            "DELETE FROM session_foreign_files WHERE session_id = ?1",
            [session_id],
        )?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO session_foreign_files (session_id, path, created_at)
                 VALUES (?1, ?2, ?3)",
            )?;
            for path in paths {
                stmt.execute(params![session_id, path, now])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Adoption-time untracked paths recorded for one session.
    pub fn session_foreign_files(&self, session_id: i64) -> Result<Vec<String>, BrokerError> {
        let mut stmt = self.conn.prepare(
            "SELECT path FROM session_foreign_files
             WHERE session_id = ?1
             ORDER BY path",
        )?;
        let rows = stmt.query_map([session_id], |row| row.get::<_, String>(0))?;
        let mut paths = Vec::new();
        for row in rows {
            paths.push(row?);
        }
        Ok(paths)
    }

    // ── leases ────────────────────────────────────────────────────────

    /// Replace a session's implicit (diff-derived) leases with `paths`.
    /// Explicit leases are untouched.
    pub fn set_implicit_leases(
        &mut self,
        session_id: i64,
        paths: &[String],
    ) -> Result<(), BrokerError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        replace_implicit_leases_in_tx(&tx, session_id, paths, now_ms())?;
        tx.commit()?;
        Ok(())
    }

    /// Replace multiple sessions' inferred leases atomically in one write transaction.
    pub(crate) fn set_implicit_leases_batch(
        &mut self,
        sessions: &[(i64, Vec<String>)],
    ) -> Result<(), BrokerError> {
        if sessions.is_empty() {
            return Ok(());
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = now_ms();
        for (session_id, paths) in sessions {
            replace_implicit_leases_in_tx(&tx, *session_id, paths, now)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Claim an explicit lease. `ttl_ms = None` means no expiry.
    pub fn claim_lease(
        &mut self,
        session_id: i64,
        path: &str,
        ttl_ms: Option<i64>,
    ) -> Result<Lease, BrokerError> {
        let now = now_ms();
        let expires_at = ttl_ms.map(|ttl| now + ttl);
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO leases (session_id, path, kind, created_at, expires_at)
             VALUES (?1, ?2, 'explicit', ?3, ?4)
             ON CONFLICT (session_id, path, kind)
             DO UPDATE SET created_at = excluded.created_at,
                           expires_at = excluded.expires_at,
                           released_at = NULL",
            params![session_id, path, now, expires_at],
        )?;
        insert_event(
            &tx,
            now,
            crate::events::LEASE_CLAIMED,
            Some(session_id),
            Some(&crate::events::lease_path_payload(path)),
        )?;
        tx.commit()?;
        let lease = self.conn.query_row(
            &format!("{LEASE_SELECT} WHERE session_id = ?1 AND path = ?2 AND kind = 'explicit'"),
            params![session_id, path],
            lease_from_row,
        )??;
        Ok(lease)
    }

    /// Release `session_id`'s leases on exactly `path` for `reason`, audited
    /// like a finish release (lease id and generation on the record). Rows
    /// stay, marked released. Returns the released lease ids.
    pub fn release_lease_for(
        &mut self,
        session_id: i64,
        path: &str,
        reason: &str,
    ) -> Result<Vec<i64>, BrokerError> {
        let now = now_ms();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let ids =
            record_lease_releases_in_tx(&tx, session_id, Some(path), None, now, reason, true)?;
        tx.execute(
            "UPDATE leases SET released_at = ?3
             WHERE session_id = ?1 AND path = ?2 AND released_at IS NULL",
            params![session_id, path, now],
        )?;
        tx.commit()?;
        Ok(ids)
    }

    /// Release every unreleased lease kind held by `session_id` on `path`.
    /// This path-wide helper is retained for internal lifecycle operations.
    pub fn release_lease(&mut self, session_id: i64, path: &str) -> Result<(), BrokerError> {
        let now = now_ms();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        record_lease_releases_in_tx(
            &tx,
            session_id,
            Some(path),
            None,
            now,
            "lease_released",
            true,
        )?;
        tx.execute(
            "UPDATE leases SET released_at = ?3
             WHERE session_id = ?1 AND path = ?2 AND released_at IS NULL",
            params![session_id, path, now],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Release every unreleased implicit (diff-derived) lease of the closed
    /// session `session_id`, recording each release with `reason`; explicit
    /// claims are left as they are. Returns how many were released. A
    /// closed session edits nothing, so its diff-derived leases describe no
    /// intent (`finish` releases them in the transaction that closes it).
    pub(crate) fn release_implicit_leases_of_closed_session(
        &mut self,
        session_id: i64,
        reason: &str,
    ) -> Result<usize, BrokerError> {
        let now = now_ms();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let closed: bool = tx.query_row(
            "SELECT cleanup_state != 'open' FROM sessions WHERE id = ?1",
            params![session_id],
            |row| row.get(0),
        )?;
        if !closed {
            return Ok(0);
        }
        let ids = record_lease_releases_in_tx(
            &tx,
            session_id,
            None,
            Some("implicit"),
            now,
            reason,
            true,
        )?;
        tx.execute(
            "UPDATE leases SET released_at = ?2
             WHERE session_id = ?1 AND kind = 'implicit' AND released_at IS NULL",
            params![session_id, now],
        )?;
        tx.commit()?;
        Ok(ids.len())
    }

    /// Release every unreleased lease of the closed session `session_id`,
    /// implicit and explicit, recording each release with `reason`. The
    /// retirement deadline uses it: a closed session edits nothing, so a
    /// claim it still holds three days after the close only keeps its
    /// checkout on disk. Returns how many were released.
    pub(crate) fn release_all_leases_of_closed_session(
        &mut self,
        session_id: i64,
        reason: &str,
    ) -> Result<usize, BrokerError> {
        let now = now_ms();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let closed: bool = tx.query_row(
            "SELECT cleanup_state != 'open' FROM sessions WHERE id = ?1",
            params![session_id],
            |row| row.get(0),
        )?;
        if !closed {
            return Ok(0);
        }
        let ids = record_lease_releases_in_tx(&tx, session_id, None, None, now, reason, true)?;
        tx.execute(
            "UPDATE leases SET released_at = ?2
             WHERE session_id = ?1 AND released_at IS NULL",
            params![session_id, now],
        )?;
        tx.commit()?;
        Ok(ids.len())
    }

    /// Release only `session_id`'s explicit claim on exactly `path`.
    /// Implicit diff-derived lease rows are left unchanged.
    pub(crate) fn release_explicit_lease(
        &mut self,
        session_id: i64,
        path: &str,
    ) -> Result<(), BrokerError> {
        let now = now_ms();
        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE leases SET released_at = ?3
             WHERE session_id = ?1 AND path = ?2
               AND kind = 'explicit' AND released_at IS NULL",
            params![session_id, path, now],
        )?;
        insert_event(
            &tx,
            now,
            crate::events::LEASE_RELEASED,
            Some(session_id),
            Some(&crate::events::lease_path_payload(path)),
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Live leases across all live sessions: unreleased, unexpired, and
    /// belonging to a session that is not cleaned/exited. Overlap detection
    /// (Phase 3) is computed over this set.
    /// Record the targets a session says it will work on.
    ///
    /// Idempotent per (session, kind, value): re-recording a target keeps the
    /// first row and upgrades its operation when the new one is stated, so a
    /// derived `unknown` never overwrites an operator's declaration.
    pub fn record_session_scopes(
        &mut self,
        session_id: i64,
        scopes: &[(
            crate::ScopeKind,
            String,
            crate::ScopeOperation,
            crate::ScopeSource,
        )],
    ) -> Result<usize, BrokerError> {
        let now = now_ms();
        let tx = self.conn.transaction()?;
        let mut written = 0usize;
        for (kind, value, operation, source) in scopes {
            written += tx.execute(
                "INSERT INTO session_scopes
                     (session_id, kind, value, operation, source, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT (session_id, kind, value) DO UPDATE SET
                     operation = CASE
                         WHEN excluded.operation = 'unknown' THEN session_scopes.operation
                         ELSE excluded.operation
                     END,
                     source = CASE
                         WHEN excluded.operation = 'unknown' THEN session_scopes.source
                         ELSE excluded.source
                     END,
                     released_at = NULL",
                rusqlite::params![
                    session_id,
                    kind.as_str(),
                    value,
                    operation.as_str(),
                    source.as_str(),
                    now
                ],
            )?;
        }
        tx.commit()?;
        Ok(written)
    }

    /// Declared scopes for every session that is still live.
    ///
    /// Scoped to live sessions by the same allow-list `active_leases` uses.
    /// A finished session's declaration is history, not a claim on anything,
    /// and an allow-list keeps a status added later out until someone decides
    /// it belongs -- a deny-list would silently admit it.
    pub fn active_session_scopes(&self) -> Result<Vec<crate::SessionScope>, BrokerError> {
        let mut stmt = self.conn.prepare(
            "SELECT s.id, s.session_id, s.kind, s.value, s.operation, s.source,
                    s.created_at, s.released_at
               FROM session_scopes s
               JOIN sessions ON sessions.id = s.session_id
              WHERE s.released_at IS NULL
                AND sessions.status IN ('active', 'idle', 'stale')
              ORDER BY s.kind, s.value, s.session_id",
        )?;
        let rows = stmt
            .query_map([], |row| {
                Ok(crate::SessionScope {
                    id: row.get(0)?,
                    session_id: row.get(1)?,
                    kind: crate::ScopeKind::parse(&row.get::<_, String>(2)?)
                        .unwrap_or(crate::ScopeKind::Symbol),
                    value: row.get(3)?,
                    operation: crate::ScopeOperation::parse(&row.get::<_, String>(4)?)
                        .unwrap_or(crate::ScopeOperation::Unknown),
                    source: crate::ScopeSource::parse(&row.get::<_, String>(5)?)
                        .unwrap_or(crate::ScopeSource::Derived),
                    created_at: row.get(6)?,
                    released_at: row.get(7)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Open ownership claims whose holder is still a live session, by name.
    ///
    /// The same allow-list as [`Self::active_session_scopes`]: a finished
    /// session's claim is history and stops counting when the session closes,
    /// without a write on the finish path.
    pub fn active_ownership_claims(&self) -> Result<Vec<crate::OwnershipClaim>, BrokerError> {
        let mut stmt = self.conn.prepare(
            "SELECT c.id, c.name, c.session_id, c.purpose, c.claimed_at,
                    c.taken_over_from
               FROM ownership_claims c
               JOIN sessions ON sessions.id = c.session_id
              WHERE c.released_at IS NULL
                AND sessions.status IN ('active', 'idle', 'stale')
              ORDER BY c.name",
        )?;
        let rows = stmt
            .query_map([], |row| {
                Ok(crate::OwnershipClaim {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    session_id: row.get(2)?,
                    purpose: row.get(3)?,
                    claimed_at: row.get(4)?,
                    taken_over_from: row.get(5)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Record `session_id` as the holder of `name`.
    ///
    /// In one transaction: close the open row of a holder that is no longer
    /// live, or of `replacing` (a takeover the caller already judged safe),
    /// then insert. A live holder the caller did not name survives the update,
    /// so the insert hits the one-open-claim index and the claim fails rather
    /// than silently taking a name someone else just took.
    pub fn take_ownership_claim(
        &mut self,
        name: &str,
        session_id: i64,
        purpose: &str,
        replacing: Option<i64>,
        at_ms: i64,
    ) -> Result<bool, BrokerError> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE ownership_claims
                SET released_at = ?2,
                    released_reason = CASE WHEN session_id = ?3 THEN 'taken_over'
                                           ELSE 'holder_closed' END
              WHERE name = ?1 AND released_at IS NULL AND session_id != ?4
                AND (session_id = ?3 OR session_id NOT IN
                     (SELECT id FROM sessions WHERE status IN ('active', 'idle', 'stale')))",
            rusqlite::params![name, at_ms, replacing, session_id],
        )?;
        let updated = tx.execute(
            "UPDATE ownership_claims SET purpose = ?3
              WHERE name = ?1 AND session_id = ?2 AND released_at IS NULL",
            rusqlite::params![name, session_id, purpose],
        )?;
        let inserted = if updated == 0 {
            match tx.execute(
                "INSERT INTO ownership_claims
                     (name, session_id, purpose, claimed_at, taken_over_from)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                rusqlite::params![name, session_id, purpose, at_ms, replacing],
            ) {
                Ok(_) => true,
                Err(rusqlite::Error::SqliteFailure(error, _))
                    if error.code == rusqlite::ErrorCode::ConstraintViolation =>
                {
                    return Ok(false);
                }
                Err(error) => return Err(error.into()),
            }
        } else {
            false
        };
        tx.commit()?;
        Ok(inserted || updated > 0)
    }

    /// Close `session_id`'s open claim on `name`; false when it held none.
    pub fn release_ownership_claim(
        &mut self,
        name: &str,
        session_id: i64,
        at_ms: i64,
    ) -> Result<bool, BrokerError> {
        let changed = self.conn.execute(
            "UPDATE ownership_claims SET released_at = ?3, released_reason = 'released'
              WHERE name = ?1 AND session_id = ?2 AND released_at IS NULL",
            rusqlite::params![name, session_id, at_ms],
        )?;
        Ok(changed > 0)
    }

    /// The most recent coordinated operation a session ran: when it last
    /// changed and the reason it was authorized with. "Last activity" for a
    /// release driver is its last push, merge or tag, which hook-driven
    /// activity does not always see.
    pub fn latest_coordinated_operation(
        &self,
        session_id: i64,
    ) -> Result<Option<(i64, Option<String>)>, BrokerError> {
        let row = self
            .conn
            .query_row(
                "SELECT updated_at, authorization_reason FROM coordinated_operations
                  WHERE session_id = ?1 ORDER BY id DESC LIMIT 1",
                [session_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        Ok(row)
    }

    pub fn active_leases(&self) -> Result<Vec<Lease>, BrokerError> {
        self.active_leases_at(now_ms())
    }

    /// Live leases at one caller-supplied snapshot time. Read-only exports use
    /// this so lease state and conflict classification share one time boundary.
    pub fn active_leases_at(&self, now: i64) -> Result<Vec<Lease>, BrokerError> {
        let mut stmt = self.conn.prepare(&format!(
            "{LEASE_SELECT}
             WHERE released_at IS NULL
               AND (expires_at IS NULL OR expires_at > ?1)
               AND session_id IN
                   (SELECT id FROM sessions WHERE status IN ('active', 'idle', 'stale'))
             ORDER BY id"
        ))?;
        let rows = stmt.query_map([now], lease_from_row)?;
        let mut leases = Vec::new();
        for row in rows {
            leases.push(row??);
        }
        Ok(leases)
    }

    /// Recorded peer leases overlapping this session's live leases.
    /// Only while this session is live; otherwise nothing overlaps.
    /// These are advisory observations, not a fresh worktree inspection.
    ///
    /// Two leases overlap when their paths are equal, or one is a directory
    /// lease (ending in `/`) that is a prefix of the other. Rows are distinct
    /// and ordered by peer session, own path, peer path.
    ///
    /// Each own path is looked up through the live-lease path index: its exact
    /// path, every directory prefix of it ending in `/` (a peer directory
    /// lease covering it) and, for a directory lease, the half-open range of
    /// paths it prefixes. Joining every live lease against every own lease
    /// instead scanned all live leases of the repository on each call, which
    /// on a repository with thousands of live leases cost most of a session
    /// status view.
    pub(crate) fn session_peer_lease_overlaps(
        &self,
        session_id: i64,
        now: i64,
    ) -> Result<Vec<(i64, String, String)>, BrokerError> {
        let mine = {
            let _span = crate::phase_telemetry::span("peer_view_own_leases");
            let mut stmt = self.conn.prepare(SESSION_OWN_LIVE_LEASE_PATHS_SQL)?;
            let rows = stmt.query_map(rusqlite::params![session_id, now], |row| row.get(0))?;
            rows.collect::<Result<Vec<String>, _>>()?
        };
        let _span = crate::phase_telemetry::span("peer_view_lease_overlaps");
        let mut exact = self.conn.prepare(PEER_LIVE_LEASES_AT_PATH_SQL)?;
        let mut range = self.conn.prepare(PEER_LIVE_LEASES_IN_PATH_RANGE_SQL)?;
        let mut overlaps = std::collections::BTreeSet::new();
        fn collect(
            statement: &mut rusqlite::Statement<'_>,
            params: impl rusqlite::Params,
            own: &str,
            overlaps: &mut std::collections::BTreeSet<(i64, String, String)>,
        ) -> Result<(), BrokerError> {
            let rows = statement.query_map(params, |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })?;
            for row in rows {
                let (peer_id, peer_path) = row?;
                overlaps.insert((peer_id, own.to_string(), peer_path));
            }
            Ok(())
        }
        for own in &mine {
            // The same path.
            collect(
                &mut exact,
                rusqlite::params![own, session_id, now],
                own,
                &mut overlaps,
            )?;
            // Peer directory leases that prefix this path (the whole path
            // too, when it is itself a directory lease; the set drops the
            // repeat).
            for (index, byte) in own.bytes().enumerate() {
                if byte == b'/' {
                    collect(
                        &mut exact,
                        rusqlite::params![&own[..=index], session_id, now],
                        own,
                        &mut overlaps,
                    )?;
                }
            }
            // Peer leases this directory lease prefixes: every path starting
            // with `dir/` sorts in [`dir/`, `dir0`), because `0` follows `/`,
            // and nothing else does.
            if let Some(directory) = own.strip_suffix('/') {
                collect(
                    &mut range,
                    rusqlite::params![own, format!("{directory}0"), session_id, now],
                    own,
                    &mut overlaps,
                )?;
            }
        }
        Ok(overlaps.into_iter().collect())
    }

    /// Declared peer scopes matching a scope of this session.
    pub(crate) fn session_peer_scopes(
        &self,
        session_id: i64,
    ) -> Result<Vec<(i64, String, String)>, BrokerError> {
        let mut stmt = self.conn.prepare(
            "SELECT DISTINCT peer.session_id, mine.kind, mine.value
             FROM session_scopes mine JOIN session_scopes peer
               ON peer.kind = mine.kind AND peer.value = mine.value AND peer.session_id <> mine.session_id
             JOIN sessions peer_session ON peer_session.id = peer.session_id
             JOIN sessions own_session ON own_session.id = mine.session_id
             WHERE mine.session_id = ?1 AND mine.released_at IS NULL AND peer.released_at IS NULL
               AND own_session.status IN ('active', 'idle', 'stale')
               AND peer_session.status IN ('active', 'idle', 'stale')
             ORDER BY peer.session_id, mine.kind, mine.value"
        )?;
        let rows = stmt.query_map([session_id], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// Live leases held by sessions named in this session's release requests.
    pub(crate) fn active_leases_for_release_session(
        &self,
        session_id: i64,
        now: i64,
    ) -> Result<Vec<Lease>, BrokerError> {
        let mut stmt = self.conn.prepare(&format!(
            "{LEASE_SELECT} WHERE released_at IS NULL
               AND (expires_at IS NULL OR expires_at > ?1)
               AND session_id IN (SELECT id FROM sessions WHERE status IN ('active', 'idle', 'stale'))
               AND session_id IN (
                   SELECT CASE WHEN json_valid(payload_json)
                       THEN json_extract(payload_json, '$.holder_session_id') END
                   FROM events WHERE kind = ?2 AND CASE WHEN json_valid(payload_json)
                       THEN json_extract(payload_json, '$.requester_session_id') = ?3
                         OR json_extract(payload_json, '$.holder_session_id') = ?3
                       ELSE 0 END
               ) ORDER BY id"
        ))?;
        let rows = stmt.query_map(
            rusqlite::params![now, crate::events::LEASE_RELEASE_REQUESTED, session_id],
            lease_from_row,
        )?;
        let mut leases = Vec::new();
        for row in rows {
            leases.push(row??);
        }
        Ok(leases)
    }

    /// Every lease row recorded for one session, regardless of session or
    /// lease state — introspection for tests and doctor-style audits.
    pub fn session_leases(&self, session_id: i64) -> Result<Vec<Lease>, BrokerError> {
        let mut stmt = self
            .conn
            .prepare(&format!("{LEASE_SELECT} WHERE session_id = ?1 ORDER BY id"))?;
        let rows = stmt.query_map([session_id], lease_from_row)?;
        let mut leases = Vec::new();
        for row in rows {
            leases.push(row??);
        }
        Ok(leases)
    }

    /// Retention sweep for databases written before leases were purged on
    /// clean: drop lease rows whose session is already `cleaned`. Returns
    /// the number removed. Steady-state this is a no-op because
    /// [`Self::set_session_status`] now purges in the same transaction.
    pub fn purge_leases_of_cleaned_sessions(&mut self) -> Result<usize, BrokerError> {
        let removed = self.conn.execute(
            "DELETE FROM leases WHERE session_id IN
                 (SELECT id FROM sessions WHERE status = 'cleaned')",
            [],
        )?;
        Ok(removed)
    }

    // ── gates ─────────────────────────────────────────────────────────

    /// Sync the gate-definition snapshot from parsed `gates.toml` content.
    pub fn upsert_gate(&mut self, gate: &GateDef) -> Result<(), BrokerError> {
        self.conn.execute(
            "INSERT INTO gates (name, command, cost_tier, triggers_json, resources_json,
                                resource_ttl_seconds, resource_wait_seconds,
                                managed_cache_json, definition_hash, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT (name) DO UPDATE SET command = excluded.command,
                                              cost_tier = excluded.cost_tier,
                                              triggers_json = excluded.triggers_json,
                                              resources_json = excluded.resources_json,
                                              resource_ttl_seconds = excluded.resource_ttl_seconds,
                                              resource_wait_seconds = excluded.resource_wait_seconds,
                                              managed_cache_json = excluded.managed_cache_json,
                                              definition_hash = excluded.definition_hash,
                                              updated_at = excluded.updated_at",
            params![
                gate.name,
                gate.command,
                gate.cost_tier,
                gate.triggers_json,
                gate.resources_json,
                gate.resource_ttl_seconds,
                gate.resource_wait_seconds,
                gate.managed_cache_json,
                gate.definition_hash,
                now_ms()
            ],
        )?;
        Ok(())
    }

    pub fn gates(&self) -> Result<Vec<GateDef>, BrokerError> {
        let mut stmt = self.conn.prepare(
            "SELECT name, command, cost_tier, triggers_json, resources_json,
                    resource_ttl_seconds, resource_wait_seconds, managed_cache_json,
                    definition_hash, updated_at
             FROM gates ORDER BY cost_tier, name",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(GateDef {
                name: row.get(0)?,
                command: row.get(1)?,
                cost_tier: row.get(2)?,
                triggers_json: row.get(3)?,
                resources_json: row.get(4)?,
                resource_ttl_seconds: row.get(5)?,
                resource_wait_seconds: row.get(6)?,
                managed_cache_json: row.get(7)?,
                definition_hash: row.get(8)?,
                updated_at: row.get(9)?,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// Record a gate run; emits `gate.<status>` in the same transaction.
    /// The machine environment is left unrecorded (NULL): use
    /// [`Self::record_gate_result_with_environment`] for an executed run.
    pub fn record_gate_result(&mut self, result: &NewGateResult) -> Result<i64, BrokerError> {
        self.record_gate_result_with_environment(result, &GateEnvironment::default())
    }

    /// Record a gate run together with the machine conditions it ran under.
    pub fn record_gate_result_with_environment(
        &mut self,
        result: &NewGateResult,
        environment: &GateEnvironment,
    ) -> Result<i64, BrokerError> {
        self.record_gate_result_with_execution_profile(result, environment, None)
    }

    /// Record an executed gate result with the profile used by the cache key.
    /// A missing profile is preserved as NULL and can never satisfy the
    /// execution-profile cache lookup.
    pub fn record_gate_result_with_execution_profile(
        &mut self,
        result: &NewGateResult,
        environment: &GateEnvironment,
        cache_provenance: Option<&crate::GateCacheProvenance>,
    ) -> Result<i64, BrokerError> {
        self.record_gate_result_with_execution_profile_and_cache_bypass(
            result,
            environment,
            cache_provenance,
            None,
        )
    }

    /// Record a gate result and, when requested, atomically keep that result
    /// out of the reusable verdict cache.
    pub fn record_gate_result_with_execution_profile_and_cache_bypass(
        &mut self,
        result: &NewGateResult,
        environment: &GateEnvironment,
        cache_provenance: Option<&crate::GateCacheProvenance>,
        cache_bypass_reason: Option<&str>,
    ) -> Result<i64, BrokerError> {
        let now = now_ms();
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO gate_results (gate_name, tree_hash, definition_hash, status,
                                       failure_class, exit_code, duration_ms, log_path,
                                       session_id, created_at, wait_duration_ms,
                                       first_output_ms, output_bytes, load_avg_1m_start,
                                       load_avg_1m_end, cpu_count, free_disk_bytes_start,
                                       execution_profile_hash)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15,
                     ?16, ?17, ?18)",
            params![
                result.gate_name,
                result.tree_hash,
                result.definition_hash,
                result.status.as_str(),
                result.failure_class.map(|class| class.as_str()),
                result.exit_code,
                result.duration_ms,
                result.log_path,
                result.session_id,
                now,
                result.wait_duration_ms,
                result.first_output_ms,
                result.output_bytes,
                environment.load_avg_1m_start,
                environment.load_avg_1m_end,
                environment.cpu_count,
                environment.free_disk_bytes_start,
                cache_provenance
                    .and_then(|provenance| provenance.execution_profile_digest.as_deref()),
            ],
        )?;
        let id = tx.last_insert_rowid();
        insert_event(
            &tx,
            now,
            &format!("gate.{}", result.status.as_str()),
            result.session_id,
            Some(&crate::events::gate_result_payload(
                &result.gate_name,
                &result.tree_hash,
                result.failure_class,
                id,
                cache_provenance,
            )),
        )?;
        if let Some(reason) = cache_bypass_reason {
            debug_assert_eq!(result.status, GateStatus::Fail);
            debug_assert_eq!(result.failure_class, Some(GateFailureClass::TestFailure));
            tx.execute(
                "UPDATE gate_results
                 SET cleared_at = ?1, cleared_reason = ?2
                 WHERE id = ?3",
                params![now, reason, id],
            )?;
        }
        tx.commit()?;
        Ok(id)
    }
}

// The repository-aware mutable open is the enrollment boundary, including
// callers that use BrokerStore directly. Resolve gate scope before reaching
// this helper; enroll before SQLite can create or migrate any file.
fn enroll_repository_graph_fence(repo_root: &Path) -> Result<(), BrokerError> {
    let enroll = || -> std::io::Result<()> {
        let root = repo_root.canonicalize()?;
        for (depth, ancestor) in root.ancestors().enumerate() {
            if depth >= 256 {
                return Err(std::io::Error::other(
                    "Git metadata search exceeds component budget",
                ));
            }
            let git = ancestor.join(".git");
            match std::fs::symlink_metadata(&git) {
                Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {
                    return aethyme_graph_storage::mark_broker_managed_graph(&git);
                }
                Ok(_) => {
                    let common =
                        crate::git::with_git_deadline(std::time::Duration::from_secs(1), || {
                            crate::git::GitRepo::discover(&root)?.git_common_dir()
                        })
                        .map_err(std::io::Error::other)?;
                    return aethyme_graph_storage::mark_broker_managed_graph(&common);
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        // Explicit repository-less stores remain useful for isolated ledgers.
        // They have no Git canonical graph publication namespace to enroll.
        Ok(())
    };
    enroll().map_err(|source| BrokerError::Io {
        path: repo_root.to_path_buf(),
        source,
    })
}

#[cfg(test)]
mod graph_fence_tests {
    use super::*;
    #[cfg(unix)]
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

    fn init_git_root(root: &Path) {
        std::fs::create_dir_all(root).unwrap();
        let output = std::process::Command::new("git")
            .args(["init", "--quiet"])
            .current_dir(root)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git init failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn direct_mutable_store_with_external_database_enrolls_before_creation() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap().join("repo");
        init_git_root(&root);
        let database = temp.path().join("external/broker.db");
        std::fs::create_dir_all(database.parent().unwrap()).unwrap();
        let store = BrokerStore::open_repository_path(&root, &database).unwrap();
        assert!(database.is_file());
        assert!(!root.join(crate::BROKER_DB_RELPATH).exists());
        let marker = root
            .join(".git")
            .join(aethyme_graph_storage::write_guard::BROKER_MANAGED_GRAPH_MARKER);
        assert!(marker.is_file());
        assert!(aethyme_graph_storage::write_index_shard(&root, "fixture", &[]).is_err());
        assert!(!root.join(".aethyme").exists());
        drop(store);
    }

    #[cfg(unix)]
    #[test]
    fn incomplete_uuid_marker_refusal_precedes_graph_fence_and_sqlite_sidecars() {
        use std::io::Write as _;

        fn entries(directory: &Path) -> Vec<String> {
            let mut names: Vec<_> = std::fs::read_dir(directory)
                .unwrap()
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            names
        }

        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap().join("repo");
        init_git_root(&root);
        let database = root.join(crate::BROKER_DB_RELPATH);
        std::fs::create_dir_all(database.parent().unwrap()).unwrap();
        drop(BrokerStore::open(&database).unwrap());

        let git_dir = root.join(".git");
        let graph_marker =
            git_dir.join(aethyme_graph_storage::write_guard::BROKER_MANAGED_GRAPH_MARKER);
        let uuid_temp =
            git_dir.join(".aethyme-repository-uuid.0123456789abcdef0123456789abcdef.tmp");
        let uuid_bytes = b"AETHYME-REPO-UUID-V1\nf47ac10b-58cc-4372-a567-0e02b2c3d479\n";
        let mut marker = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&uuid_temp)
            .unwrap();
        marker.write_all(uuid_bytes).unwrap();
        marker.sync_all().unwrap();
        drop(marker);

        let git_entries_before = entries(&git_dir);
        let db_entries_before = entries(database.parent().unwrap());
        let database_before = std::fs::read(&database).unwrap();
        assert!(!graph_marker.exists());
        assert!(!database_before.is_empty());

        let error = match BrokerStore::open_current_repository_path(&root, &database) {
            Err(error) => error,
            Ok(_) => panic!("incomplete repository UUID marker must refuse current open"),
        };
        assert!(
            error
                .to_string()
                .contains("repository UUID marker publication is incomplete"),
            "unexpected refusal: {error}"
        );

        assert!(
            !graph_marker.exists(),
            "refusal must not enroll a graph fence"
        );
        assert_eq!(entries(&git_dir), git_entries_before);
        assert_eq!(entries(database.parent().unwrap()), db_entries_before);
        assert_eq!(std::fs::read(&database).unwrap(), database_before);
        assert_eq!(std::fs::read(&uuid_temp).unwrap(), uuid_bytes);
        for suffix in ["-wal", "-shm"] {
            let sidecar = database.with_file_name(format!(
                "{}{suffix}",
                database.file_name().unwrap().to_string_lossy()
            ));
            assert!(
                !sidecar.exists(),
                "refusal created SQLite sidecar {}",
                sidecar.display()
            );
        }
    }

    #[test]
    fn nested_repository_path_with_external_database_cannot_bypass_graph_fence() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap().join("repo");
        init_git_root(&root);
        let nested = root.join("nested/output");
        std::fs::create_dir_all(&nested).unwrap();
        let database = temp.path().join("external/broker.db");
        std::fs::create_dir_all(database.parent().unwrap()).unwrap();
        let store = BrokerStore::open_repository_path(&nested, &database).unwrap();
        assert!(database.is_file());
        assert!(
            root.join(".git")
                .join(aethyme_graph_storage::write_guard::BROKER_MANAGED_GRAPH_MARKER)
                .is_file()
        );
        assert!(aethyme_graph_storage::write_index_shard(&nested, "fixture", &[]).is_err());
        assert!(!nested.join(".aethyme").exists());
        drop(store);
    }

    #[test]
    fn independent_repositories_get_scoped_rows_in_one_shared_legacy_database() {
        let temp = tempfile::tempdir().unwrap();
        let temp_root = temp.path().canonicalize().unwrap();
        let repo_a = temp_root.join("repo-a");
        let repo_b = temp_root.join("repo-b");
        init_git_root(&repo_a);
        init_git_root(&repo_b);
        let database = temp_root.join("shared/broker.db");
        std::fs::create_dir_all(database.parent().unwrap()).unwrap();

        // Seed the documented legacy open path before attaching the first repo.
        drop(BrokerStore::open(&database).unwrap());
        let mut repo_a_store = BrokerStore::open_repository_path(&repo_a, &database).unwrap();
        let repo_a_unbound = repo_a_store.repository_worktree_binding().unwrap();
        assert_eq!(
            repo_a_unbound.repository_root.as_deref(),
            Some(repo_a.as_path())
        );
        assert_eq!(
            repo_a_unbound.state,
            super::super::repository_binding::RepositoryWorktreeBindingState::LegacyUnbound
        );
        repo_a_store
            .conn
            .execute(
                "INSERT INTO events (schema_version, ts, kind, payload_json) VALUES (?1, 1, 'fixture.preserved', '{}')",
                [crate::schema::EVENTS_SCHEMA_VERSION],
            )
            .unwrap();
        std::fs::set_permissions(&database, std::fs::Permissions::from_mode(0o644)).unwrap();
        let scope = repo_a_store.binding_scope.as_ref().unwrap();
        let digest = "c3".repeat(32);
        let confirmation = super::super::repository_binding::LegacyRepositoryRootConfirmation {
            repository_root: scope.repository_root.clone(),
            git_common_dir: scope.git_common_dir.clone(),
            repository_key: scope.repository_key.clone(),
            broker_db_path: scope.broker_db_path.clone(),
            worktree_root: repo_a.join(".worktrees"),
            layout: super::super::repository_binding::RepositoryWorktreeRootLayout::DirectRoot,
            source: crate::broker::WorktreeRootSource::RepositoryFallback,
            plan_digest: digest.clone(),
            confirmed_digest: digest,
            parent_identity_json: r#"{"device":1,"inode":2}"#.to_owned(),
            worktree_identity_json: r#"{"device":1,"inode":3}"#.to_owned(),
        };
        let repo_a_binding = repo_a_store
            .bind_legacy_repository_worktree(&confirmation)
            .unwrap();
        assert_eq!(
            repo_a_binding.state,
            super::super::repository_binding::RepositoryWorktreeBindingState::Bound
        );
        assert!(repo_a_binding.repository_uuid.is_some());
        drop(repo_a_store);

        let repo_b_store = BrokerStore::open_repository_path(&repo_b, &database).unwrap();
        let repo_b_binding = repo_b_store.repository_worktree_binding().unwrap();
        assert_eq!(
            repo_b_binding.repository_root.as_deref(),
            Some(repo_b.as_path())
        );
        assert_eq!(
            repo_b_binding.state,
            super::super::repository_binding::RepositoryWorktreeBindingState::LegacyUnbound
        );
        assert_ne!(repo_a_binding.binding_id, repo_b_binding.binding_id);

        let (binding_count, ledger_count): (i64, i64) = repo_b_store
            .conn
            .query_row(
                "SELECT (SELECT count(*) FROM repository_worktree_binding),
                        (SELECT count(*) FROM events WHERE kind = 'fixture.preserved')",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(binding_count, 2);
        assert_eq!(
            ledger_count, 1,
            "registering repo B must preserve repo A's ledger"
        );
        drop(repo_b_store);

        let reopened_repo_a = BrokerStore::open_repository_path(&repo_a, &database).unwrap();
        let reopened_binding = reopened_repo_a.repository_worktree_binding().unwrap();
        assert_eq!(reopened_binding.binding_id, repo_a_binding.binding_id);
        assert_eq!(
            reopened_binding.state,
            super::super::repository_binding::RepositoryWorktreeBindingState::Bound
        );
    }

    #[cfg(unix)]
    #[test]
    fn nested_and_linked_worktree_paths_resolve_to_one_repository_binding() {
        let temp = tempfile::tempdir().unwrap();
        let temp_root = temp.path().canonicalize().unwrap();
        let root = temp_root.join("main-repository");
        init_git_root(&root);
        let commit = std::process::Command::new("git")
            .args([
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "--allow-empty",
                "-m",
                "fixture",
            ])
            .current_dir(&root)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .unwrap();
        assert!(
            commit.status.success(),
            "fixture commit failed: {}",
            String::from_utf8_lossy(&commit.stderr)
        );
        let linked = temp_root.join("linked-worktree");
        let worktree = std::process::Command::new("git")
            .args(["worktree", "add", "--quiet", "--detach"])
            .arg(&linked)
            .arg("HEAD")
            .current_dir(&root)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .unwrap();
        assert!(
            worktree.status.success(),
            "fixture worktree failed: {}",
            String::from_utf8_lossy(&worktree.stderr)
        );
        let nested = root.join("nested/source");
        std::fs::create_dir_all(&nested).unwrap();
        let database = temp_root.join("shared/broker.db");
        std::fs::create_dir_all(database.parent().unwrap()).unwrap();

        let main_store = BrokerStore::open_repository_path(&root, &database).unwrap();
        let main_binding = main_store.repository_worktree_binding().unwrap();
        let nested_store = BrokerStore::open_repository_path(&nested, &database).unwrap();
        let nested_binding = nested_store.repository_worktree_binding().unwrap();
        let linked_store = BrokerStore::open_repository_path(&linked, &database).unwrap();
        let linked_binding = linked_store.repository_worktree_binding().unwrap();

        assert_eq!(main_binding.binding_id, nested_binding.binding_id);
        assert_eq!(main_binding.binding_id, linked_binding.binding_id);
        assert_eq!(
            main_binding.repository_root.as_deref(),
            Some(root.as_path())
        );
        assert_eq!(
            linked_binding.repository_root.as_deref(),
            Some(root.as_path())
        );
        let count: i64 = linked_store
            .conn
            .query_row(
                "SELECT count(*) FROM repository_worktree_binding",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            count, 1,
            "a linked checkout must reuse its owning repository row"
        );
    }

    #[test]
    fn failed_enrollment_leaves_external_database_absent() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap().join("repo");
        init_git_root(&root);
        let marker = root
            .join(".git")
            .join(aethyme_graph_storage::write_guard::BROKER_MANAGED_GRAPH_MARKER);
        std::fs::create_dir(marker).unwrap();
        let database = temp.path().join("external/broker.db");
        assert!(BrokerStore::open_repository_path(&root, &database).is_err());
        assert!(!database.exists());
        assert!(!database.parent().unwrap().exists());
    }
}

#[cfg(test)]
mod abandoned_close_cas_tests {
    use super::*;

    fn store_with_session() -> (tempfile::TempDir, BrokerStore, Session) {
        let owner = tempfile::tempdir().unwrap();
        let root = owner.path().join("repository");
        std::fs::create_dir_all(&root).unwrap();
        let output = std::process::Command::new("git")
            .args(["init", "--quiet", "-b", "main"])
            .current_dir(&root)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git init failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let mut store = BrokerStore::open_in_repo(&root).unwrap();
        let session = store
            .register_session(&NewSession {
                worktree_path: root.join("missing-worktree").to_string_lossy().into_owned(),
                branch: "agent/abandonment-cas".into(),
                origin: SessionOrigin::Adopted,
                task: Some("abandonment CAS fixture".into()),
                diff_base: None,
                adoption_base: None,
                adopted_head: None,
                repository_contract: None,
                pid: None,
                command: None,
                log_path: None,
                agent_identity: None,
            })
            .unwrap();
        (owner, store, session)
    }

    #[test]
    fn repeated_duplicate_close_emits_one_intervention_with_a_terminal_session() {
        let (_owner, mut store, session) = store_with_session();
        for _ in 0..2 {
            store
                .set_session_status_with_cleanup_and_duplicate(
                    session.id,
                    SessionStatus::Closed,
                    None,
                    None,
                    false,
                    Some(71),
                )
                .unwrap();
        }
        assert_eq!(
            store.session(session.id).unwrap().cleanup_state,
            SessionCleanupState::Closed
        );
        let events = store
            .events_after_filtered(0, 10, Some(crate::events::DUPLICATE_WORK_AVOIDED))
            .unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].session_id, Some(session.id));
    }

    fn assert_unclosed_without_abandoned_event(store: &BrokerStore, session_id: i64) {
        assert_eq!(
            store.session(session_id).unwrap().cleanup_state,
            SessionCleanupState::Open
        );
        let count: i64 = store
            .conn
            .query_row(
                "SELECT COUNT(*) FROM events
                 WHERE session_id = ?1 AND kind = 'session.abandoned'",
                [session_id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 0);
    }

    #[test]
    fn abandoned_close_cas_rejects_same_timestamp_activity_refresh() {
        let (_owner, mut store, observed) = store_with_session();
        store
            .touch_session_activity(observed.id, observed.last_activity_at)
            .unwrap();
        let refreshed = store.session(observed.id).unwrap();
        assert!(refreshed.updated_at > observed.updated_at);

        assert!(
            !store
                .abandon_session_if_unchanged(&observed, None, &[], now_ms(), "{}",)
                .unwrap()
        );
        assert_unclosed_without_abandoned_event(&store, observed.id);
    }

    #[test]
    fn abandoned_close_cas_rejects_intervening_holder_rebind() {
        let (_owner, mut store, observed) = store_with_session();
        store
            .append_event(
                crate::events::SESSION_HOLDER_BOUND,
                Some(observed.id),
                Some("{}"),
            )
            .unwrap();

        assert!(
            !store
                .abandon_session_if_unchanged(&observed, None, &[], now_ms(), "{}",)
                .unwrap()
        );
        assert_unclosed_without_abandoned_event(&store, observed.id);
    }

    #[test]
    fn abandoned_close_cas_defers_without_waiting_on_another_database_writer() {
        let (_owner, mut store, observed) = store_with_session();
        let writer = rusqlite::Connection::open(&store.path).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE;").unwrap();

        let started = std::time::Instant::now();
        let result = store.abandon_session_if_unchanged(&observed, None, &[], now_ms(), "{}");
        assert!(matches!(
            result,
            Err(BrokerError::SessionRetirementDatabaseBusy)
        ));
        assert!(
            started.elapsed() < std::time::Duration::from_millis(250),
            "a held database writer must defer instead of blocking the maintenance pass"
        );
        assert_unclosed_without_abandoned_event(&store, observed.id);
        // The connection waits for writers again afterwards: a write queued
        // behind a writer that commits shortly succeeds instead of failing.
        let release = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(200));
            writer.execute_batch("COMMIT;").unwrap();
        });
        store
            .append_event("test.after_deferral", Some(observed.id), Some("{}"))
            .unwrap();
        release.join().unwrap();
    }
}

#[cfg(test)]
mod peer_lease_overlap_tests {
    use super::*;

    /// The join this lookup replaced, kept as the reference it must match.
    const REFERENCE_SQL: &str = "SELECT DISTINCT peer.session_id, mine.path, peer.path
         FROM leases mine JOIN leases peer ON peer.session_id <> mine.session_id
         JOIN sessions peer_session ON peer_session.id = peer.session_id
         JOIN sessions own_session ON own_session.id = mine.session_id
         WHERE mine.session_id = ?1 AND mine.released_at IS NULL AND peer.released_at IS NULL
           AND (mine.expires_at IS NULL OR mine.expires_at > ?2)
           AND (peer.expires_at IS NULL OR peer.expires_at > ?2)
           AND own_session.status IN ('active', 'idle', 'stale')
           AND peer_session.status IN ('active', 'idle', 'stale')
           AND (mine.path = peer.path
                OR (substr(mine.path, -1) = '/' AND instr(peer.path, mine.path) = 1)
                OR (substr(peer.path, -1) = '/' AND instr(mine.path, peer.path) = 1))
         ORDER BY peer.session_id, mine.path, peer.path";

    fn store() -> (tempfile::TempDir, BrokerStore) {
        let owner = tempfile::tempdir().unwrap();
        let root = owner.path().join("repository");
        std::fs::create_dir_all(&root).unwrap();
        let output = std::process::Command::new("git")
            .args(["init", "--quiet", "-b", "main"])
            .current_dir(&root)
            .output()
            .unwrap();
        assert!(output.status.success());
        let store = BrokerStore::open_in_repo(&root).unwrap();
        (owner, store)
    }

    fn session(store: &mut BrokerStore, name: &str, status: &str) -> i64 {
        let session = store
            .register_session(&NewSession {
                worktree_path: format!("/nonexistent/{name}"),
                branch: format!("agent/{name}"),
                origin: SessionOrigin::Adopted,
                task: Some(name.into()),
                diff_base: None,
                adoption_base: None,
                adopted_head: None,
                repository_contract: None,
                pid: None,
                command: None,
                log_path: None,
                agent_identity: None,
            })
            .unwrap();
        store
            .conn
            .execute(
                "UPDATE sessions SET status = ?1 WHERE id = ?2",
                rusqlite::params![status, session.id],
            )
            .unwrap();
        session.id
    }

    fn lease(
        store: &BrokerStore,
        session_id: i64,
        path: &str,
        kind: &str,
        expires_at: Option<i64>,
        released_at: Option<i64>,
    ) {
        store
            .conn
            .execute(
                "INSERT INTO leases (session_id, path, kind, created_at, expires_at, released_at)
                 VALUES (?1, ?2, ?3, 1, ?4, ?5)",
                rusqlite::params![session_id, path, kind, expires_at, released_at],
            )
            .unwrap();
    }

    fn reference(store: &BrokerStore, session_id: i64, now: i64) -> Vec<(i64, String, String)> {
        let mut statement = store.conn.prepare(REFERENCE_SQL).unwrap();
        statement
            .query_map(rusqlite::params![session_id, now], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    #[test]
    fn indexed_lookup_matches_the_full_join_on_every_overlap_shape() {
        let (_owner, mut store) = store();
        let now = 1_000;
        let me = session(&mut store, "me", "active");
        let idle = session(&mut store, "idle-peer", "idle");
        let stale = session(&mut store, "stale-peer", "stale");
        let closed = session(&mut store, "closed-peer", "exited");
        let closed_me = session(&mut store, "closed-me", "cleaned");
        for (path, kind) in [
            ("src/", "explicit"),
            ("src/lib.rs", "implicit"),
            ("src/lib.rs", "explicit"),
            ("docs/guide.md", "implicit"),
            ("a/b/c/d.rs", "implicit"),
            ("tools", "explicit"),
            ("über/ß.rs", "implicit"),
        ] {
            lease(&store, me, path, kind, None, None);
        }
        lease(&store, me, "gone.rs", "implicit", None, Some(5));
        lease(&store, me, "expired.rs", "implicit", Some(500), None);
        for (peer, path, expires, released) in [
            (idle, "src/lib.rs", None, None),
            (idle, "src/deep/x.rs", None, None),
            (idle, "src", None, None),
            (idle, "src0", None, None),
            (idle, "srcx/y.rs", None, None),
            (idle, "a/", None, None),
            (idle, "a/b/", Some(2_000), None),
            (idle, "a/b/c", None, None),
            (idle, "a/b/c/d.rs/", None, None),
            (stale, "docs/", None, None),
            (stale, "docs/guide.md", None, None),
            (stale, "tools/", None, None),
            (stale, "tools", None, None),
            (stale, "über/", None, None),
            (stale, "gone.rs", None, None),
            (stale, "expired.rs", None, None),
            (stale, "src/released.rs", None, Some(7)),
            (stale, "src/expired.rs", Some(999), None),
            (closed, "src/lib.rs", None, None),
            (closed_me, "src/", None, None),
        ] {
            lease(&store, peer, path, "implicit", expires, released);
        }
        lease(&store, closed_me, "src/lib.rs", "explicit", None, None);

        for session_id in [me, idle, stale, closed, closed_me] {
            let expected = reference(&store, session_id, now);
            assert_eq!(
                store.session_peer_lease_overlaps(session_id, now).unwrap(),
                expected,
                "session {session_id}"
            );
        }
        assert!(
            !reference(&store, me, now).is_empty()
                && !reference(&store, idle, now).is_empty()
                && reference(&store, closed_me, now).is_empty(),
            "the fixture exercises both overlaps and a closed session"
        );
    }

    /// The join scanned every live lease of the repository on each call;
    /// each lookup must instead search the live-lease path index.
    #[test]
    fn peer_lookups_search_the_path_index_instead_of_scanning_leases() {
        let (_owner, store) = store();
        for (sql, params) in [
            (PEER_LIVE_LEASES_AT_PATH_SQL, 3),
            (PEER_LIVE_LEASES_IN_PATH_RANGE_SQL, 4),
        ] {
            let mut statement = store
                .conn
                .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
                .unwrap();
            let values: Vec<rusqlite::types::Value> = (0..params)
                .map(|index| rusqlite::types::Value::Text(format!("p{index}")))
                .collect();
            let plan: Vec<String> = statement
                .query_map(rusqlite::params_from_iter(values.iter()), |row| {
                    row.get::<_, String>(3)
                })
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap();
            assert!(
                plan.iter()
                    .any(|step| step.starts_with("SEARCH peer USING INDEX leases_by_path")),
                "{sql}: {plan:?}"
            );
            assert!(
                !plan.iter().any(|step| step.starts_with("SCAN peer")),
                "{sql}: {plan:?}"
            );
        }
    }
}
