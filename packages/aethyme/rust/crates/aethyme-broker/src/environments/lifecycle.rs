//! Lease-bound environment lifecycle (#1211).
//!
//! `up` reserves, provisions, starts and health-checks an environment;
//! `down` destroys it. Three rules carry the leak fix:
//!
//! 1. **Release only after destroy.** An environment's leases are released
//!    only once every component's destroy succeeded. A failed destroy leaves
//!    the environment `destroy_failed` with its leases held and the error
//!    visible, and generic `resources release` / `reconcile` refuse leases an
//!    environment owns (`environment_owned`). `env destroy --abandon --reason`
//!    is the one escape hatch, and it is recorded.
//! 2. **Destroy before the worktree goes.** Hook scripts usually live in the
//!    worktree, so destroy runs before any worktree removal: the broker's
//!    common removal point calls [`destroy_for_worktree`] and refuses to
//!    remove a worktree whose environments could not be destroyed.
//! 3. **Worktree already gone.** After a crash plus a manual `rm -rf`, the
//!    orphan sweep destroys from a temporary export of the recorded commit
//!    (`git archive`, no worktree registration); compose and container
//!    destroys act on recorded ids and need no files.
//!
//! Every external step is preceded by a durable phase (write-ahead), so a
//! crash leaves a record that says what may exist.

use super::exec::DriverError;
use super::store::{EnvironmentStore, StoreError};
use crate::resources::{HostResourceCoordinator, HostResourceError};
use std::path::PathBuf;
use std::time::Duration;

mod bindings;
mod bring_up;
mod context;
mod down;
mod errors;
mod export;
mod grants;
mod progress;
mod provision;
mod reconfigure;
mod reconfigure_plan;
mod release;
mod start;
mod sweep;
mod up;
mod worktree;

pub(super) use bindings::bindings_from;
pub use bindings::component_urls;
pub(crate) use errors::destroy_retry_backoff_ms;
pub(super) use export::{export_commit, now_ms};
pub use grants::read_grant;
use grants::remove_grant;
pub(super) use grants::write_grant;
use reconfigure_plan::holds_data;
pub use worktree::{destroy_for_worktree, destroy_for_worktree_with, environment_owning_lease};

pub const RESERVATION_GRANT: &str = "reservation.grant.json";

pub const CAPACITY_GRANT: &str = "capacity.grant.json";

/// Destroy retries the supervisor makes before waiting for an operator.
pub const MAX_DESTROY_RETRIES: usize = 5;

/// Longest an [`Lifecycle::exclusive`] key is held before it lapses.
pub const EXCLUSIVE_KEY_TTL_SECONDS: u64 = 1800;

#[derive(Debug, thiserror::Error)]
pub enum LifecycleError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("host resources: {0}")]
    Resources(#[from] HostResourceError),
    #[error("{0}")]
    Driver(#[from] DriverError),
    #[error("environment {env_id} is {phase}; {next}")]
    WrongPhase {
        env_id: String,
        phase: &'static str,
        next: String,
    },
    #[error(
        "environment {env_id} was brought up from a different profile snapshot; pass --reconfigure to destroy and recreate it"
    )]
    ReconfigureRequired { env_id: String },
    #[error(
        "reconfiguring environment {env_id} would destroy the data of {}; pass --recreate <component> for each to confirm",
        components.join(", ")
    )]
    RecreateRequired {
        env_id: String,
        components: Vec<String>,
    },
    #[error("environment {env_id} is {phase}; only an active environment restarts")]
    NotActive { env_id: String, phase: &'static str },
    /// Approval is required for these commands and was not given.
    #[error("{0}")]
    NotApproved(#[from] crate::broker::gate_trust::environment::ApprovalRefusal),
    #[error("{0}")]
    Io(String),
}

/// Everything a lifecycle operation touches. Paths are injectable so tests
/// never use real host state.
pub struct Lifecycle {
    pub store: EnvironmentStore,
    pub coordinator: HostResourceCoordinator,
    /// `<host state>/environments`.
    pub root: PathBuf,
    /// Recorded as `holder_pid` on leases: the supervisor when one runs.
    pub holder_pid: Option<u32>,
    pub hook_timeout: Duration,
    pub actor: String,
}

pub struct UpOptions {
    pub wait: Duration,
    pub reconfigure: bool,
    /// Components whose data a reconfigure may destroy (E20).
    pub recreate: Vec<String>,
}

/// How a recompiled snapshot differs from the one an environment runs
/// (E20), component by component.
#[derive(Debug)]
struct Reconfigure {
    kept: Vec<String>,
    changed: Vec<String>,
    removed: Vec<String>,
    added: Vec<String>,
    /// Same namespace and port keys: the reservation lease still fits, so
    /// the environment can be reconfigured in place.
    same_reservation: bool,
    /// Nothing but the component list differs.
    same_environment: bool,
}
