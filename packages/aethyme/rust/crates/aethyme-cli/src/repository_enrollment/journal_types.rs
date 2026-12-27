//! The enrollment journal and execution report.

use super::*;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub(super) enum EnrollmentPhase {
    Confirmed,
    Preserved,
    RuntimePrepared,
    RemoteMaterialized,
    /// Written only by older binaries, which aligned the integration branch
    /// to the reviewed upstream here. Enrollment no longer touches
    /// integration, so a journal at this phase simply continues.
    BasePrepared,
    SessionCreated,
    OutputsApplied,
    Committed,
    /// The enrollment commit passed submit's gates; the journal names the
    /// queue entry that vouches for it.
    Verified,
    /// Written only by older binaries, which promoted the verified entry onto
    /// integration before publishing. Resuming re-checks that the journal's
    /// queue entry vouches for the enrollment commit (re-verifying it when it
    /// does not) and publishes that commit, never the recorded promotion.
    Promoted,
    Published,
    Complete,
}

impl EnrollmentPhase {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Confirmed => "confirmed",
            Self::Preserved => "preserved",
            Self::RuntimePrepared => "runtime_prepared",
            Self::RemoteMaterialized => "remote_materialized",
            Self::BasePrepared => "base_prepared",
            Self::SessionCreated => "session_created",
            Self::OutputsApplied => "outputs_applied",
            Self::Committed => "committed",
            Self::Verified => "verified",
            Self::Promoted => "promoted",
            Self::Published => "published",
            Self::Complete => "complete",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct EnrollmentJournal {
    pub(super) schema_version: u32,
    pub(super) plan_digest: String,
    pub(super) remote_base: EnrollmentRemoteBase,
    pub(super) local_default: EnrollmentLocalRef,
    pub(super) integration: EnrollmentLocalRef,
    pub(super) generated_plan_digest: String,
    pub(super) generated_changes: Vec<RepositoryTreeChange>,
    pub(super) planned_paths: Vec<String>,
    pub(super) preservation_refs: Vec<EnrollmentPreservationRef>,
    pub(super) local_exclude_before_sha256: String,
    pub(super) local_exclude_after_sha256: String,
    pub(super) local_exclude_update_required: bool,
    pub(super) phase: EnrollmentPhase,
    pub(super) bootstrap_session_id: Option<i64>,
    pub(super) enrollment_session_id: Option<i64>,
    pub(super) enrollment_commit: Option<String>,
    pub(super) queue_entry_id: Option<i64>,
    pub(super) publication_sha: Option<String>,
    pub(super) verified_remote_sha: Option<String>,
    pub(super) local_main_synchronized: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct FirstEnrollmentExecution {
    pub schema_version: u32,
    pub plan_digest: String,
    pub preservation_refs: Vec<EnrollmentPreservationRef>,
    pub enrollment_session_id: i64,
    pub enrollment_commit: String,
    pub queue_entry_id: i64,
    pub publication_sha: String,
    pub verified_remote_sha: String,
    pub local_main_synchronized: bool,
    pub completed: bool,
    pub journal_path: String,
}

pub(super) struct EnrollmentLock {
    pub(super) _file: File,
}
