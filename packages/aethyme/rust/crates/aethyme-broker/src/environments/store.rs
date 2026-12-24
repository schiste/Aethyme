//! Durable environment records (#1222).
//!
//! Environments live in their own host-scoped database,
//! `<host state>/environments.db`, rather than as new tables in
//! `host-resources.db`. The host-resource store is shared by every installed
//! binary on the host and refuses unknown schema versions, so bumping it from a
//! branch build would lock the installed `aethyme` out of all leases. A
//! separate file keeps that store's schema untouched; environments reference
//! leases by id.
//!
//! Phases are validated in code, not by a SQL `CHECK`, so adding a phase later
//! is not a table rebuild. Every phase change is a compare-and-swap on
//! `phase_generation` and appends one `environment_transitions` row in the same
//! transaction, so history and state cannot disagree.

use super::compile::{CompiledEnvironment, EnvironmentOwner};
use crate::managed_services::ManagedServicePhase;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
#[cfg(test)]
use std::path::Path;
use std::path::PathBuf;

mod annotations;
mod budget_outcomes;
mod cache_gc_open;
mod cache_gc_records;
mod columns;
mod component_updates;
mod history;
mod lookup;
mod open;
mod phase_traits;
mod phases;
mod prebuild_state;
mod registration;
mod rows;
mod samples;
mod settings;
mod snapshot_updates;
mod timings;

use columns::{owner_columns, parse_json, parse_phase, parse_service_phase};
pub use phase_traits::default_store_path;
use rows::{insert_transition, load_record};
use settings::{now_ms, timings_enabled_from_env};
pub use settings::{timings_enabled, valid_env_id};

pub const ENVIRONMENTS_DB: &str = "environments.db";

/// v2 (#1211): `environments.main_root`, so destroy can export the recorded
/// commit after the worktree is gone.
pub const STORE_SCHEMA_VERSION: i64 = 2;

const CACHE_GC_MAX_STORE_ROWS: usize = 10_000;

const CACHE_GC_MAX_SNAPSHOT_BYTES: usize = 16 * 1024 * 1024;

