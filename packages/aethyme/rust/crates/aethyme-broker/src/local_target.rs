//! Provisional Local L5 target model (#666). A trusted local operator appoints
//! an issuer; its guard is scoped to one project and target and holds an OS
//! process lock. This is cooperative same-user authority, not authentication
//! across machines or protection against arbitrary direct SQLite writers.
//!
//! Selection produces an immutable canonical record, with retained inputs.
//! Incoming captures cannot change the active revision. Execution scheduling,
//! verified evidence, provider acceptance and restore authority are separate
//! packages; this model never manufactures a delivered disposition.

use crate::collaboration_archive::{self as archive, ArchiveError, ObjectDigest};
use crate::collaboration_gc::archive_use;
use crate::collaboration_state::CollaborationStore;
use crate::file_lock::{ExclusiveFileLock, open_lock_file};
use aethyme_contracts::experimental_v0::{
    FieldKind, FieldSpec, Record, RecordId, RecordSchema, SourceSnapshotId,
};
pub use revision::{D10_TARGET_PROFILE, D10RevisionBindings, D10RevisionPin};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

mod artifacts;
mod controller;
mod loading;
mod normalizing;
mod owner;
mod phases;
mod proposal_checks;
mod proposals;
mod release;
mod revision;
#[cfg(test)]
mod revision_tests;
mod selection;
#[cfg(test)]
pub(crate) mod tests;
mod transitions;

pub(crate) use artifacts::ArtifactRetentionPermit;
pub(crate) use artifacts::artifact_objects_are_retained;
pub use artifacts::retain_artifacts;
pub(crate) use artifacts::retain_artifacts_under_guards;
pub use controller::acquire_controller;
use controller::validate_owner;
use controller::validate_owner_issuer;
use controller::validate_owner_project;
pub use loading::load_revision;
pub(crate) use loading::load_revision_history_under_response;
pub(crate) use loading::load_revision_under_response;
pub(crate) use loading::validate_d10_file_namespace;
use normalizing::nonempty;
#[cfg(test)]
use normalizing::normalize;
use normalizing::normalize_with_d10;
use normalizing::record_id;
pub(crate) use owner::authorize;
use proposal_checks::require_snapshot;
#[cfg(test)]
use proposal_checks::require_snapshot_with_limits;
use proposal_checks::validate_d10_proposal;
pub(crate) use proposal_checks::validate_proposal;
pub use proposals::propose_revision;
pub use proposals::propose_revision_with_d10_bindings;
use proposals::validate_proposal_inner;
pub use release::release_revision;
pub use selection::dispositions;
pub use selection::select_revision;
pub use selection::status;
pub use transitions::resume;
pub use transitions::transition;

pub const TARGET_REVISION_SCHEMA_NAME: &str = "aethyme.target-revision/provisional-v0";

pub static TARGET_REVISION_SCHEMA: RecordSchema = RecordSchema {
    name: TARGET_REVISION_SCHEMA_NAME,
    fields: &[
        FieldSpec {
            name: "target",
            required: true,
            kind: FieldKind::String,
            capability: None,
        },
        FieldSpec {
            name: "issuer",
            required: true,
            kind: FieldKind::String,
            capability: None,
        },
        FieldSpec {
            name: "spec",
            required: true,
            kind: FieldKind::Opaque,
            capability: None,
        },
        FieldSpec {
            name: "revision_bindings",
            required: false,
            kind: FieldKind::Opaque,
            capability: None,
        },
    ],
    capabilities: &[],
};

/// Exact retained lineage plus the provisional composer's dependency semantics.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RequestedContribution {
    pub id: String,
    pub lineage: String,
    pub requires: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub atomic_group: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision_of: Option<String>,
    pub derived_from: Vec<String>,
}

/// Immutable issuer-authorized input. Record references use #653's exact ID
/// encoding; the acceptance policy and inherited requirements are pinned,
/// not a mutable path. Selection order remains significant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TargetSpec {
    pub objective_authorization: String,
    pub objective: String,
    pub baseline: String,
    pub contributions: Vec<RequestedContribution>,
    pub selected: Vec<String>,
    pub requirements: Vec<String>,
    pub acceptance_policy: String,
    pub composer_profile: String,
}

