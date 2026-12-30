//! Runtime drivers (#1210): how one component is provisioned, started,
//! probed, stopped and destroyed.
//!
//! Drivers are an internal trait, not a plugin ABI. Each one records the
//! identity of what it started -- `(pid, pgid, start_time)` for a process,
//! full container ids for an engine -- and every later stop, destroy or
//! observation acts only on that recorded identity. When identity cannot be
//! proven the driver refuses with `identity_unproven` and signals nothing.
//!
//! Containers are labelled `aethyme.repo`, `aethyme.env` and
//! `aethyme.component`, so anything a crash leaves behind is still found by
//! the existing reviewed `broker doctor plan` debris path.
//!
//! `static` components are served by the environment proxy (#1214); until it
//! exists their driver only checks that `serve_dir` exists.

use super::compile::{CompiledComponent, CompiledEnvironment};
use super::exec::{Bindings, DriverError};
use super::identity::{Observation, ProcessIdentity};
use super::spec::Engine;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;
use std::time::Duration;

mod compose;
mod compose_project;
mod compose_resources;
mod container;
mod container_lookup;
mod container_removal;
mod context;
mod context_hooks;
mod health;
mod hooks;
mod process;
mod process_support;
mod readiness;
mod static_files;

pub use compose_project::project_name;
use compose_project::yaml_scalar;
pub(super) use container_removal::remove_project_container_with_retry;
#[cfg(test)]
pub(super) use health::probe_http;
pub use health::{driver_for, probe};
use process_support::{mismatched, remove_file_if_present, terminate_group};
pub use readiness::wait_healthy;

const LABEL_REPO: &str = "aethyme.repo";

const LABEL_ENV: &str = "aethyme.env";

const LABEL_COMPONENT: &str = "aethyme.component";

const PROBE_TIMEOUT: Duration = Duration::from_secs(2);

/// After SIGKILL, how long a group may take to disappear before stop is
/// reported as unproven.
const KILL_SETTLE: Duration = Duration::from_secs(5);

/// What a driver started, as recorded on the component row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ComponentIdentity {
    Process(ProcessIdentity),
    Containers {
        engine: Engine,
        #[serde(skip_serializing_if = "Option::is_none")]
        project: Option<String>,
        ids: Vec<String>,
    },
    /// Nothing runs (`hooks`, `static`).
    None,
}

/// Everything a driver needs for one component.
pub struct DriverContext<'a> {
    pub environment: &'a CompiledEnvironment,
    pub component: &'a CompiledComponent,
    pub bindings: &'a Bindings,
    pub attempt: u32,
    /// `<host state>/environments/<env_id>`.
    pub directory: PathBuf,
    pub hook_timeout: Duration,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Health {
    Healthy,
    NotYet(String),
}

pub trait Driver {
    /// Once per environment: create durable resources. Returns a receipt.
    fn provision(&self, ctx: &DriverContext<'_>) -> Result<Option<Value>, DriverError> {
        match &ctx.component.commands.provision {
            Some(text) => ctx.hook("provision", text),
            None => Ok(None),
        }
    }
    /// Start and return the identity to record before anything else happens.
    fn start(&self, ctx: &DriverContext<'_>) -> Result<ComponentIdentity, DriverError>;
    /// Stop what `identity` names, releasing its memory but keeping its data.
    fn stop(
        &self,
        ctx: &DriverContext<'_>,
        identity: &ComponentIdentity,
    ) -> Result<(), DriverError>;
    /// Remove everything this component created. Idempotent.
    fn destroy(
        &self,
        ctx: &DriverContext<'_>,
        identity: Option<&ComponentIdentity>,
    ) -> Result<(), DriverError>;
    /// Whether the recorded identity still exists. Never signals.
    fn observe(&self, ctx: &DriverContext<'_>, identity: &ComponentIdentity) -> Observation;
}

// ---------------------------------------------------------------- process

pub struct ProcessDriver;

// ---------------------------------------------------------------- hooks

pub struct HooksDriver;

// ---------------------------------------------------------------- static

pub struct StaticDriver;

pub struct ComposeDriver;

// ---------------------------------------------------------------- container

pub struct ContainerDriver;
