//! Per-user serialization and crash barriers for remote mutations.
//!
//! Repository-local rows remain the session audit trail. This host ledger is
//! deliberately smaller: it stores only a credential-free remote identity and
//! enough state to stop another clone after an ambiguous outcome.

use crate::clock::epoch_ms as now_ms;
use crate::file_lock::{ExclusiveFileLock, SharedFileLock, open_lock_file};
use crate::{OperationEffect, OperationProvider, OperationStatus};
use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

mod database;
mod guard;
mod guard_begin;
mod guard_transition;
mod protect;
mod reconcile;
mod recovery;
mod remote_lock;

use database::configure_database_wait;
use database::open_database;
use database::open_database_with_deadline;
use database::recover_or_block;
pub use guard::HostOperationGuard;
use protect::create_private_directory;
use protect::io_error;
use protect::protect;
pub use reconcile::host_operation;
pub use reconcile::reconcile_host_operation;
pub(crate) use reconcile::reconcile_host_operation_with_deadline;
use recovery::load_operation;
use recovery::random_hex;
use recovery::validate_remote_key;
use remote_lock::HostRemoteLock;

const SCHEMA_VERSION: i64 = 2;

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value INTEGER NOT NULL);
INSERT OR IGNORE INTO meta VALUES ('schema_version', 1);
CREATE TABLE IF NOT EXISTS host_operations (
 operation_id TEXT PRIMARY KEY,
 remote_key TEXT NOT NULL,
 provider TEXT NOT NULL CHECK (provider IN ('git', 'github')),
 effect TEXT NOT NULL CHECK (effect IN ('write', 'destructive')),
 status TEXT NOT NULL CHECK (status IN (
   'prepared', 'running', 'succeeded', 'failed', 'outcome_unknown',
   'reconciled_succeeded', 'reconciled_failed'
 )),
 holder_pid INTEGER NOT NULL,
 created_at INTEGER NOT NULL,
 updated_at INTEGER NOT NULL,
 finished_at INTEGER
);
CREATE INDEX IF NOT EXISTS host_operations_unresolved
 ON host_operations(remote_key, status, created_at);
"#;

#[derive(Debug, thiserror::Error)]
pub enum HostOperationError {
    #[error(
        "host operation state at {}",
        crate::host_state::describe_host_state_io(path, source)
    )]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("host operation database: {}", crate::host_state::describe_host_state_sqlite(.0))]
    Sqlite(#[from] rusqlite::Error),
    #[error("cannot find per-user state directory; set AETHYME_HOST_STATE_DIR")]
    StateDirectoryUnavailable,
    #[error("invalid canonical remote identity: {0}")]
    InvalidRemoteKey(&'static str),
    #[error("host operation effects must be write or destructive")]
    InvalidEffect,
    #[error("unsupported host operation schema {0}")]
    UnsupportedSchema(i64),
    #[error("remote write blocked by unresolved host operation {operation_id} for {remote_key}")]
    Blocked {
        operation_id: String,
        remote_key: String,
    },
    #[error(
        "host coordination lock for {remote_key} did not become available before the caller deadline"
    )]
    LockDeadline { remote_key: String },
    #[error("host operation {0} was not found")]
    NotFound(String),
    #[error("host operation {operation_id} is {actual}, expected {expected}")]
    InvalidTransition {
        operation_id: String,
        actual: &'static str,
        expected: &'static str,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct HostOperation {
    pub operation_id: String,
    pub remote_key: String,
    pub provider: OperationProvider,
    pub effect: OperationEffect,
    pub status: OperationStatus,
    pub holder_pid: u32,
    pub created_at: i64,
    pub updated_at: i64,
    pub finished_at: Option<i64>,
}