impl TargetSpec {
    pub(crate) fn catalog(&self) -> Result<Vec<crate::composer::ContributionSpec>, TargetError> {
        self.contributions
            .iter()
            .map(|c| {
                Ok(crate::composer::ContributionSpec {
                    id: c.id.clone(),
                    lineage: Some(record_id(&c.lineage)?),
                    requires: c.requires.clone(),
                    atomic_group: c.atomic_group.clone(),
                    revision_of: c.revision_of.clone(),
                    derived_from: c.derived_from.clone(),
                })
            })
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetRevision {
    pub id: RecordId,
    pub target: String,
    pub issuer: String,
    pub spec: TargetSpec,
    pub revision_bindings: Option<D10RevisionBindings>,
}

/// Read-only view of a target revision used to render historical waves and
/// dispositions. It carries no D10 binding references that could authorize a
/// later action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TargetRevisionHistory {
    pub(crate) id: RecordId,
    pub(crate) target: String,
    pub(crate) issuer: String,
    pub(crate) spec: TargetSpec,
}

/// The full model, including later acceptance phases. The current runtime
/// refuses to enter acceptance phases without the future trusted integration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Disabled,
    Idle,
    Admitting,
    WaveFrozen,
    Composing,
    Verifying,
    ReadyForAcceptance,
    AwaitingProviderOrReview,
    Accepted,
    PublicationConfirmed,
    WaitingForInput,
    WaitingForCapacity,
    WaitingForBudget,
    BlockedRequirement,
    BlockedTargetDrift,
    StopRequested,
    Stopped,
    OutcomeUnknown,
}

/// These are accounting states, never verification or acceptance claims.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Disposition {
    Pending,
    InWave,
    Delivered,
    Blocked,
    Unsupported,
    Excluded,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContributionDisposition {
    pub contribution: String,
    pub status: Disposition,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControllerStatus {
    pub revision: Option<RecordId>,
    pub phase: Phase,
    pub resume_phase: Option<Phase>,
    pub version: i64,
}

/// Not clonable. Dropping the guard or process releases the target lock.
#[derive(Debug)]
pub struct ControllerOwner {
    project_dir: PathBuf,
    target: String,
    issuer: String,
    _lock: ExclusiveFileLock,
    epoch: crate::local_authority::Epoch,
}

#[derive(Debug, thiserror::Error)]
pub enum TargetError {
    #[error("invalid target: {0}")]
    Invalid(String),
    #[error("another local controller holds this target")]
    ControllerBusy,
    #[error("issuer or project does not match the appointed target owner")]
    Unauthorized,
    #[error("target or revision is missing")]
    Missing,
    #[error("active target is frozen; propose a new revision after it stops or completes")]
    Frozen,
    #[error("transition is not allowed from {from:?} to {to:?}")]
    Transition { from: Phase, to: Phase },
    #[error("controller state changed since the caller observed it")]
    StaleVersion,
    #[error("trusted verification/provider integration is unavailable")]
    VerificationUnavailable,
    #[error("trusted project identity binding is unavailable for D10 revisions")]
    RevisionBindingUnsupported,
    #[error("D10 selected inputs have a FileId namespace conflict: {0}")]
    FileNamespaceConflict(String),
    #[error("released revisions cannot be selected; authorize a new revision")]
    Released,
    #[error("corrupt target state: {0}")]
    Corrupt(String),
    #[error("target selection refused: {reason:?}: {detail}")]
    SelectionRefused {
        reason: crate::composition::Refusal,
        detail: String,
    },
    #[error(transparent)]
    Authority(#[from] crate::local_authority::AuthorityError),
    #[error(transparent)]
    Sensitive(#[from] crate::collaboration_sensitive::SensitiveError),
    #[error(transparent)]
    Compose(#[from] crate::composer::ComposeError),
    #[error(transparent)]
    Archive(#[from] ArchiveError),
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}
