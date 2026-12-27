//! Loading and checking the operator's resolutions.

use super::*;

pub(super) fn load_operator_resolutions(
    options: &IntegrationReconcileOptions,
    upstream_head: &str,
    old_integration: &str,
) -> Result<Option<LoadedOperatorResolutions>, BrokerOpError> {
    let Some(path) = options.resolution_file.as_ref() else {
        return Ok(None);
    };
    let path_label = path.display().to_string();
    let bytes = std::fs::read(path)
        .map_err(|error| invalid_resolution(&path_label, format!("cannot read file: {error}")))?;
    let document: IntegrationReconcileResolutionFile = serde_json::from_slice(&bytes)
        .map_err(|error| invalid_resolution(&path_label, format!("invalid JSON: {error}")))?;

    if !matches!(document.schema_version, 1 | 2) {
        return Err(invalid_resolution(
            &path_label,
            format!(
                "unsupported schema_version {}; expected 1 or 2",
                document.schema_version
            ),
        ));
    }
    if document.schema_version == 1 && !document.unrecorded_resolutions.is_empty() {
        return Err(invalid_resolution(
            &path_label,
            "unrecorded_resolutions require schema_version 2".into(),
        ));
    }
    if document.upstream_ref != options.upstream {
        return Err(invalid_resolution(
            &path_label,
            format!(
                "upstream_ref {:?} does not match requested upstream {:?}",
                document.upstream_ref, options.upstream
            ),
        ));
    }
    if document.upstream_commit != upstream_head {
        return Err(invalid_resolution(
            &path_label,
            format!(
                "upstream_commit {} does not match current {} head {}; fetch/review upstream and create a new attestation",
                document.upstream_commit, options.upstream, upstream_head
            ),
        ));
    }
    if document.old_integration != old_integration {
        return Err(invalid_resolution(
            &path_label,
            format!(
                "old_integration {} does not match current integration {}; create a new attestation for the current queue layer",
                document.old_integration, old_integration
            ),
        ));
    }
    let operator = document.operator.trim();
    if operator.is_empty() || operator.len() > 200 {
        return Err(invalid_resolution(
            &path_label,
            "operator must contain 1–200 non-whitespace bytes".into(),
        ));
    }
    if document.resolutions.is_empty() && document.unrecorded_resolutions.is_empty() {
        return Err(invalid_resolution(
            &path_label,
            "resolutions or unrecorded_resolutions must contain at least one entry".into(),
        ));
    }

    let mut seen = BTreeSet::new();
    let mut resolutions = BTreeMap::new();
    for resolution in document.resolutions {
        if !seen.insert(resolution.queue_entry_id) {
            return Err(invalid_resolution(
                &path_label,
                format!(
                    "queue entry {} appears more than once",
                    resolution.queue_entry_id
                ),
            ));
        }
        if resolution.classification != IntegrationReconcileClassification::SupersededUpstream {
            return Err(invalid_resolution(
                &path_label,
                format!(
                    "queue entry {} requests {}; operator resolutions may only attest superseded_upstream",
                    resolution.queue_entry_id,
                    resolution.classification.as_str()
                ),
            ));
        }
        let reason = resolution.reason.trim();
        if reason.is_empty() || reason.len() > 4096 {
            return Err(invalid_resolution(
                &path_label,
                format!(
                    "queue entry {} reason must contain 1–4096 non-whitespace bytes",
                    resolution.queue_entry_id
                ),
            ));
        }
        resolutions.insert(resolution.queue_entry_id, resolution);
    }

    let mut seen_unrecorded = BTreeSet::new();
    let mut unrecorded_resolutions = BTreeMap::new();
    for resolution in document.unrecorded_resolutions {
        if resolution.integration_commit.len() != 40
            || !resolution
                .integration_commit
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit())
        {
            return Err(invalid_resolution(
                &path_label,
                format!(
                    "unrecorded integration_commit {} must be one full 40-character SHA",
                    resolution.integration_commit
                ),
            ));
        }
        if !seen_unrecorded.insert(resolution.integration_commit.clone()) {
            return Err(invalid_resolution(
                &path_label,
                format!(
                    "unrecorded integration commit {} appears more than once",
                    resolution.integration_commit
                ),
            ));
        }
        let reason = resolution.reason.trim();
        if reason.is_empty() || reason.len() > 4096 {
            return Err(invalid_resolution(
                &path_label,
                format!(
                    "unrecorded integration commit {} reason must contain 1–4096 non-whitespace bytes",
                    resolution.integration_commit
                ),
            ));
        }
        unrecorded_resolutions.insert(resolution.integration_commit.clone(), resolution);
    }

    Ok(Some(LoadedOperatorResolutions {
        path: path_label,
        operator: operator.to_string(),
        resolutions,
        unrecorded_resolutions,
    }))
}

pub(super) fn validate_resolution_candidates(
    loaded: &LoadedOperatorResolutions,
    candidates: &[Candidate],
) -> Result<(), BrokerOpError> {
    let candidates_by_id: BTreeMap<i64, &Candidate> = candidates
        .iter()
        .map(|candidate| (candidate.entry.id, candidate))
        .collect();
    for (queue_entry_id, resolution) in &loaded.resolutions {
        let Some(candidate) = candidates_by_id.get(queue_entry_id) else {
            return Err(invalid_resolution(
                &loaded.path,
                format!(
                    "queue entry {queue_entry_id} is not a promoted entry in the current contiguous integration layer"
                ),
            ));
        };
        if resolution.old_merge_commit != candidate.merge_commit {
            return Err(invalid_resolution(
                &loaded.path,
                format!(
                    "queue entry {queue_entry_id} old_merge_commit {} does not match current promoted commit {}",
                    resolution.old_merge_commit, candidate.merge_commit
                ),
            ));
        }
    }
    Ok(())
}
