//! State written before sweeps were scoped.

use super::*;

impl Broker {
    /// Inspect the nine pre-v2 sweep keys within their write bounds. Any
    /// malformed, oversized or non-text value remains untouched and is
    /// surfaced as unresolved legacy state.
    pub(in super::super) fn legacy_artifact_sweep_state(
        &mut self,
    ) -> ArtifactSweepLegacyUnscopedState {
        let inspect = (|| -> Result<bool, BrokerOpError> {
            let read_scalar = |broker: &mut Self, key| {
                bounded_legacy_artifact_sweep_meta_get(
                    broker.store(),
                    key,
                    ARTIFACT_SWEEP_LEGACY_SCALAR_MAX_BYTES,
                )
            };
            let stamp = read_scalar(self, ARTIFACT_SWEEP_STAMP_KEY)?;
            let cursor = read_scalar(self, ARTIFACT_SWEEP_CURSOR_KEY)?;
            let progress = read_scalar(self, ARTIFACT_SWEEP_PROGRESS_KEY)?;
            let interrupted = bounded_legacy_artifact_sweep_meta_get(
                self.store(),
                ARTIFACT_SWEEP_INTERRUPTED_KEY,
                ARTIFACT_SWEEP_INTERRUPTED_VALUE_MAX_BYTES,
            )?;
            let blocked = bounded_legacy_artifact_sweep_meta_get(
                self.store(),
                ARTIFACT_SWEEP_BLOCKED_PATHS_KEY,
                ARTIFACT_SWEEP_BLOCKED_PATHS_VALUE_MAX_BYTES,
            )?;
            let requested = read_scalar(self, ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY)?;
            let completed = read_scalar(self, ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY)?;
            let retry_after = read_scalar(self, ARTIFACT_SWEEP_RETRY_AFTER_KEY)?;
            let _worker_status = read_scalar(self, ARTIFACT_SWEEP_WORKER_STATUS_KEY)?;

            let parse_nonnegative = |value: Option<String>| -> Result<i64, ()> {
                match value.as_deref().filter(|value| !value.is_empty()) {
                    None => Ok(0),
                    Some(value) => value
                        .parse::<i64>()
                        .ok()
                        .filter(|value| *value >= 0)
                        .ok_or(()),
                }
            };
            let stamp =
                parse_nonnegative(stamp).map_err(|()| BrokerOpError::InvalidStorageContext {
                    reason: "legacy artifact-sweep stamp is malformed".into(),
                })?;
            let cursor =
                parse_nonnegative(cursor).map_err(|()| BrokerOpError::InvalidStorageContext {
                    reason: "legacy artifact-sweep cursor is malformed".into(),
                })?;
            let progress =
                parse_nonnegative(progress).map_err(|()| BrokerOpError::InvalidStorageContext {
                    reason: "legacy artifact-sweep progress is malformed".into(),
                })?;
            let requested = parse_nonnegative(requested).map_err(|()| {
                BrokerOpError::InvalidStorageContext {
                    reason: "legacy artifact-sweep request is malformed".into(),
                }
            })?;
            let completed = parse_nonnegative(completed).map_err(|()| {
                BrokerOpError::InvalidStorageContext {
                    reason: "legacy artifact-sweep completion is malformed".into(),
                }
            })?;
            let retry_after = parse_nonnegative(retry_after).map_err(|()| {
                BrokerOpError::InvalidStorageContext {
                    reason: "legacy artifact-sweep retry time is malformed".into(),
                }
            })?;
            if completed > requested {
                return Err(BrokerOpError::InvalidStorageContext {
                    reason: "legacy artifact-sweep request/completion state is inconsistent".into(),
                });
            }
            let interrupted_pending = match interrupted.as_deref() {
                None | Some("") => false,
                Some(value) => !decode_interrupted_paths(Some(value))
                    .map_err(|()| BrokerOpError::InvalidStorageContext {
                        reason: "legacy artifact-sweep interrupted-path state is malformed".into(),
                    })?
                    .is_empty(),
            };
            let blocked_pending = match blocked.as_deref() {
                None | Some("") => false,
                Some(value) => {
                    let paths =
                        serde_json::from_str::<Vec<serde_json::Value>>(value).map_err(|_| {
                            BrokerOpError::InvalidStorageContext {
                                reason: "legacy artifact-sweep blocked-path state is malformed"
                                    .into(),
                            }
                        })?;
                    !paths.is_empty()
                }
            };
            let pending = cursor > 0
                || progress > 0
                || interrupted_pending
                || blocked_pending
                || requested > completed
                || retry_after > now_ms();
            let _last_stamp = stamp;
            Ok(pending)
        })();
        match inspect {
            Ok(true) | Err(_) => ArtifactSweepLegacyUnscopedState::UnknownPending,
            Ok(false) => ArtifactSweepLegacyUnscopedState::Clear,
        }
    }

    /// Build directories inside retained worktrees, for sessions idle at least
    /// `artifact_reclaim_days`.
    ///
    /// This deliberately ignores the worktree's cleanup disposition. Blocked
    /// dispositions protect *commits*; build caches hold none, so a worktree
    /// whose provenance is unproven still has reclaimable bytes. Sessions
    /// already scheduled for whole-worktree removal are skipped so the two
    /// candidate sets never double-count the same bytes.
    pub(in super::super) fn artifact_candidates(
        &self,
        age_anchor_ms: i64,
        policy: &RetentionPolicy,
        cleanup: &[crate::CleanupWorktreePlan],
        sessions: &BTreeMap<i64, crate::Session>,
        excluded: ArtifactExclusions<'_>,
        size_scan: crate::SizeScan,
    ) -> ArtifactCandidates {
        let budget = (!size_scan.measures()).then_some(HEALTH_CHECK_ARTIFACT_SCAN_BUDGET);
        self.artifact_candidates_within(
            age_anchor_ms,
            policy,
            cleanup,
            sessions,
            excluded,
            size_scan,
            budget,
            None,
        )
    }
}