pub fn default_host_operation_db_path() -> Result<PathBuf, HostOperationError> {
    crate::host_state::default_host_state_dir()
        .map(|directory| directory.join("host-operations.db"))
        .ok_or(HostOperationError::StateDirectoryUnavailable)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn running_operation_becomes_a_durable_unknown_barrier() {
        let temp = tempfile::tempdir().unwrap();
        let database = temp.path().join("host-operations.db");
        let key = "github.com/team/repo";
        let mut first = HostOperationGuard::begin(
            &database,
            key,
            OperationProvider::Git,
            OperationEffect::Write,
        )
        .unwrap();
        let first_id = first.operation().operation_id.clone();
        first.mark_running().unwrap();
        drop(first);
        let error = match HostOperationGuard::begin(
            &database,
            key,
            OperationProvider::Github,
            OperationEffect::Write,
        ) {
            Ok(_) => panic!("unresolved operation should block a second clone"),
            Err(error) => error,
        };
        assert!(matches!(
            error,
            HostOperationError::Blocked { operation_id, .. } if operation_id == first_id
        ));
        assert_eq!(
            host_operation(&database, &first_id)
                .unwrap()
                .unwrap()
                .status,
            OperationStatus::OutcomeUnknown
        );
        reconcile_host_operation(&database, &first_id, false).unwrap();
        assert!(
            HostOperationGuard::begin(
                &database,
                key,
                OperationProvider::Github,
                OperationEffect::Write,
            )
            .is_ok()
        );
    }

    #[test]
    fn prepared_drop_is_safe_and_credentials_are_refused() {
        let temp = tempfile::tempdir().unwrap();
        let database = temp.path().join("host-operations.db");
        let prepared = HostOperationGuard::begin(
            &database,
            "github.com/team/repo",
            OperationProvider::Git,
            OperationEffect::Write,
        )
        .unwrap();
        let id = prepared.operation().operation_id.clone();
        drop(prepared);
        assert_eq!(
            host_operation(&database, &id).unwrap().unwrap().status,
            OperationStatus::Failed
        );
        assert!(matches!(
            HostOperationGuard::begin(
                &database,
                "user:secret@github.com/team/repo",
                OperationProvider::Git,
                OperationEffect::Write,
            ),
            Err(HostOperationError::InvalidRemoteKey(_))
        ));
        assert!(!String::from_utf8_lossy(&std::fs::read(database).unwrap()).contains("secret"));
    }

    #[test]
    fn terminal_operation_json_contains_only_canonical_identity() {
        let temp = tempfile::tempdir().unwrap();
        let database = temp.path().join("host-operations.db");
        let mut guard = HostOperationGuard::begin(
            &database,
            "github.com/team/repo",
            OperationProvider::Git,
            OperationEffect::Destructive,
        )
        .unwrap();
        guard.mark_running().unwrap();
        guard.finish(OperationStatus::Succeeded).unwrap();
        let json = serde_json::to_string(guard.operation()).unwrap();
        assert!(json.contains("github.com/team/repo"));
        assert!(!json.contains('@'));
        assert!(!json.contains("://"));
    }
    #[test]
    fn scoped_host_lanes_coexist_but_deadline_bound_wide_writer_waits() {
        let root = tempfile::tempdir().unwrap();
        let database = root.path().join("host-operations.db");
        let base = "github.com/team/repo";
        let first = HostOperationGuard::begin_with_deadline(
            &database,
            &format!("{base}::git-ref/refs/heads/main"),
            OperationProvider::Git,
            OperationEffect::Write,
            Some(std::time::Instant::now()),
        )
        .unwrap();
        let second = HostOperationGuard::begin_with_deadline(
            &database,
            &format!("{base}::git-ref/refs/heads/topic"),
            OperationProvider::Git,
            OperationEffect::Write,
            Some(std::time::Instant::now()),
        )
        .unwrap();
        let wide = HostOperationGuard::begin_with_deadline(
            &database,
            base,
            OperationProvider::Git,
            OperationEffect::Write,
            Some(std::time::Instant::now()),
        );
        assert!(matches!(wide, Err(HostOperationError::LockDeadline { .. })));
        drop(first);
        drop(second);
        HostOperationGuard::begin_with_deadline(
            &database,
            base,
            OperationProvider::Git,
            OperationEffect::Write,
            Some(std::time::Instant::now()),
        )
        .unwrap();
    }

    #[test]
    fn unknown_scoped_host_write_fences_wide_but_not_unrelated_ref() {
        let root = tempfile::tempdir().unwrap();
        let database = root.path().join("host-operations.db");
        let base = "github.com/team/repo";
        let mut first = HostOperationGuard::begin(
            &database,
            &format!("{base}::git-ref/refs/heads/main"),
            OperationProvider::Git,
            OperationEffect::Write,
        )
        .unwrap();
        first.mark_running().unwrap();
        let id = first.operation().operation_id.clone();
        drop(first);
        let error = HostOperationGuard::begin_with_deadline(
            &database,
            base,
            OperationProvider::Git,
            OperationEffect::Write,
            Some(std::time::Instant::now()),
        );
        assert!(
            matches!(error, Err(HostOperationError::Blocked { operation_id, .. }) if operation_id == id)
        );
        let other = HostOperationGuard::begin_with_deadline(
            &database,
            &format!("{base}::git-ref/refs/heads/other"),
            OperationProvider::Git,
            OperationEffect::Write,
            Some(std::time::Instant::now()),
        )
        .unwrap();
        drop(other);
        assert_eq!(
            host_operation(&database, &id).unwrap().unwrap().status,
            OperationStatus::OutcomeUnknown
        );
    }

    #[test]
    fn host_v1_adoption_preserves_wide_unknown_and_fences_old_version_check() {
        let root = tempfile::tempdir().unwrap();
        let database = root.path().join("host-operations.db");
        let connection = Connection::open(&database).unwrap();
        connection.execute_batch(SCHEMA).unwrap();
        connection
            .execute(
                "INSERT INTO host_operations (operation_id, remote_key, provider, effect,
            status, holder_pid, created_at, updated_at) VALUES ('legacy', 'github.com/team/repo',
            'git', 'write', 'outcome_unknown', 123, 1, 1)",
                [],
            )
            .unwrap();
        drop(connection);
        let result = HostOperationGuard::begin_with_deadline(
            &database,
            "github.com/team/repo::git-ref/refs/heads/main",
            OperationProvider::Git,
            OperationEffect::Write,
            Some(std::time::Instant::now()),
        );
        assert!(
            matches!(result, Err(HostOperationError::Blocked { operation_id, .. }) if operation_id == "legacy")
        );
        let connection = Connection::open(&database).unwrap();
        let version: i64 = connection
            .query_row(
                "SELECT value FROM meta WHERE key='schema_version'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(version, 2);
        assert_ne!(
            version, 1,
            "the old runtime's exact-version check must refuse future writes"
        );
        assert_eq!(
            host_operation(&database, "legacy").unwrap().unwrap().status,
            OperationStatus::OutcomeUnknown
        );
    }
    #[test]
    fn host_sqlite_wait_does_not_receive_a_fresh_five_second_budget() {
        let connection = Connection::open_in_memory().unwrap();
        configure_database_wait(&connection, Some(std::time::Instant::now())).unwrap();
        let milliseconds: i64 = connection
            .query_row("PRAGMA busy_timeout", [], |row| row.get(0))
            .unwrap();
        assert_eq!(milliseconds, 0);
        configure_database_wait(&connection, None).unwrap();
        let milliseconds: i64 = connection
            .query_row("PRAGMA busy_timeout", [], |row| row.get(0))
            .unwrap();
        assert_eq!(milliseconds, 5000);
    }
}
