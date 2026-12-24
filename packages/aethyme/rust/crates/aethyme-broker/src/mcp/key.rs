//! Which copy of a server a caller gets, and the key that names one server.
//!
//! Agents test servers on branches. An entry names a stable copy (the main
//! checkout, never a session worktree); a caller inside a broker session
//! worktree of the same repository gets that worktree's copy instead when
//! the worktree's `source` or lockfiles differ from the stable ones, or when
//! it asks with `--from-worktree`. Otherwise it gets the stable copy.
//!
//! The key hashes what makes two servers interchangeable: the resolved argv
//! and working directory (paths inside the chosen copy are written relative
//! to it, so two worktrees holding the same tree agree); the identity of
//! executables outside the copy; the content of the entry script inside it,
//! the resolved package's name and version and the copy's lockfiles; the
//! `source` tree's content; the flavour, mode and transport; for repository
//! entries, the repository; and the values the server receives beyond the
//! default inherited set (`env_allow` values and the env file), as an HMAC
//! under the per-host secret so nothing printed or recorded reveals them.
//! Sessions whose trees are identical share a key; different branches get
//! different keys, and so different servers once servers are shared.
//!
//! In `mode = "direct"` a failed identity never blocks a start: the plan
//! records the failure, marks the key incomplete and goes on.

use super::checkouts::{Checkout, Checkouts};
use super::config::{Entry, EnvInherit, Mode, Scope, Transport, inherited_by_default};
use super::identity::{self, DEFAULT_LIMITS, Limits};
use super::resolve::{Resolution, ResolveInput, resolve};
use super::secret;
use serde::Serialize;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Instant;

mod caller;
mod choose_copy;
mod compute;
mod compute_key;
mod copy;
mod environment;
mod plan;

pub use choose_copy::choose_copy;
use compute::{KeyInputs, env_values_identity, environment_identity, normalized};
use compute_key::compute_key;
use environment::elapsed_ms;
pub use environment::server_environment;
pub use plan::plan;

/// What `connect`, `resolve` and `status` read from the caller.
pub struct Caller {
    pub cwd: PathBuf,
    pub path_env: Option<OsString>,
    pub npm_cache: Option<PathBuf>,
    pub from_worktree: bool,
    /// The caller's whole environment; the server gets a filtered copy.
    pub env: Vec<(OsString, OsString)>,
    /// The per-host HMAC key for value-derived key parts.
    pub key_secret: Vec<u8>,
    /// Why the per-host secret could not be used, when it could not: the key
    /// then holds per-process random bytes and must never be shared.
    pub key_secret_error: Option<String>,
    /// Where source identities are cached, if anywhere.
    pub identity_cache: Option<PathBuf>,
    pub limits: Limits,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CopyKind {
    Stable,
    Worktree,
}

#[derive(Debug, Clone, Serialize)]
pub struct CopyChoice {
    pub kind: CopyKind,
    /// Why this copy: a stable code.
    pub reason: &'static str,
    /// The caller's session worktree, when it is in one.
    pub session_worktree: Option<PathBuf>,
    /// The checkout holding the entry's stable copy, when it is in one.
    pub stable_root: Option<PathBuf>,
    pub stable_source_identity: Option<String>,
    pub worktree_source_identity: Option<String>,
    /// Why the choice fell back to the stable copy, when it did.
    pub note: Option<String>,
    #[serde(skip)]
    pub identity_cache_hits: u64,
}

/// Environment for the server. `Debug` shows the count only: values may be
/// credentials.
#[derive(Clone, Default)]
pub struct EnvValues(pub Vec<(OsString, OsString)>);

/// Everything needed to start one server, without starting it.
#[derive(Debug, Clone, Serialize)]
pub struct Plan {
    pub name: String,
    pub scope: Scope,
    pub mode: Mode,
    pub transport: Transport,
    pub flavour: String,
    pub copy: CopyChoice,
    /// The server's working directory (the caller's when the entry has none).
    pub cwd: PathBuf,
    pub env_file: Option<PathBuf>,
    /// HMAC of the env file under the per-host secret.
    pub env_file_identity: Option<String>,
    pub env_inherit: EnvInherit,
    pub env_allow: Vec<String>,
    /// Names the server receives; values are never printed.
    pub environment_names: Vec<String>,
    #[serde(skip)]
    pub environment: EnvValues,
    pub source: Option<PathBuf>,
    pub source_identity: Option<String>,
    pub lockfile_identity: Option<String>,
    pub resolution: Resolution,
    pub key: String,
    pub key_short: String,
    /// False when an identity failed in direct mode and was left out.
    pub key_complete: bool,
    pub notes: Vec<String>,
    pub phases_ms: BTreeMap<&'static str, u64>,
}

/// A plan that could not be made.
#[derive(Debug, Clone, Serialize)]
pub struct PlanFailure {
    pub code: &'static str,
    pub message: String,
    pub phases_ms: BTreeMap<&'static str, u64>,
}
