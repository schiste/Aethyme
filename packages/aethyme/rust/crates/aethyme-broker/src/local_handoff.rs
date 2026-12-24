//! Explicit Local controlled generation handoff (#678).
//! Native handles cannot be deserialized. Receipts never recreate live authority.

use crate::collaboration_state::CollaborationStore;
use crate::file_lock::{ExclusiveFileLock, open_lock_file};
use crate::local_acceptance::{self as acceptance, QualifiedAcceptance};
use crate::local_generation::{self as generation, PreparedGeneration};
use crate::local_source_transport::GitCarrier;
use crate::local_target::{self as target, ControllerOwner};
use crate::{Broker, collaboration_archive as archive, collaboration_gc as gc};
use aethyme_contracts::experimental_v0::{FieldKind, FieldSpec, Record, RecordId, RecordSchema};
#[cfg(unix)]
pub use native::dispatch;
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

mod appointment;
mod command;
mod current_agent;
#[cfg(unix)]
mod native;
mod polling;
mod preparation;
mod records;
mod retained;
#[cfg(test)]
mod tests;
mod values;

use appointment::agent_current;
pub use appointment::appoint;
use appointment::session_lock;
use current_agent::check_target;
pub use current_agent::current_agent;
pub use polling::poll_command;
#[cfg(test)]
use polling::poll_command_with;
use preparation::mapping;
pub use preparation::prepare;
pub use preparation::show;
use records::decode;
use records::pin;
use records::record;
use records::schema;
pub use retained::retain_old_attachment;
pub use retained::retain_unknown_dispatch;
use values::id;
use values::invalid;
use values::now;
use values::token;

pub const PROFILE: &str = "aethyme.handoff.native-unix-command/provisional-v0";

static REQUEST: RecordSchema = schema("aethyme.handoff-request/provisional-v0");

static ADOPTION: RecordSchema = schema("aethyme.adoption-receipt/provisional-v0");

#[cfg(unix)]
static DISPATCH: RecordSchema = schema("aethyme.agent-dispatch/provisional-v0");

#[derive(Debug, thiserror::Error)]
pub enum HandoffError {
    #[error("invalid handoff: {0}")]
    Invalid(String),
    #[error("agent or generation is stale")]
    Stale,
    #[error("agent command has not settled; retain its old attachment explicitly")]
    Busy,
    #[error("dispatch liveness is unknown; inspection cannot authorize a relaunch")]
    Unknown,
    #[error("native acknowledgment deadline expired")]
    Deadline,
    #[error("handoff is not available")]
    Missing,
    #[error("this controlled executor profile requires Unix")]
    Unsupported,
    #[error(transparent)]
    Target(#[from] target::TargetError),
    #[error(transparent)]
    Acceptance(#[from] acceptance::AcceptanceError),
    #[error(transparent)]
    Generation(#[from] generation::GenerationError),
    #[error(transparent)]
    Archive(#[from] archive::ArchiveError),
    #[error(transparent)]
    Gc(#[from] gc::GcError),
    #[error(transparent)]
    Contract(#[from] aethyme_contracts::experimental_v0::RecordError),
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// Process-local appointment. The owner and OS lock, not a stored nonce, issue it.
pub struct Agent {
    project: PathBuf,
    target: String,
    session: String,
    nonce: String,
    epoch: crate::local_authority::Epoch,
    _lock: ExclusiveFileLock,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RequestSpec {
    pub profile: String,
    pub operation: String,
    pub target: String,
    pub revision: String,
    pub epoch: String,
    pub session: String,
    pub agent_nonce: String,
    pub generation: String,
    pub prepared_receipt: String,
    pub source: String,
    pub absolute_root: PathBuf,
    pub acceptance_binding: String,
    pub expires_ms: i64,
}

/// Historical offer returned by inspection, never accepted by the dispatch API.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandoffView {
    pub id: RecordId,
    pub request: RequestSpec,
    pub state: String,
    pub receipt: Option<RecordId>,
}

/// Non-deserializable request issued under actual current authority.
pub struct PreparedHandoff {
    id: RecordId,
    spec: RequestSpec,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandSpec {
    pub executable: PathBuf,
    pub arguments: Vec<String>,
    pub acknowledgment_ms: u32,
}

#[cfg(unix)]
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DispatchSpec {
    profile: String,
    handoff: String,
    command: CommandSpec,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdoptionSpec {
    pub profile: String,
    pub handoff: String,
    pub dispatch: String,
    pub generation: String,
    pub source: String,
    pub session: String,
    pub agent_nonce: String,
    pub epoch: String,
    pub absolute_root: PathBuf,
    pub native_pid: u32,
}

/// Native Child ownership, not its stored PID, accounts for this direct process.
/// Detached descendants remain possible and old roots are never retired here.
pub struct RunningCommand {
    child: std::process::Child,
    dispatch: RecordId,
    handoff: RecordId,
    generation: RecordId,
    session: String,
    nonce: String,
    epoch: crate::local_authority::Epoch,
    project: PathBuf,
    root: PathBuf,
    settled: bool,
}

#[cfg(not(unix))]
#[allow(clippy::too_many_arguments)]
pub fn dispatch(
    _store: &mut CollaborationStore,
    _owner: &ControllerOwner,
    _agent: &Agent,
    _broker: &mut Broker,
    _carrier: &GitCarrier,
    _grant: &QualifiedAcceptance<'_>,
    _request: &PreparedHandoff,
    _command: CommandSpec,
) -> Result<RunningCommand, HandoffError> {
    Err(HandoffError::Unsupported)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Completion {
    Running,
    Current(i32),
    Historical(i32),
}

/// Hold this native epoch and database writer reservation through consumption
/// of current agent data. Handoff and target mutations cannot cross this guard.
/// The target owner also remains borrowed. It carries no verification, source
/// acceptance, publication, or ordinary broker submit permission.
pub struct CurrentAgentGuard<'a> {
    _epoch: crate::local_authority::Guard,
    _transaction: rusqlite::Transaction<'a>,
    _owner: &'a ControllerOwner,
    _agent: &'a Agent,
    expires_ms: i64,
}