const CACHE_GC_SQLITE_WAIT: std::time::Duration = std::time::Duration::from_millis(500);

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS meta (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS environments (
  env_id TEXT PRIMARY KEY,
  repository TEXT NOT NULL,
  owner_kind TEXT NOT NULL,
  owner_ref TEXT NOT NULL,
  worktree_fingerprint TEXT NOT NULL,
  worktree_root TEXT,
  main_root TEXT,
  session_id INTEGER,
  profile TEXT NOT NULL,
  profile_digest TEXT NOT NULL,
  spec_snapshot_json TEXT NOT NULL,
  namespace TEXT UNIQUE,
  phase TEXT NOT NULL,
  phase_generation INTEGER NOT NULL,
  reservation_lease_id TEXT,
  capacity_lease_id TEXT,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  last_activity_at INTEGER,
  pinned_until INTEGER,
  pin_reason TEXT,
  parked_at INTEGER,
  last_error_json TEXT
);
CREATE INDEX IF NOT EXISTS environments_repository ON environments(repository);
CREATE TABLE IF NOT EXISTS environment_components (
  env_id TEXT NOT NULL REFERENCES environments(env_id) ON DELETE CASCADE,
  component TEXT NOT NULL,
  runtime TEXT NOT NULL,
  phase TEXT NOT NULL,
  identity_json TEXT,
  receipt_json TEXT,
  attempt INTEGER NOT NULL DEFAULT 0,
  updated_at INTEGER NOT NULL,
  PRIMARY KEY (env_id, component)
);
CREATE TABLE IF NOT EXISTS environment_transitions (
  seq INTEGER PRIMARY KEY AUTOINCREMENT,
  env_id TEXT NOT NULL,
  from_phase TEXT,
  to_phase TEXT NOT NULL,
  reason TEXT NOT NULL,
  actor TEXT NOT NULL,
  at INTEGER NOT NULL,
  detail_json TEXT
);
CREATE INDEX IF NOT EXISTS environment_transitions_env ON environment_transitions(env_id, seq);
CREATE TABLE IF NOT EXISTS environment_samples (
  seq INTEGER PRIMARY KEY AUTOINCREMENT,
  env_id TEXT NOT NULL,
  repository TEXT NOT NULL,
  profile TEXT NOT NULL,
  at INTEGER NOT NULL,
  bytes INTEGER,
  cpu_pct REAL,
  method TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS environment_samples_profile ON environment_samples(repository, profile, seq);
CREATE TABLE IF NOT EXISTS environment_timings (
  seq INTEGER PRIMARY KEY AUTOINCREMENT,
  repository TEXT NOT NULL,
  metric TEXT NOT NULL,
  env_id TEXT NOT NULL,
  at INTEGER NOT NULL,
  seconds REAL NOT NULL,
  ok INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS environment_timings_metric ON environment_timings(repository, metric, ok, seq);
CREATE TABLE IF NOT EXISTS budget_outcomes (
  repository TEXT NOT NULL,
  metric TEXT NOT NULL,
  head INTEGER NOT NULL,
  consecutive INTEGER NOT NULL,
  issue_open INTEGER NOT NULL,
  PRIMARY KEY (repository, metric)
);
CREATE TABLE IF NOT EXISTS prebuild_state (
  repository TEXT NOT NULL,
  name TEXT NOT NULL,
  main_root TEXT NOT NULL,
  state TEXT NOT NULL,
  updated_at INTEGER NOT NULL,
  PRIMARY KEY (repository, name)
);
";

/// Timings kept per (repository, metric, outcome) (#1239).
pub const TIMINGS_KEPT: usize = 200;

/// One recorded duration of a lifecycle step (#1239).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Timing {
    pub seconds: f64,
    pub at: i64,
    pub ok: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EnvironmentPhase {
    /// Recorded; nothing outside the store exists yet.
    Planned,
    Provisioning,
    Starting,
    Active,
    Stopping,
    /// Stopped with capacity released; reservation and provisioned data kept.
    Parked,
    Waking,
    Destroying,
    Destroyed,
    /// Provisioning or a first start failed; destroy or retry.
    Failed,
    /// A destroy hook failed; leases stay held until it succeeds.
    DestroyFailed,
    /// Ownership could not be proven; nothing is signalled until reconciled.
    Quarantined,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EnvironmentRecord {
    pub env_id: String,
    pub repository: String,
    pub owner: EnvironmentOwner,
    pub worktree_fingerprint: String,
    pub worktree_root: Option<String>,
    /// The repository's main checkout, used to export the recorded commit
    /// when the worktree is gone (#1211).
    pub main_root: Option<String>,
    pub session_id: Option<i64>,
    pub profile: String,
    pub profile_digest: String,
    #[serde(skip)]
    pub snapshot: CompiledEnvironment,
    pub namespace: Option<String>,
    pub phase: EnvironmentPhase,
    pub phase_generation: i64,
    pub reservation_lease_id: Option<String>,
    pub capacity_lease_id: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    pub last_activity_at: Option<i64>,
    pub pinned_until: Option<i64>,
    pub pin_reason: Option<String>,
    pub parked_at: Option<i64>,
    pub last_error: Option<serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ComponentRecord {
    pub component: String,
    pub runtime: String,
    pub phase: ManagedServicePhase,
    pub identity: Option<serde_json::Value>,
    pub receipt: Option<serde_json::Value>,
    pub attempt: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Transition {
    pub seq: i64,
    pub env_id: String,
    pub from: Option<EnvironmentPhase>,
    pub to: EnvironmentPhase,
    pub reason: String,
    pub actor: String,
    pub at: i64,
    pub detail: Option<serde_json::Value>,
}

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("environments database: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("environments database {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error(
        "environments database schema {found} is newer than this binary supports ({supported}); upgrade aethyme"
    )]
    SchemaTooNew { found: i64, supported: i64 },
    #[error("host state directory is unavailable; set AETHYME_HOST_STATE_DIR or HOME")]
    StateDirectoryUnavailable,
    #[error("environment {0} does not exist")]
    NotFound(String),
    #[error("environment {env_id} moved to generation {actual}; expected {expected}")]
    Conflict {
        env_id: String,
        expected: i64,
        actual: i64,
    },
    #[error("environment {env_id} cannot go from {from} to {to}")]
    IllegalTransition {
        env_id: String,
        from: &'static str,
        to: &'static str,
    },
    #[error("component {component} of {env_id} cannot go from {from} to {to}")]
    IllegalComponentTransition {
        env_id: String,
        component: String,
        from: &'static str,
        to: &'static str,
    },
    #[error("namespace {0} is already recorded for another environment")]
    NamespaceTaken(String),
    #[error("environment prefix {0:?} matches more than one environment")]
    Ambiguous(String),
    #[error("stored record is corrupt: {0}")]
    Corrupt(String),
    #[error("cache-use store read exceeded its bounded deadline")]
    CacheGcDeadline,
}

pub struct EnvironmentStore {
    conn: Connection,
    /// Whether lifecycle timings are recorded (#1239): off under CI unless
    /// opted in, so test runs never feed a repository's budget trends.
    record_timings: bool,
}

/// The subset of an environment record needed to protect build caches from
/// eviction. This deliberately excludes schema-v2-only fields.
#[derive(Debug, Clone)]
pub(crate) struct CacheGcEnvironmentRecord {
    pub env_id: String,
    pub phase: EnvironmentPhase,
    pub snapshot: CompiledEnvironment,
}
