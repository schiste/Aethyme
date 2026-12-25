//! The journal and the reports about abandoned ones.

use super::*;

#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
pub(in super::super) struct GcJournal {
    pub(in super::super) schema_version: u32,
    pub(in super::super) digest: String,
    pub(in super::super) evaluated_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(in super::super) age_anchor_ms: Option<i64>,
    pub(in super::super) policy: RetentionPolicy,
    pub(in super::super) remaining_rows: Vec<GcRowCandidate>,
    pub(in super::super) remaining_files: Vec<GcFileCandidate>,
    pub(in super::super) remaining_worktrees: Vec<GcWorktreeCandidate>,
    #[serde(default)]
    pub(in super::super) remaining_artifacts: Vec<GcArtifactCandidate>,
    #[serde(default)]
    pub(in super::super) remaining_orphans: Vec<GcOrphanCandidate>,
    #[serde(default)]
    pub(in super::super) remaining_gate_caches: Vec<GcGateCacheCandidate>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(in super::super) remaining_environment_caches: Vec<crate::GcEnvironmentCacheCandidate>,
    #[serde(default)]
    pub(in super::super) remaining_checkpoint_pin_releases: Vec<GcCheckpointPinRelease>,
    #[serde(default)]
    pub(in super::super) remaining_publication_exposure_expiries: Vec<GcPublicationExposureExpiry>,
    #[serde(default)]
    pub(in super::super) remaining_recovery_archives: Vec<GcRecoveryArchiveCandidate>,
    pub(in super::super) rows_removed: usize,
    pub(in super::super) files_completed: Vec<String>,
    pub(in super::super) sessions_cleaned: Vec<i64>,
    #[serde(default)]
    pub(in super::super) artifacts_reclaimed: Vec<String>,
    #[serde(default)]
    pub(in super::super) orphans_removed: Vec<String>,
    #[serde(default)]
    pub(in super::super) gate_caches_reclaimed: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(in super::super) environment_caches_reclaimed: Vec<String>,
    #[serde(default)]
    pub(in super::super) checkpoint_pins_released: Vec<i64>,
    #[serde(default)]
    pub(in super::super) publication_exposures_expired: Vec<i64>,
    #[serde(default)]
    pub(in super::super) recovery_archives_removed: Vec<String>,
    /// Reviewed files retained on purpose, each with its reason.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(in super::super) files_skipped: Vec<crate::GcSkippedFile>,
    pub(in super::super) reclaimed_bytes: u64,
}

/// Resolve the age reference used to resume a reviewed journal. Schema 3 did
/// not carry an anchor, so it must keep using its exact evaluation timestamp.
/// Schema 4 binds the UTC-day floor into the plan digest and must carry that
/// exact floor in the journal.
pub(in super::super) fn gc_journal_age_reference_ms(
    journal: &GcJournal,
) -> Result<i64, BrokerOpError> {
    match journal.schema_version {
        GC_LEGACY_PLAN_SCHEMA_VERSION => Ok(journal.evaluated_at),
        GC_PLAN_SCHEMA_VERSION => {
            let Some(age_anchor_ms) = journal.age_anchor_ms else {
                return Err(BrokerOpError::InvalidGcJournal {
                    reason: "schema 4 journal is missing its digest-bound UTC-day age anchor"
                        .into(),
                });
            };
            if age_anchor_ms != utc_day_floor_ms(journal.evaluated_at) {
                return Err(BrokerOpError::InvalidGcJournal {
                    reason: "schema 4 journal age anchor is not the UTC-day floor of evaluated_at"
                        .into(),
                });
            }
            Ok(age_anchor_ms)
        }
        version => Err(BrokerOpError::InvalidGcJournal {
            reason: format!("schema {version} has no resumable GC age reference"),
        }),
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct GcJournalAbandonReport {
    pub(crate) digest: String,
    pub(crate) archive_path: String,
    pub(crate) bytes_archived: u64,
}

#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct GcJournalForgetReport {
    pub(crate) digest: String,
    pub(crate) bytes_forgotten: u64,
}

pub(in super::super) fn gc_recovery_action(journal: &GcJournal, complete: bool) -> Option<String> {
    if complete {
        return None;
    }
    let only_unbound_or_uncoordinated_environment_cache_candidates =
        !journal.remaining_environment_caches.is_empty()
            && journal
                .remaining_environment_caches
                .iter()
                .all(|candidate| {
                    !candidate.has_identity_bound_location()
                        || candidate.coordinated_build_lock().is_none()
                })
            && journal.remaining_rows.is_empty()
            && journal.remaining_files.is_empty()
            && journal.remaining_worktrees.is_empty()
            && journal.remaining_artifacts.is_empty()
            && journal.remaining_orphans.is_empty()
            && journal.remaining_gate_caches.is_empty()
            && journal.remaining_checkpoint_pin_releases.is_empty()
            && journal.remaining_publication_exposure_expiries.is_empty()
            && journal.remaining_recovery_archives.is_empty();
    if only_unbound_or_uncoordinated_environment_cache_candidates {
        Some(format!(
            "aethyme broker gc abandon --confirm {}",
            journal.digest
        ))
    } else {
        Some(format!(
            "aethyme broker gc apply --confirm {}",
            journal.digest
        ))
    }
}

impl From<GcPlan> for GcJournal {
    fn from(plan: GcPlan) -> Self {
        Self {
            schema_version: plan.schema_version,
            digest: plan.digest,
            evaluated_at: plan.evaluated_at,
            age_anchor_ms: plan.age_anchor_ms,
            policy: plan.policy,
            remaining_rows: plan.rows,
            remaining_files: plan.files,
            remaining_worktrees: plan.worktrees,
            remaining_artifacts: plan.artifacts,
            remaining_orphans: plan.orphans,
            remaining_gate_caches: plan.gate_caches,
            remaining_environment_caches: plan.environment_caches,
            remaining_checkpoint_pin_releases: plan.checkpoint_pin_releases,
            remaining_publication_exposure_expiries: plan.publication_exposure_expiries,
            remaining_recovery_archives: plan.recovery_archives,
            rows_removed: 0,
            files_completed: Vec::new(),
            sessions_cleaned: Vec::new(),
            artifacts_reclaimed: Vec::new(),
            orphans_removed: Vec::new(),
            gate_caches_reclaimed: Vec::new(),
            environment_caches_reclaimed: Vec::new(),
            checkpoint_pins_released: Vec::new(),
            publication_exposures_expired: Vec::new(),
            recovery_archives_removed: Vec::new(),
            files_skipped: Vec::new(),
            reclaimed_bytes: 0,
        }
    }
}
