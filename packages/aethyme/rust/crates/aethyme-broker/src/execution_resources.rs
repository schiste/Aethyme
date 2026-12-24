//! Host admission and durable exact-resource inventory for Local execution.
//! Capacity uses the existing host coordinator. Unknown daemon work keeps its
//! reservation; the host process disappearing is not proof of Docker teardown.

use crate::collaboration_archive::ObjectDigest;
use crate::collaboration_state::CollaborationStore;
use crate::execution_snapshot::ExecutionSnapshot;
use crate::local_budget::{self as budget, Attempt, Units};
use crate::local_target::{self as target, ControllerOwner};
use crate::resources::{
    HOST_RESOURCE_REQUEST_SCHEMA_VERSION, HostResourceCoordinator, HostResourceGrant,
    HostResourceKind, HostResourceRequest, HostResourceRequirement,
};
use serde::{Deserialize, Serialize};
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

mod admission_checks;
mod admissions;
mod directories;
mod envelope;
mod journal_files;
#[cfg(test)]
#[path = "local_qualification.rs"]
mod qualification;
mod run_admit;
mod run_finish;
mod run_intent;
mod run_journal;
mod subjects;
#[cfg(test)]
pub(crate) mod tests;

use admission_checks::host_floor;
use admission_checks::request;
pub(crate) use admissions::Admission;
use directories::create_private_directory;
use directories::private_directory;
use directories::safe_run;
pub(crate) use envelope::build_envelope;
pub(crate) use envelope::verify_envelope;
use journal_files::lock;
use journal_files::save;
pub(crate) use run_finish::Run;
pub use subjects::CacheSubject;

const MIB: u64 = 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum ResourceError {
    #[error("infrastructure deferred: {0}")]
    Deferred(String),
    #[error("execution resource authority is stale or mismatched")]
    Stale,
    #[error("cross-candidate result reuse is disabled")]
    CacheDisabled,
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Host(#[from] crate::resources::HostResourceError),
    #[error(transparent)]
    Budget(#[from] budget::BudgetError),
    #[error(transparent)]
    Target(#[from] target::TargetError),
}

/// Appointed by the trusted host operator. Both paths must be absolute/private;
/// journals live beside host state, outside collaboration backup scope.
#[derive(Debug, Clone)]
pub struct ResourcePolicy {
    pub host_state: PathBuf,
    pub temporary_root: PathBuf,
    pub runtime: String,
    pub daemon: String,
    pub meter_image: String,
    pub memory_mib: u32,
    pub disk_mib: u32,
    pub process_slots: u32,
    pub job_slots: u32,
    pub host_floor_bytes: u64,
    pub daemon_floor_bytes: u64,
}

/// Conservative aggregate limits, including helpers and artifact/tar copies.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Envelope {
    pub memory: u64,
    pub disk: u64,
    pub pids: u32,
    pub jobs: u32,
    pub time_ms: u64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ObjectKind {
    Container,
    Volume,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Object {
    pub kind: ObjectKind,
    pub name: String,
    pub id: Option<String>,
    pub generation: String,
    pub removed: bool,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Journal {
    pub schema: u32,
    pub run: String,
    pub runtime: String,
    pub daemon: String,
    pub endpoint: String,
    pub execution: String,
    pub reservation: String,
    pub attempt: u32,
    pub epoch: String,
    pub envelope: Envelope,
    pub request: HostResourceRequest,
    pub grant: Option<HostResourceGrant>,
    pub objects: Vec<Object>,
    pub cleaned: bool,
    pub settled: bool,
}

impl Drop for Run {
    fn drop(&mut self) {
        if !self.journal.cleaned
            && let Some(grant) = &self.journal.grant
        {
            crate::warn_unrecorded(
                "quarantine unknown Local execution capacity",
                self.coordinator.quarantine(
                    &grant.lease.lease_id,
                    grant.lease.generation,
                    &grant.ownership_token,
                ),
            );
        }
    }
}
