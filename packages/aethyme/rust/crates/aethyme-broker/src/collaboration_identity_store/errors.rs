//! Identity store errors and their stable codes.

use super::*;

impl ResolvedContributionRevision {
    /// Archive objects for the exact identity proof: each revision record
    /// and its immutable brief when present, including this revision.
    pub fn identity_proof_object_digests(&self) -> &BTreeSet<ObjectDigest> {
        &self.identity_proof_object_digests
    }
}

#[derive(Debug, Error)]
pub enum IdentityStoreError {
    #[error(
        "local collaboration store schema {actual} is below the required schema {REQUIRED_SCHEMA}"
    )]
    UnsupportedSchema { actual: i64 },
    #[error("local project has not been explicitly bound")]
    Unbound,
    #[error("approved project binding belongs to a different local store")]
    ForeignStore,
    #[error("local project binding or identity history is corrupt: {0}")]
    Corrupt(String),
    #[error("bounded identity replay is limited to {MAX_REPLAY_REVISIONS} revisions")]
    ReplayLimit,
    #[error(
        "bounded identity replay exceeds its aggregate archive or identity-state allocation budget"
    )]
    ReplayByteLimit,
    #[error("duplicate revision pin {0}")]
    DuplicateRevisionPin(String),
    #[error("archive use guard belongs to a different project store")]
    ForeignArchiveUse,
    #[error("could not acquire the per-project revision writer lock at {path}: {source}")]
    RevisionWriterLock {
        path: std::path::PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("could not acquire the shared archive-use lock at {path}: {source}")]
    ArchiveLock {
        path: std::path::PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("revision {0} is not retained in the approved local project")]
    UnknownRevision(String),
    #[error("capture operation {0} has no retained committed receipt")]
    UnknownCaptureOperation(String),
    #[error("legacy capture lineage {0} is ambiguous across logical contributions")]
    AmbiguousCaptureLineage(String),
    #[error(
        "the capture operation or revision head changed while the revision was prepared; retry the same operation"
    )]
    ConcurrentRevision,
    #[error("could not mint a logical ContributionId: {0}")]
    Randomness(#[source] std::io::Error),
    #[error("snapshot identity is unknown: {snapshot}: {reason:?}")]
    UnknownSnapshot {
        snapshot: String,
        reason: IdentityStateUnknownReason,
    },
    #[error("archive error: {0}")]
    Archive(#[from] archive::ArchiveError),
    #[error("SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("sensitive response refused: {0}")]
    Sensitive(#[from] crate::collaboration_sensitive::SensitiveError),
    #[error("project identity error: {0}")]
    Project(#[from] aethyme_contracts::experimental_v0::ProjectIdentityError),
    #[error("contribution revision error: {0}")]
    Revision(#[from] aethyme_contracts::experimental_v0::ContributionRevisionError),
    #[error("brief record error: {0}")]
    Brief(#[from] aethyme_contracts::experimental_v0::brief::BriefErrors),
    #[error("source snapshot error: {0}")]
    Snapshot(#[from] aethyme_contracts::experimental_v0::SourceSnapshotError),
}

impl IdentityStoreError {
    /// Stable machine-readable code for CLI and typed context error mapping.
    pub fn code(&self) -> &'static str {
        match self {
            Self::UnsupportedSchema { .. } => "unsupported_schema",
            Self::Unbound => "project_unbound",
            Self::ForeignStore => "foreign_store",
            Self::Corrupt(_) => "corrupt_state",
            Self::ReplayLimit => "identity_replay_limit",
            Self::ReplayByteLimit => "identity_replay_byte_limit",
            Self::DuplicateRevisionPin(_) => "duplicate_revision_pin",
            Self::ForeignArchiveUse => "foreign_archive_guard",
            Self::RevisionWriterLock { .. } => "revision_writer_lock",
            Self::ArchiveLock { .. } => "archive_lock",
            Self::UnknownRevision(_) => "unknown_revision",
            Self::UnknownCaptureOperation(_) => "unknown_capture_operation",
            Self::AmbiguousCaptureLineage(_) => "ambiguous_capture_lineage",
            Self::ConcurrentRevision => "concurrent_revision",
            Self::Randomness(_) => "io",
            Self::UnknownSnapshot { reason, .. } => match reason {
                IdentityStateUnknownReason::SnapshotNotRetained => "snapshot_not_retained",
                IdentityStateUnknownReason::NoValidatedHistory => "identity_history_unknown",
                IdentityStateUnknownReason::CompetingHistories => "identity_history_conflict",
                IdentityStateUnknownReason::HistoryDependsOnUnretainedCapture => {
                    "identity_history_unretained"
                }
            },
            Self::Archive(error) => error.code(),
            Self::Sqlite(_) => "sqlite",
            Self::Sensitive(error) => match error {
                crate::collaboration_sensitive::SensitiveError::Quarantined => {
                    "sensitive_quarantined"
                }
                crate::collaboration_sensitive::SensitiveError::Mismatch => {
                    "sensitive_authority_mismatch"
                }
                crate::collaboration_sensitive::SensitiveError::NotFrozen => "sensitive_not_frozen",
                crate::collaboration_sensitive::SensitiveError::Busy => "sensitive_busy",
                crate::collaboration_sensitive::SensitiveError::UnknownWork => {
                    "sensitive_unknown_work"
                }
                crate::collaboration_sensitive::SensitiveError::UnclassifiedFiles => {
                    "sensitive_unclassified_files"
                }
                crate::collaboration_sensitive::SensitiveError::Invalid(_) => {
                    "sensitive_state_invalid"
                }
                crate::collaboration_sensitive::SensitiveError::Io(_) => "io",
                crate::collaboration_sensitive::SensitiveError::Sqlite(_) => "sqlite",
                crate::collaboration_sensitive::SensitiveError::Json(_) => {
                    "sensitive_state_invalid"
                }
                crate::collaboration_sensitive::SensitiveError::State(_) => "state",
                crate::collaboration_sensitive::SensitiveError::Authority(_) => "authority",
                crate::collaboration_sensitive::SensitiveError::Gc(error) => error.code(),
            },
            Self::Project(_) => "invalid_project_identity",
            Self::Revision(_) => "invalid_contribution_revision",
            Self::Brief(_) => "invalid_brief",
            Self::Snapshot(_) => "invalid_source_snapshot",
        }
    }
}
