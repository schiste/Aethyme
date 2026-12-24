//! Entry to verifying the historical source.

use super::*;

pub(super) fn historical_identity(
    key: &RecordId,
    completion: &CompletionSpec,
    issuer: &str,
) -> HistoricalCompletionIdentity {
    HistoricalCompletionIdentity {
        completion: key.as_str().to_owned(),
        target: completion.target.clone(),
        issuer: issuer.to_owned(),
        revision: completion.revision.clone(),
        epoch: completion.epoch.clone(),
        wave: completion.wave.clone(),
        source: completion.source.clone(),
        candidate_commit: completion.candidate_commit.clone(),
        candidate_tree: completion.candidate_tree.clone(),
        qualification: completion.qualification.clone(),
        receipt: completion.acceptance_receipt.clone(),
        accepted_commit: completion.accepted_commit.clone(),
        accepted_tree: completion.accepted_tree.clone(),
    }
}

pub(super) const MAX_HISTORICAL_COMPLETION_DEPTH: usize = 32;

pub(super) struct HistoricalWaveRow {
    pub(super) body: Vec<u8>,
    pub(super) phase: String,
    pub(super) detail: Option<String>,
    pub(super) sequence: i64,
    pub(super) target: String,
    pub(super) revision: String,
    pub(super) candidate_snapshot: Option<String>,
    pub(super) candidate_commit: Option<String>,
    pub(super) recipe_object: Option<String>,
    pub(super) composition_source_record_id: Option<String>,
    pub(super) composition_source_object: Option<String>,
    pub(super) resolution_request_record_id: Option<String>,
    pub(super) resolution_request_object: Option<String>,
    pub(super) resolution_result_record_id: Option<String>,
    pub(super) resolution_result_object: Option<String>,
}

/// Validate the immutable composition source for an accepted completion.
/// This is provenance only: it never authorizes a current controller action.
pub(super) fn verify_historical_source(
    store: &CollaborationStore,
    key: &RecordId,
    completion: &CompletionSpec,
    wave_spec: &WaveSpec,
) -> Result<(), WaveError> {
    let _archive = crate::collaboration_gc::archive_use(store)
        .map_err(|error| WaveError::Invalid(format!("archive retention: {error}")))?;
    let response = crate::collaboration_sensitive::response_use(store)?;
    let mut seen = BTreeSet::new();
    verify_historical_source_inner(store, &response, key, completion, wave_spec, &mut seen, 0)
}

#[cfg(test)]
pub(crate) fn verify_historical_source_for_test(
    store: &CollaborationStore,
    key: &RecordId,
    completion: &CompletionSpec,
    wave_spec: &WaveSpec,
) -> Result<(), WaveError> {
    verify_historical_source(store, key, completion, wave_spec)
}
