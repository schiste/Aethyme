//! Provisional cooperative Local authority fencing (#669).
//! The witness is outside a project's restorable directory. Operators must
//! preserve it and freeze ingress before announced restore; arbitrary whole-
//! host rollback, hostile same-user writers and external effects are unqualified.

use crate::collaboration_state::{CollaborationStateError, CollaborationStore, sync_directory};
use crate::file_lock::{ExclusiveFileLock, open_lock_file};
use aethyme_contracts::experimental_v0::RecordId;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

mod guards;
mod inspection;
mod late_outcomes;
#[cfg(test)]
mod tests;
mod transitions;
mod witness_checks;
mod witness_file;

pub(crate) use guards::acquire;
pub(crate) use guards::archive_guard;
pub(crate) use guards::frozen_guard;
pub(crate) use guards::guard;
use inspection::checkpoint;
pub(crate) use inspection::inspect;
pub use inspection::status;
pub(crate) use inspection::verify_frozen_checkpoint;
pub use late_outcomes::HistoricalObservation;
pub use late_outcomes::historical_outcomes;
pub use late_outcomes::record_late_outcome;
#[cfg(test)]
use late_outcomes::record_late_outcome_with;
pub use transitions::complete_interrupted_freeze;
pub use transitions::freeze;
#[cfg(test)]
use transitions::quarantine;
pub use transitions::resume;
use witness_checks::bound;
use witness_checks::fresh_epoch;
use witness_checks::matching;
use witness_checks::write;
use witness_file::directory;
use witness_file::directory_for;
use witness_file::prepare;
use witness_file::read;

// A 4096-byte reason/detail may require six JSON bytes per escaped byte.
const MAX_FILE_BYTES: usize = 32 * 1024;

const INITIAL_INSTALLATION_INTERRUPTED: &str = "initial installation interrupted";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Epoch(String);

impl Epoch {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Active,
    Frozen,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WitnessOrigin {
    InitialInstallation,
    OperatorFreeze,
    Resume,
    Active,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Witness {
    pub version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<WitnessOrigin>,
    pub epoch: Epoch,
    pub status: Status,
    pub checkpoint: Option<String>,
    pub reason: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum AuthorityError {
    #[error("Local authority is frozen; ingress must remain closed")]
    Frozen,
    #[error("Local authority epoch or data checkpoint differs; reconcile before resuming")]
    Stale,
    #[error("Local authority witness is missing or invalid: {0}")]
    Invalid(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    State(#[from] CollaborationStateError),
}

/// Lifetime guard shared by all controller mutations. Freeze waits for admitted
/// library operations to finish, then closes ingress before changing the DB.
#[derive(Debug)]
pub(crate) struct Guard {
    project_dir: PathBuf,
    epoch: Option<Epoch>,
    active: bool,
    _file: File,
}

impl Guard {
    pub(crate) fn covers_active(&self, store: &CollaborationStore, epoch: &Epoch) -> bool {
        self.project_dir == store.project_dir() && self.active && self.epoch.as_ref() == Some(epoch)
    }
}
