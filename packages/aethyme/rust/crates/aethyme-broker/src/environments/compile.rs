//! Compile a validated profile into a self-contained snapshot (#1209).
//!
//! The snapshot is what every later lifecycle step runs from: stop, start,
//! destroy and a wake triggered by an HTTP request all read the commands
//! recorded here, never the file as it is now. A branch that edits or deletes
//! its own `destroy` command therefore cannot strand what it created, and a
//! network-triggered wake can only run commands that were in force when the
//! environment was brought up.
//!
//! A profile also compiles to two host-resource requests:
//!
//! - the **reservation** (namespace, one port per listening component), held
//!   for the environment's whole life, and
//! - the **capacity** (pool units), held only while the environment runs.
//!
//! Parking releases the second and keeps the first, so no lease ever holds a
//! partial allocation and lease states stay `active | quarantined | released`.

use super::spec::{Engine, HealthSpec, PathRouteSpec, PoolScope, Preempt, Runtime};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

mod component;
mod identity;
mod requests;
mod selection;
mod snapshot;

pub(crate) use component::compile_component;
pub use component::{port_key, topological_order};
pub use identity::{default_profile_name, environment_id};
pub use selection::{component_url, select_components};
pub use snapshot::compile;
use snapshot::snapshot_digest;

pub const COMPILED_SCHEMA: &str = "aethyme.environment-snapshot/v1";

/// Reservation leases are renewed by the supervisor; this bounds how long a
/// reservation outlives a supervisor that died without destroying anything.
pub const RESERVATION_TTL_SECONDS: u64 = 3_600;

/// Capacity leases are renewed while the environment runs.
pub const CAPACITY_TTL_SECONDS: u64 = 300;

pub const NAMESPACE_KEY: &str = "namespace";

pub const CAPACITY_KEY: &str = "capacity";

/// Who an environment belongs to. Part of its identity: the same profile for
/// two owners is two environments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EnvironmentOwner {
    /// A worktree, identified by its opaque fingerprint. Sessions resolve to
    /// their worktree, so a session and its checkout share environments.
    Worktree { fingerprint: String },
    /// A ref, for host-scoped shared environments (E9).
    Ref { name: String },
}

/// Inputs that do not come from the file.
#[derive(Debug, Clone)]
pub struct CompileContext {
    /// The repository key gates and consoles use (`git_origin_fingerprint`).
    pub repository: String,
    pub owner: EnvironmentOwner,
    pub worktree_fingerprint: String,
    /// Commit the file was read at; destroy falls back to a checkout of it
    /// when the worktree is gone.
    pub source_commit: Option<String>,
    /// Whether the file differed from `source_commit` when read.
    pub source_dirty: bool,
    /// Digest of the file bytes as read.
    pub source_digest: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompiledEnvironment {
    pub schema: String,
    pub env_id: String,
    pub repository: String,
    pub owner: EnvironmentOwner,
    pub worktree_fingerprint: String,
    pub profile: String,
    pub rank: u32,
    pub priority: i32,
    pub units: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pool: Option<CompiledPool>,
    pub idle_seconds: u64,
    pub route_domain: String,
    pub port_range: (u16, u16),
    pub uses_shared: Vec<String>,
    /// Topological order: every component follows its dependencies.
    pub components: Vec<CompiledComponent>,
    /// Port keys of optional components left out by the selection (E20):
    /// still reserved, so selecting one later never changes the
    /// reservation and the environment can be reconfigured in place.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reserved_port_keys: Vec<String>,
    /// The repository's keep-awake caps, which only tighten the host's.
    /// Omitted when unset, so existing snapshots keep their digest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_pin_seconds: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_exec_busy_seconds: Option<u64>,
    pub source: SnapshotSource,
    /// Digest of everything above except `source`, so committing an unchanged
    /// file does not look like a reconfiguration.
    pub digest: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotSource {
    pub file: String,
    pub file_digest: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    pub dirty: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompiledPool {
    /// The file's pool name.
    pub name: String,
    /// The host-lease pool: repository pools are scoped to the repository so
    /// two repositories never share or disagree about a limit by accident.
    pub lease_pool: String,
    pub scope: PoolScope,
    pub limit: u32,
    pub preempt: Preempt,
    #[serde(default = "default_min_active_seconds")]
    pub min_active_seconds: u64,
}

fn default_min_active_seconds() -> u64 {
    super::spec::DEFAULT_MIN_ACTIVE_SECONDS
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompiledComponent {
    pub name: String,
    pub runtime: Runtime,
    pub depends_on: Vec<String>,
    pub commands: ComponentCommands,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub health: Option<HealthSpec>,
    /// Resource key of this component's port in the reservation lease.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub port_key: Option<String>,
    /// Reservation keys for additional named ports.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_port_keys: Vec<String>,
    pub routed: bool,
    pub env: BTreeMap<String, String>,
    /// Names in `env` that `env up` added, not the file.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub injected_env: BTreeSet<String>,
    pub pass_env: Vec<String>,
    pub stop_grace_seconds: u64,
    /// Per-component hook deadline; omitted when unset, so existing
    /// snapshots keep their digest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hook_timeout_seconds: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub engine: Option<Engine>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compose_file: Option<String>,
    pub services: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    pub args: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub container_port: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub serve_dir: Option<String>,
    // Omitted when unset so existing snapshots keep their digest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry_path: Option<String>,

    // Omitted when false so existing snapshots keep their digest.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub spa_fallback: bool,
    pub cache_inputs: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build_output: Option<String>,
    pub cache_env: Vec<String>,
    pub template_inputs: Vec<String>,
    /// Omitted when unset, so existing snapshots keep their digest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template_keep: Option<usize>,
    /// Omitted when false or empty, so a snapshot without optional
    /// components keeps the digest it had before E20.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub optional: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub enabled_by: Vec<String>,
    /// Per-path routes (#1296). Omitted when empty, so existing snapshot
    /// digests are unchanged.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<PathRouteSpec>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComponentCommands {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub build: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provision: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stop: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub destroy: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub template: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub template_destroy: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub activity_probe: Option<String>,
}

/// Default grace between SIGTERM and SIGKILL when stopping a process group.
pub const DEFAULT_STOP_GRACE_SECONDS: u64 = 10;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompileError {
    UnknownProfile(String),
    /// The file has validation errors; compile only runs on a valid file.
    Invalid,
}
