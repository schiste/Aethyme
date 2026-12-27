//! Completion roots and how two revisions relate.

use super::*;

pub(super) fn recipe_json_acceptance_baseline(
    recipe_object: &archive::ObjectDigest,
    store: &CollaborationStore,
) -> Result<Option<Value>, WaveError> {
    let bytes = archive::read_object_bounded(
        store,
        recipe_object,
        super::super::COMPOSITION_SOURCE_MAX_BYTES,
    )?;
    let record = Record::decode(&bytes, &[&composer::COMPOSITION_RECIPE_SCHEMA])
        .map_err(|error| WaveError::Invalid(format!("composition recipe: {error}")))?;
    if record.canonical_bytes() != bytes {
        return Err(WaveError::Invalid(
            "historical composition recipe digest".into(),
        ));
    }
    let value: Value = serde_json::from_slice(&bytes)?;
    Ok(value.get("accepted_baseline").cloned())
}

pub(super) fn require_completion_root(
    store: &CollaborationStore,
    key: &RecordId,
    kind: &str,
    reference: &str,
) -> Result<(), WaveError> {
    let rooted: bool = store.read_connection().query_row(
        "SELECT EXISTS(SELECT 1 FROM local_controller_completion_roots
         WHERE completion=?1 AND kind=?2 AND reference=?3)",
        rusqlite::params![key.as_str(), kind, reference],
        |row| row.get(0),
    )?;
    if !rooted {
        return Err(WaveError::Invalid(format!(
            "historical completion does not retain {kind} {reference}"
        )));
    }
    Ok(())
}

pub(super) fn classify_revision_relation(
    prior_revision: &str,
    current_revision: &str,
    prior_source: &str,
    current_wave_baseline: &str,
    current_revision_baseline: &str,
    prior_selected: &[String],
    current_selected: &[String],
) -> Result<RevisionRelation, WaveError> {
    if prior_revision == current_revision {
        let previous: BTreeSet<_> = prior_selected.iter().collect();
        let selected: BTreeSet<_> = current_selected.iter().collect();
        if previous.len() != prior_selected.len()
            || selected.len() != current_selected.len()
            || current_selected.get(..prior_selected.len()) != Some(prior_selected)
            || prior_source != current_wave_baseline
        {
            return Err(WaveError::Invalid(
                "same-revision completion baseline or cumulative selection".into(),
            ));
        }
        Ok(RevisionRelation::Same)
    } else if prior_source == current_revision_baseline
        && current_wave_baseline == current_revision_baseline
    {
        // A new revision inherits the exact source snapshot, not the previous
        // revision's contribution identifiers or request accepted-list.
        Ok(RevisionRelation::Cross)
    } else {
        Err(WaveError::Invalid(
            "cross-revision completion does not match the explicit revision baseline".into(),
        ))
    }
}
