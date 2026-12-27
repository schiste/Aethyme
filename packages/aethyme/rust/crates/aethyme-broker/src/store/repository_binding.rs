//! Durable, fail-closed repository worktree-root binding state.
//!
//! Schema v54 creates one `legacy_unbound` row for existing databases. The
//! migration does not inspect configuration, the filesystem, or the host
//! registry. A fresh staged database may move to `fresh_unbound` only through
//! the bootstrap API below; legacy adoption requires a separately reviewed
//! digest and never moves or creates a worktree root.

use super::*;
use crate::broker::WorktreeRootSource;

mod binding_access;
mod binding_initialization;
mod binding_reads;
mod binding_states;
mod binding_types;
mod column_values;
mod field_checks;
mod fresh_reservation;
mod identity_checks;
mod legacy_binding;
mod path_codec;
mod record_checks;

use binding_access::with_durable_binding_transaction;
use binding_reads::read_repository_worktree_binding;
use binding_reads::read_repository_worktree_binding_optional;
pub(crate) use binding_states::RepositoryWorktreeBindingState;
pub(crate) use binding_states::RepositoryWorktreeRootLayout;
pub(crate) use binding_types::FreshRepositoryRootReservation;
pub(crate) use binding_types::LegacyRepositoryRootConfirmation;
pub(crate) use binding_types::RepositoryRootIdentity;
pub(crate) use binding_types::RepositoryWorktreeBinding;
pub(crate) use binding_types::RepositoryWorktreeBindingOrigin;
use column_values::current_path_encoding;
use column_values::parse_root_source;
use column_values::root_source_db_value;
use column_values::validate_hex_digest;
use field_checks::validate_absolute_path;
use field_checks::validate_bootstrap_nonce;
use field_checks::validate_identity_json;
use field_checks::validate_repository_key;
use identity_checks::ensure_fresh_identity_matches;
use identity_checks::validate_legacy_binding;
use identity_checks::validate_repository_identity;
use identity_checks::validate_reservation;
use legacy_binding::resolve_repository_binding_id;
use path_codec::decode_optional_path;
use path_codec::encode_path;
use path_codec::invalid_binding;
use record_checks::ensure_current_binding_schema;
use record_checks::ensure_state;
use record_checks::transition_error;
use record_checks::validate_binding_record;

const BINDING_RECORD_SCHEMA_VERSION: i64 = 1;

const REPOSITORY_BINDING_SCHEMA_VERSION: i64 = 54;

const MAX_IDENTITY_JSON_BYTES: usize = 4096;

const MAX_REPOSITORY_KEY_BYTES: usize = 1024;

