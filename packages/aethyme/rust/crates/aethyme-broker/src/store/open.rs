use super::*;

mod abandonment;
mod active_leases;
mod base_observations;
mod cleaned_session_pages;
mod context_and_branches;
mod current_opens;
mod finish_records;
mod finishing;
mod gate_records;
mod gate_results;
mod lease_claims;
mod lease_release;
mod open_guards;
mod open_repository;
mod open_session_pages;
mod path_opens;
mod path_sessions;
mod peer_overlaps;
mod registration;
mod repository_contracts;
mod scopes_and_claims;
mod session_counts;
mod session_lookups;
mod session_replacement;
mod session_reuse;
mod snapshot_opens;
mod spawned_registration;
mod status_changes;
mod store_checks;
mod worktree_sessions;

use base_observations::delete_session_base_observation;
use base_observations::replace_implicit_leases_in_tx;
use base_observations::write_session_base_observation;
pub(super) use open_guards::FreshDatabaseStagePermit;
use open_guards::canonical_main_root;
use open_guards::enroll_repository_graph_fence;
#[cfg(unix)]
pub(super) use open_guards::fresh_database_stage_permit;
use open_guards::session_abandonment_snapshot_matches;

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

#[cfg(test)]
pub(super) fn test_fresh_database_stage_permit() -> FreshDatabaseStagePermit {
    FreshDatabaseStagePermit { _private: () }
}

impl BrokerStore {
    #[cfg(test)]
    fn open_repository_path(repo_root: &Path, path: &Path) -> Result<Self, BrokerError> {
        Self::open_resolved_repository(canonical_main_root(repo_root)?, path)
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
    fn busy_abandonment_probe_preserves_timeout_and_releases_the_writer() {
        let (_owner, mut store, observed) = store_with_session();
        let writer = rusqlite::Connection::open(&store.path).unwrap();
        let timeout = |store: &BrokerStore| {
            store
                .conn
                .query_row("PRAGMA busy_timeout", [], |row| row.get::<_, i64>(0))
                .unwrap()
        };
        store
            .conn
            .busy_timeout(std::time::Duration::from_millis(1234))
            .unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        assert!(!store.abandonment_writer_available().unwrap());
        assert_eq!(timeout(&store), 1234);
        writer.execute_batch("ROLLBACK").unwrap();
        assert!(store.abandonment_writer_available().unwrap());
        assert_eq!(timeout(&store), 1234);
        assert!(store.conn.is_autocommit());
        writer.execute_batch("BEGIN IMMEDIATE; ROLLBACK").unwrap();
        store.conn.pragma_update(None, "query_only", true).unwrap();
        assert!(matches!(
            store.abandonment_writer_available(),
            Err(BrokerError::Sqlite(_))
        ));
        assert_eq!(timeout(&store), 1234);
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
