//! Recording the sweep report and coalesced requests.

use super::*;

impl Broker {
    /// Read and reset the coalesced-request count at the start of a run.
    pub(in super::super) fn take_coalesced_artifact_worker_requests(
        &mut self,
    ) -> Result<u64, BrokerOpError> {
        let count = self
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_COALESCED_REQUESTS_KEY)?
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(0);
        if count > 0 {
            self.artifact_sweep_meta_set(ARTIFACT_SWEEP_COALESCED_REQUESTS_KEY, "0")?;
        }
        Ok(count)
    }

    pub(in super::super) fn persist_last_artifact_sweep_report(
        &mut self,
        at_ms: i64,
        scope: ArtifactSweepScope,
        outcome: &ArtifactSweepOutcome,
    ) -> Result<(), BrokerOpError> {
        let mut report = ArtifactSweepLastReport {
            at_ms,
            scope: scope.label(),
            complete: outcome.complete,
            directories_reclaimed: outcome.directories_reclaimed,
            entries_reclaimed: outcome.entries_reclaimed,
            observed_logical_file_bytes: outcome.observed_logical_file_bytes,
            bytes_accounting_complete: outcome.bytes_accounting_complete,
            preparation_cache_bytes_reclaimed: outcome.preparation_cache_bytes_reclaimed,
            blockers: outcome.blockers.clone(),
            unattended_pacing: None,
        };
        loop {
            let encoded = serde_json::json!(&report).to_string();
            if encoded.len() <= ARTIFACT_SWEEP_LAST_REPORT_MAX_BYTES {
                return self.artifact_sweep_meta_set(ARTIFACT_SWEEP_LAST_REPORT_KEY, &encoded);
            }
            if report.blockers.examples.pop().is_none() {
                return Err(BrokerOpError::InvalidStorageContext {
                    reason: "scoped artifact-sweep report exceeds its bounded metadata size after examples are omitted".into(),
                });
            }
            report.blockers.omitted_examples = report.blockers.omitted_examples.saturating_add(1);
        }
    }

    pub(in super::super) fn record_last_artifact_sweep_report(
        &mut self,
        at_ms: i64,
        scope: ArtifactSweepScope,
        outcome: &ArtifactSweepOutcome,
    ) -> bool {
        let result = self.persist_last_artifact_sweep_report(at_ms, scope, outcome);
        let recorded = result.is_ok();
        crate::warn_unrecorded("record last artifact-sweep report", result);
        recorded
    }
}