const BOOTSTRAP_NONCE_HEX_BYTES: usize = 64;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binding_transitions_accept_current_schema_and_preserve_its_floor() {
        let directory = tempfile::tempdir().unwrap();
        let store = open_store(&directory);
        assert_eq!(
            crate::schema::current_version(&store.conn).unwrap(),
            crate::schema::SCHEMA_VERSION
        );
        assert_eq!(
            floor(&store),
            crate::schema::MIN_COMPATIBLE_SCHEMA.to_string()
        );
        ensure_current_binding_schema(&store.conn).unwrap();
        assert_eq!(
            floor(&store),
            crate::schema::MIN_COMPATIBLE_SCHEMA.to_string()
        );

        store
            .conn
            .execute(
                "UPDATE meta SET value = ?1 WHERE key = 'schema_version'",
                [REPOSITORY_BINDING_SCHEMA_VERSION - 1],
            )
            .unwrap();
        assert!(ensure_current_binding_schema(&store.conn).is_err());
        assert_eq!(
            floor(&store),
            crate::schema::MIN_COMPATIBLE_SCHEMA.to_string()
        );
    }

    #[test]
    fn binding_json_uses_documented_snake_case_enum_values() {
        let state_values = [
            (
                RepositoryWorktreeBindingState::LegacyUnbound,
                "legacy_unbound",
            ),
            (
                RepositoryWorktreeBindingState::FreshUnbound,
                "fresh_unbound",
            ),
            (
                RepositoryWorktreeBindingState::FreshReserved,
                "fresh_reserved",
            ),
            (RepositoryWorktreeBindingState::Bound, "bound"),
            (
                RepositoryWorktreeBindingState::RecoveryRequired,
                "recovery_required",
            ),
        ];
        for (state, expected) in state_values {
            assert_eq!(serde_json::to_value(state).unwrap(), expected);
        }

        assert_eq!(
            serde_json::to_value(RepositoryWorktreeBindingOrigin::Legacy).unwrap(),
            "legacy"
        );
        assert_eq!(
            serde_json::to_value(RepositoryWorktreeBindingOrigin::Fresh).unwrap(),
            "fresh"
        );
        assert_eq!(
            serde_json::to_value(RepositoryWorktreeRootLayout::KeyedContainer).unwrap(),
            "keyed_container"
        );
        assert_eq!(
            serde_json::to_value(RepositoryWorktreeRootLayout::DirectRoot).unwrap(),
            "direct_root"
        );
        assert_eq!(
            serde_json::to_value(WorktreeRootSource::RepositoryFallback).unwrap(),
            "repository_fallback"
        );

        let binding = RepositoryWorktreeBinding {
            binding_id: 1,
            repository_uuid: Some("f47ac10b-58cc-4372-a567-0e02b2c3d479".to_owned()),
            state: RepositoryWorktreeBindingState::Bound,
            origin: Some(RepositoryWorktreeBindingOrigin::Legacy),
            repository_root: Some(PathBuf::from("/repo")),
            git_common_dir: Some(PathBuf::from("/repo/.git")),
            repository_key: Some("repo-key".to_owned()),
            broker_db_path: Some(PathBuf::from("/repo/.aethyme/broker.db")),
            bootstrap_nonce: None,
            worktree_root: Some(PathBuf::from("/worktrees")),
            root_layout: Some(RepositoryWorktreeRootLayout::KeyedContainer),
            root_source: Some(WorktreeRootSource::RepositoryFallback),
            reservation_digest: Some("ab".repeat(32)),
            parent_identity_json: Some(r#"{"device":1,"inode":2}"#.to_owned()),
            worktree_identity_json: None,
            updated_at_ms: 7,
        };
        let value = serde_json::to_value(binding).unwrap();
        let object = value.as_object().unwrap();
        let actual_keys = object
            .keys()
            .map(String::as_str)
            .collect::<std::collections::BTreeSet<_>>();
        let expected_keys = [
            "state",
            "origin",
            "repository_root",
            "git_common_dir",
            "repository_key",
            "broker_db_path",
            "bootstrap_nonce",
            "worktree_root",
            "root_layout",
            "root_source",
            "reservation_digest",
            "parent_identity_json",
            "worktree_identity_json",
            "updated_at_ms",
        ]
        .into_iter()
        .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(actual_keys, expected_keys);
        assert_eq!(value["state"], "bound");
        assert_eq!(value["origin"], "legacy");
        assert_eq!(value["root_layout"], "keyed_container");
        assert_eq!(value["root_source"], "repository_fallback");
        assert!(value["bootstrap_nonce"].is_null());
        assert!(value["worktree_identity_json"].is_null());
    }

    fn identity(directory: &tempfile::TempDir) -> RepositoryRootIdentity {
        RepositoryRootIdentity {
            repository_root: directory.path().join("repo"),
            git_common_dir: directory.path().join("repo/.git"),
            repository_key: "repo-key".to_owned(),
            broker_db_path: directory.path().join("repo/.aethyme/broker.db"),
            bootstrap_nonce: "a1".repeat(32),
        }
    }

    fn open_store(directory: &tempfile::TempDir) -> BrokerStore {
        let root = directory.path().join("repo");
        let common = root.join(".git");
        let database = root.join(".aethyme/broker.db");
        std::fs::create_dir_all(&common).unwrap();
        std::fs::create_dir_all(database.parent().unwrap()).unwrap();
        let mut store = BrokerStore::open(&database).unwrap();
        store.binding_scope = Some(super::super::repository_identity::RepositoryBindingScope {
            repository_root: root,
            git_common_dir: common,
            repository_key: "repo-key".to_owned(),
            broker_db_path: database,
            repository_uuid: None,
        });
        store.ensure_repository_binding_scope().unwrap();
        store
    }

    #[cfg(unix)]
    fn open_fresh_store(directory: &tempfile::TempDir) -> BrokerStore {
        let root = directory.path().join("repo");
        std::fs::create_dir_all(&root).unwrap();
        let output = std::process::Command::new("git")
            .args(["init", "--quiet"])
            .current_dir(&root)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git init failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let database = root.join(".aethyme/broker.db");
        super::super::fresh_database::open_in_repo(&root, &database).unwrap()
    }

    #[cfg(unix)]
    fn fresh_identity(store: &BrokerStore) -> RepositoryRootIdentity {
        let binding = store.repository_worktree_binding().unwrap();
        assert_eq!(binding.state, RepositoryWorktreeBindingState::FreshUnbound);
        RepositoryRootIdentity {
            repository_root: binding.repository_root.unwrap(),
            git_common_dir: binding.git_common_dir.unwrap(),
            repository_key: binding.repository_key.unwrap(),
            broker_db_path: binding.broker_db_path.unwrap(),
            bootstrap_nonce: binding.bootstrap_nonce.unwrap(),
        }
    }

    fn floor(store: &BrokerStore) -> String {
        store
            .conn
            .query_row(
                "SELECT value FROM meta WHERE key = 'min_compatible_schema'",
                [],
                |row| row.get(0),
            )
            .unwrap()
    }

    fn binding_row(store: &BrokerStore) -> Vec<rusqlite::types::Value> {
        let mut statement = store
            .conn
            .prepare("SELECT * FROM repository_worktree_binding WHERE binding_id = 1")
            .unwrap();
        let columns = statement.column_count();
        statement
            .query_row([], |row| {
                (0..columns)
                    .map(|column| row.get::<_, rusqlite::types::Value>(column))
                    .collect::<rusqlite::Result<Vec<_>>>()
            })
            .unwrap()
    }

    fn fresh_reservation(identity: RepositoryRootIdentity) -> FreshRepositoryRootReservation {
        FreshRepositoryRootReservation {
            worktree_root: identity.repository_root.join(".worktrees"),
            identity,
            layout: RepositoryWorktreeRootLayout::KeyedContainer,
            source: WorktreeRootSource::RepositoryConfig,
            reservation_digest: "b2".repeat(32),
            parent_identity_json: r#"{"device":1,"inode":2}"#.to_owned(),
        }
    }

    fn legacy_confirmation(directory: &tempfile::TempDir) -> LegacyRepositoryRootConfirmation {
        LegacyRepositoryRootConfirmation {
            repository_root: directory.path().join("repo"),
            git_common_dir: directory.path().join("repo/.git"),
            repository_key: "repo-key".to_owned(),
            broker_db_path: directory.path().join("repo/.aethyme/broker.db"),
            worktree_root: directory.path().join("worktrees"),
            layout: RepositoryWorktreeRootLayout::DirectRoot,
            source: WorktreeRootSource::LibraryOverride,
            plan_digest: "c3".repeat(32),
            confirmed_digest: "c3".repeat(32),
            parent_identity_json: r#"{"device":1,"inode":2}"#.to_owned(),
            worktree_identity_json: r#"{"device":1,"inode":3}"#.to_owned(),
        }
    }

    #[test]
    fn binding_transactions_use_full_synchronous_and_restore_after_commit_or_rollback() {
        let directory = tempfile::tempdir().unwrap();
        let mut conn = Connection::open(directory.path().join("state.db")).unwrap();
        conn.pragma_update(None, "synchronous", "NORMAL").unwrap();
        conn.execute_batch("CREATE TABLE binding_test_rows (value TEXT PRIMARY KEY);")
            .unwrap();

        let committed_mode = with_durable_binding_transaction(&mut conn, |tx| {
            tx.execute(
                "INSERT INTO binding_test_rows(value) VALUES('committed')",
                [],
            )?;
            tx.query_row("PRAGMA synchronous", [], |row| row.get::<_, i64>(0))
                .map_err(BrokerError::from)
        })
        .unwrap();
        assert_eq!(committed_mode, 2, "the transaction body must run at FULL");
        assert_eq!(
            conn.query_row("PRAGMA synchronous", [], |row| row.get::<_, i64>(0))
                .unwrap(),
            1,
            "a successful transition restores the connection's prior mode"
        );
        assert_eq!(
            conn.query_row("SELECT count(*) FROM binding_test_rows", [], |row| row
                .get::<_, i64>(0))
                .unwrap(),
            1,
            "a committed file-backed binding transaction persists its row"
        );

        let error = with_durable_binding_transaction(&mut conn, |tx| {
            let synchronous = tx.query_row("PRAGMA synchronous", [], |row| row.get::<_, i64>(0))?;
            assert_eq!(synchronous, 2);
            tx.execute(
                "INSERT INTO binding_test_rows(value) VALUES('rolled-back')",
                [],
            )?;
            Err::<(), BrokerError>(invalid_binding("test rollback".to_owned()))
        })
        .unwrap_err();
        assert!(matches!(
            error,
            BrokerError::InvalidRepositoryWorktreeBinding(message) if message == "test rollback"
        ));
        assert_eq!(
            conn.query_row("PRAGMA synchronous", [], |row| row.get::<_, i64>(0))
                .unwrap(),
            1,
            "a rolled-back transition restores the connection's prior mode"
        );
        assert_eq!(
            conn.query_row("SELECT count(*) FROM binding_test_rows", [], |row| row
                .get::<_, i64>(0))
                .unwrap(),
            1,
            "a failed file-backed binding transaction rolls back its inserted row"
        );

        conn.pragma_update(None, "synchronous", "EXTRA").unwrap();
        let preserved_extra_mode = with_durable_binding_transaction(&mut conn, |tx| {
            tx.query_row("PRAGMA synchronous", [], |row| row.get::<_, i64>(0))
                .map_err(BrokerError::from)
        })
        .unwrap();
        assert_eq!(
            preserved_extra_mode, 3,
            "the helper must preserve an already-stronger EXTRA setting"
        );
        assert_eq!(
            conn.query_row("PRAGMA synchronous", [], |row| row.get::<_, i64>(0))
                .unwrap(),
            3,
            "successful binding work must not downgrade EXTRA"
        );
    }

    #[test]
    fn binding_transaction_keeps_full_when_explicit_rollback_fails() {
        let directory = tempfile::tempdir().unwrap();
        let mut conn = Connection::open(directory.path().join("state.db")).unwrap();
        conn.pragma_update(None, "synchronous", "NORMAL").unwrap();
        conn.execute_batch("CREATE TABLE binding_test_rows (value TEXT PRIMARY KEY);")
            .unwrap();

        let error = with_durable_binding_transaction(&mut conn, |tx| {
            tx.execute(
                "INSERT INTO binding_test_rows(value) VALUES('rolled-back-before-error')",
                [],
            )?;
            // Simulate an operation that has already ended the transaction so
            // the helper's explicit rollback receives a real SQLite error.
            tx.execute_batch("ROLLBACK")?;
            Err::<(), BrokerError>(invalid_binding("test operation failure".to_owned()))
        })
        .unwrap_err();

        assert!(matches!(
            error,
            BrokerError::InvalidRepositoryWorktreeBinding(message)
                if message.contains("test operation failure")
                    && message.contains("explicit rollback also failed")
        ));
        assert_eq!(
            conn.query_row("PRAGMA synchronous", [], |row| row.get::<_, i64>(0))
                .unwrap(),
            2,
            "an uncertain rollback must leave the connection at FULL"
        );
        assert_eq!(
            conn.query_row("SELECT count(*) FROM binding_test_rows", [], |row| row
                .get::<_, i64>(0))
                .unwrap(),
            0,
            "the synthetic operation rolled its inserted row back"
        );
    }

    #[cfg(unix)]
    #[test]
    fn fresh_binding_reservation_rejects_identity_mismatch_before_bound() {
        let directory = tempfile::tempdir().unwrap();
        let mut store = open_fresh_store(&directory);
        let identity = fresh_identity(&store);
        let fresh = store.repository_worktree_binding().unwrap();
        assert_eq!(fresh.origin, Some(RepositoryWorktreeBindingOrigin::Fresh));
        assert_eq!(
            floor(&store),
            crate::schema::MIN_COMPATIBLE_SCHEMA
                .max(REPOSITORY_BINDING_SCHEMA_VERSION)
                .to_string()
        );

        let binding_before_wrong_nonce = store.repository_worktree_binding().unwrap();
        let floor_before_wrong_nonce = floor(&store);
        let mut wrong_nonce = fresh_reservation(identity.clone());
        wrong_nonce.identity.bootstrap_nonce = "d4".repeat(32);
        assert!(matches!(
            store.reserve_fresh_repository_worktree_root(&wrong_nonce),
            Err(BrokerError::InvalidRepositoryWorktreeBinding(_))
        ));
        assert_eq!(
            store.repository_worktree_binding().unwrap(),
            binding_before_wrong_nonce,
            "a rejected binding transition must preserve every durable binding field"
        );
        assert_eq!(
            floor(&store),
            floor_before_wrong_nonce,
            "a rejected binding transition must preserve the compatibility floor"
        );

        let reservation = fresh_reservation(identity.clone());
        let reserved = store
            .reserve_fresh_repository_worktree_root(&reservation)
            .unwrap();
        assert_eq!(
            reserved.state,
            RepositoryWorktreeBindingState::FreshReserved
        );
        assert_eq!(
            reserved.worktree_root,
            Some(reservation.worktree_root.clone())
        );

        let recovery = store
            .mark_repository_worktree_recovery_required(
                &identity.bootstrap_nonce,
                &reservation.reservation_digest,
            )
            .unwrap();
        assert_eq!(
            recovery.state,
            RepositoryWorktreeBindingState::RecoveryRequired
        );

        assert!(matches!(
            store.complete_fresh_repository_worktree_binding(
                &identity,
                &"d4".repeat(32),
                r#"{"device":1,"inode":9}"#,
            ),
            Err(BrokerError::InvalidRepositoryWorktreeBinding(_))
        ));
        assert_eq!(
            store.repository_worktree_binding().unwrap().state,
            RepositoryWorktreeBindingState::RecoveryRequired
        );

        let bound = store
            .complete_fresh_repository_worktree_binding(
                &identity,
                &reservation.reservation_digest,
                r#"{"device":1,"inode":9}"#,
            )
            .unwrap();
        assert_eq!(bound.state, RepositoryWorktreeBindingState::Bound);
        assert_eq!(bound.origin, Some(RepositoryWorktreeBindingOrigin::Fresh));
        assert_eq!(
            floor(&store),
            crate::schema::MIN_COMPATIBLE_SCHEMA
                .max(REPOSITORY_BINDING_SCHEMA_VERSION)
                .to_string()
        );
        assert!(matches!(
            store.reserve_fresh_repository_worktree_root(&reservation),
            Err(BrokerError::RepositoryWorktreeBindingTransition { .. })
        ));
    }

    #[test]
    fn legacy_binding_requires_matching_confirmation_and_preserves_current_floor() {
        let directory = tempfile::tempdir().unwrap();
        let mut store = open_store(&directory);
        let legacy = store.repository_worktree_binding().unwrap();
        assert_eq!(legacy.state, RepositoryWorktreeBindingState::LegacyUnbound);
        assert_eq!(
            floor(&store),
            crate::schema::MIN_COMPATIBLE_SCHEMA.to_string()
        );

        let mut wrong = legacy_confirmation(&directory);
        wrong.confirmed_digest = "d4".repeat(32);
        assert!(matches!(
            store.bind_legacy_repository_worktree(&wrong),
            Err(BrokerError::RepositoryWorktreeBindingConfirmationMismatch)
        ));
        assert_eq!(
            floor(&store),
            crate::schema::MIN_COMPATIBLE_SCHEMA.to_string()
        );
        assert_eq!(
            store.repository_worktree_binding().unwrap().state,
            RepositoryWorktreeBindingState::LegacyUnbound
        );

        let bound = store
            .bind_legacy_repository_worktree(&legacy_confirmation(&directory))
            .unwrap();
        assert_eq!(bound.state, RepositoryWorktreeBindingState::Bound);
        assert_eq!(bound.origin, Some(RepositoryWorktreeBindingOrigin::Legacy));
        assert_eq!(bound.reservation_digest, Some("c3".repeat(32)));
        assert_eq!(
            bound.root_layout,
            Some(RepositoryWorktreeRootLayout::DirectRoot)
        );
        assert_eq!(
            floor(&store),
            crate::schema::MIN_COMPATIBLE_SCHEMA
                .max(REPOSITORY_BINDING_SCHEMA_VERSION)
                .to_string()
        );
    }

    #[cfg(unix)]
    #[test]
    fn nonlegacy_binding_states_require_floor_without_repairing_binding_bytes() {
        let directory = tempfile::tempdir().unwrap();
        let mut store = open_fresh_store(&directory);
        let identity = fresh_identity(&store);

        let check_low_floor = |store: &mut BrokerStore| {
            let row_before = binding_row(store);
            store
                .conn
                .execute(
                    "UPDATE meta SET value = '53' WHERE key = 'min_compatible_schema'",
                    [],
                )
                .unwrap();
            assert!(matches!(
                store.repository_worktree_binding(),
                Err(BrokerError::InvalidRepositoryWorktreeBinding(_))
            ));
            assert_eq!(binding_row(store), row_before);
            assert_eq!(floor(store), "53");
            store
                .conn
                .execute(
                    "UPDATE meta SET value = '54' WHERE key = 'min_compatible_schema'",
                    [],
                )
                .unwrap();
        };

        check_low_floor(&mut store);
        let reservation = fresh_reservation(identity.clone());
        store
            .reserve_fresh_repository_worktree_root(&reservation)
            .unwrap();
        check_low_floor(&mut store);
        store
            .mark_repository_worktree_recovery_required(
                &identity.bootstrap_nonce,
                &reservation.reservation_digest,
            )
            .unwrap();
        check_low_floor(&mut store);
        store
            .complete_fresh_repository_worktree_binding(
                &identity,
                &reservation.reservation_digest,
                r#"{"device":1,"inode":9}"#,
            )
            .unwrap();

        let row_before = binding_row(&store);
        store
            .conn
            .execute("DELETE FROM meta WHERE key = 'min_compatible_schema'", [])
            .unwrap();
        assert!(matches!(
            store.repository_worktree_binding(),
            Err(BrokerError::InvalidRepositoryWorktreeBinding(_))
        ));
        assert_eq!(binding_row(&store), row_before);
        assert_eq!(
            store
                .conn
                .query_row(
                    "SELECT count(*) FROM meta WHERE key = 'min_compatible_schema'",
                    [],
                    |row| row.get::<_, i64>(0),
                )
                .unwrap(),
            0
        );
    }

    #[test]
    fn missing_binding_table_is_not_recreated_as_legacy_unbound() {
        let directory = tempfile::tempdir().unwrap();
        let mut store = open_store(&directory);
        store
            .conn
            .execute("DROP TABLE repository_worktree_binding", [])
            .unwrap();
        crate::schema::migrate(&store.conn).unwrap();
        assert!(matches!(
            store.repository_worktree_binding(),
            Err(BrokerError::Sqlite(_))
        ));
        assert!(matches!(
            store.initialize_fresh_repository_worktree_binding(
                &super::super::open::test_fresh_database_stage_permit(),
                &identity(&directory),
            ),
            Err(BrokerError::Sqlite(_))
        ));
    }

    #[test]
    fn malformed_binding_state_is_refused_instead_of_reconstructed() {
        let directory = tempfile::tempdir().unwrap();
        let store = open_store(&directory);
        store
            .conn
            .execute(
                "UPDATE repository_worktree_binding SET state = 'bound' WHERE binding_id = 1",
                [],
            )
            .unwrap();
        assert!(matches!(
            store.repository_worktree_binding(),
            Err(BrokerError::InvalidRepositoryWorktreeBinding(_))
        ));
    }

    #[test]
    fn nullable_binding_fields_preserve_null_and_reject_empty_values() {
        let directory = tempfile::tempdir().unwrap();
        // Exercise a raw migrated row before an invoking repository attaches
        // its scope and fills the nullable identity fields.
        let store = BrokerStore::open(&directory.path().join("state.db")).unwrap();
        let legacy = store.repository_worktree_binding().unwrap();
        assert_eq!(legacy.state, RepositoryWorktreeBindingState::LegacyUnbound);
        assert_eq!(legacy.origin, Some(RepositoryWorktreeBindingOrigin::Legacy));
        assert!(legacy.repository_root.is_none());

        // This deliberately creates malformed persisted data to exercise the
        // reader's fail-closed path. Keep the production CHECK constraints in
        // place everywhere else in the test.
        store
            .conn
            .execute_batch("PRAGMA ignore_check_constraints = ON;")
            .unwrap();
        assert_eq!(
            store
                .conn
                .pragma_query_value(None, "ignore_check_constraints", |row| row.get::<_, i64>(0))
                .unwrap(),
            1,
            "the malformed-row fixture must explicitly bypass only SQLite CHECK evaluation"
        );
        store
            .conn
            .execute(
                "UPDATE repository_worktree_binding SET path_encoding = '' WHERE binding_id = 1",
                [],
            )
            .unwrap();
        store
            .conn
            .execute_batch("PRAGMA ignore_check_constraints = OFF;")
            .unwrap();
        assert_eq!(
            store
                .conn
                .pragma_query_value(None, "ignore_check_constraints", |row| row.get::<_, i64>(0))
                .unwrap(),
            0
        );
        assert!(matches!(
            store.repository_worktree_binding(),
            Err(BrokerError::InvalidRepositoryWorktreeBinding(_))
        ));

        store
            .conn
            .execute_batch("PRAGMA ignore_check_constraints = ON;")
            .unwrap();
        assert_eq!(
            store
                .conn
                .pragma_query_value(None, "ignore_check_constraints", |row| row.get::<_, i64>(0))
                .unwrap(),
            1,
            "the malformed-row fixture must explicitly bypass only SQLite CHECK evaluation"
        );
        store
            .conn
            .execute(
                "UPDATE repository_worktree_binding
                 SET path_encoding = NULL, repository_root = X'' WHERE binding_id = 1",
                [],
            )
            .unwrap();
        store
            .conn
            .execute_batch("PRAGMA ignore_check_constraints = OFF;")
            .unwrap();
        assert_eq!(
            store
                .conn
                .pragma_query_value(None, "ignore_check_constraints", |row| row.get::<_, i64>(0))
                .unwrap(),
            0
        );
        assert!(matches!(
            store.repository_worktree_binding(),
            Err(BrokerError::InvalidRepositoryWorktreeBinding(_))
        ));
    }

    #[test]
    fn path_encoding_preserves_non_utf8_unix_paths() {
        #[cfg(unix)]
        {
            use std::ffi::OsString;
            use std::os::unix::ffi::OsStringExt;

            let path = PathBuf::from(OsString::from_vec(vec![b'/', b't', b'm', b'p', b'/', 0xff]));
            assert_eq!(
                decode_optional_path(Some(encode_path(&path)), Some("unix_bytes")).unwrap(),
                Some(path)
            );
        }
    }
}
