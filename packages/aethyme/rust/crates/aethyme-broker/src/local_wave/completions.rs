//! Accepted completions of earlier waves.

use super::*;

struct AcceptedCompletionRow {
    pub(super) body: Vec<u8>,
    pub(super) phase: String,
    pub(super) detail: Option<String>,
    pub(super) sequence: i64,
    pub(super) target: String,
    pub(super) revision: String,
    pub(super) candidate: Option<String>,
    pub(super) commit: Option<String>,
}

/// Load a canonical private completion and its accepted wave. Cross-revision
/// callers must additionally bind the completion's source to the new
/// revision's explicitly selected baseline before using its commit as history.
pub(crate) fn accepted_completion(
    store: &CollaborationStore,
    key: &RecordId,
    sequence: i64,
) -> Result<(crate::local_controller::CompletionSpec, WaveSpec), WaveError> {
    let completion =
        crate::local_controller::load(store, key).map_err(|e| WaveError::Invalid(e.to_string()))?;
    let row: AcceptedCompletionRow = store.read_connection().query_row(
        "SELECT body,phase,detail,sequence,target,revision,candidate_snapshot,candidate_commit FROM local_waves WHERE wave=?1",
        [completion.wave.as_str()],
        |r| {
            Ok(AcceptedCompletionRow {
                body: r.get(0)?,
                phase: r.get(1)?,
                detail: r.get(2)?,
                sequence: r.get(3)?,
                target: r.get(4)?,
                revision: r.get(5)?,
                candidate: r.get(6)?,
                commit: r.get(7)?,
            })
        },
    )?;
    let record =
        Record::decode(&row.body, &[&SCHEMA]).map_err(|e| WaveError::Invalid(e.to_string()))?;
    let spec: WaveSpec = serde_json::from_value(
        serde_json::from_slice::<serde_json::Value>(&row.body)?["spec"].clone(),
    )?;
    if record.id().as_str() != completion.wave
        || record.canonical_bytes() != row.body
        || row.phase != "accepted"
        || row.detail.as_deref() != Some(key.as_str())
        || row.sequence != spec.sequence
        || row.sequence <= 0
        || row.sequence >= sequence
        || row.target != completion.target
        || row.revision != completion.revision
        || spec.target != completion.target
        || spec.revision != completion.revision
        || row.candidate.as_deref() != Some(completion.source.as_str())
        || row.commit.as_deref() != Some(completion.candidate_commit.as_str())
        || completion.accepted_tree != completion.candidate_tree
    {
        return Err(WaveError::Invalid("prior proof-bound accepted wave".into()));
    }
    Ok((completion, spec))
}

/// Find the newest canonical accepted completion for this target and exact
/// epoch. The sequence and record ID ordering make repeated source snapshots
/// resolve deterministically; the source comparison is still exact.
#[cfg(test)]
pub(crate) fn latest_completion_for(
    store: &CollaborationStore,
    target: &str,
    epoch: &str,
    revision: Option<&str>,
    source: Option<&str>,
) -> Result<Option<RecordId>, WaveError> {
    if revision.is_some() == source.is_some() {
        return Err(WaveError::Invalid(
            "completion lookup requires exactly one revision or source binding".into(),
        ));
    }
    let ids: Vec<String> = store
        .read_connection()
        .prepare(
            "SELECT c.id FROM local_controller_completions c JOIN local_waves w ON w.wave=c.wave WHERE c.target=?1 ORDER BY w.sequence DESC,c.id DESC",
        )?
        .query_map([target], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    for raw_id in ids {
        let key = id(&raw_id)?;
        let (completion, _) = accepted_completion(store, &key, i64::MAX)?;
        if completion.target != target || completion.epoch != epoch {
            continue;
        }
        let matches = match (revision, source) {
            (Some(revision), None) => completion.revision == revision,
            (None, Some(source)) => completion.source == source,
            _ => unreachable!("lookup mode validated above"),
        };
        if matches {
            return Ok(Some(key));
        }
    }
    Ok(None)
}
