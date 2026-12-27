//! Checking the conflict wave a resolution is for.

use super::*;

type CurrentConflictWaveRow = (
    String,
    String,
    i64,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

pub(super) fn selected_roots(
    order: &[crate::local_wave::ConflictOrderPayload],
) -> Result<BTreeSet<RecordId>, BudgetError> {
    let roots = order
        .iter()
        .map(|entry| RecordId::parse(&entry.lineage).map_err(|_| BudgetError::Stale))
        .collect::<Result<BTreeSet<_>, _>>()?;
    if roots.len() != order.len() {
        return Err(BudgetError::Stale);
    }
    Ok(roots)
}

pub(super) fn conflict_trigger_digest(trigger: &Trigger) -> Result<String, BudgetError> {
    let conflicts = match trigger {
        Trigger::Conflict(conflicts) if !conflicts.is_empty() => conflicts,
        _ => return Err(BudgetError::Stale),
    };
    let body = serde_json::to_vec(&serde_json::json!({
        "schema": "aethyme.local-managed-resolution-trigger/experimental-v0",
        "version": 1,
        "kind": "conflict",
        "conflicts": conflicts.iter().map(|conflict| serde_json::json!({
            "path": conflict.path,
            "input": conflict.input.as_str(),
            "reason": conflict.reason,
        })).collect::<Vec<_>>(),
    }))?;
    Ok(ObjectDigest::of(&body).hex())
}

pub(super) fn verify_current_wave(
    transaction: &rusqlite::Transaction<'_>,
    owner: &ControllerOwner,
    validated: &ValidatedConflict<'_>,
) -> Result<(), BudgetError> {
    let command = validated.command;
    let target: Option<(String, i64, String, Option<String>)> = transaction
        .query_row(
            "SELECT active_revision,version,phase,resume_phase FROM local_targets
             WHERE target=?1 AND issuer=?2",
            params![owner.target(), owner.issuer()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    let Some((active_revision, version, target_phase, resume_phase)) = target else {
        return Err(BudgetError::Stale);
    };
    let row: Option<CurrentConflictWaveRow> = transaction
        .query_row(
            "SELECT target,revision,sequence,phase,resolution_request_record_id,
                    resolution_request_object,composition_source_record_id,
                    composition_source_object
             FROM local_waves WHERE wave=?1",
            [command.wave.as_str()],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                    row.get(7)?,
                ))
            },
        )
        .optional()?;
    let Some((
        target,
        revision,
        sequence,
        phase,
        request_id,
        request_object,
        source_id,
        source_object,
    )) = row
    else {
        return Err(BudgetError::Stale);
    };
    let latest_sequence: i64 = transaction.query_row(
        "SELECT COALESCE(MAX(sequence),0) FROM local_waves WHERE target=?1 AND revision=?2",
        params![owner.target(), revision],
        |row| row.get(0),
    )?;
    if active_revision != validated.wave.spec.revision
        || version != command.expected_version
        || target_phase != "idle"
        || resume_phase.is_some()
        || target != owner.target()
        || revision != validated.wave.spec.revision
        || sequence != validated.wave.spec.sequence
        || sequence != latest_sequence
        || phase != "blocked"
        || request_id.as_deref() != Some(command.request.id.as_str())
        || request_object.as_deref() != Some(command.request.object.hex().as_str())
        || source_id.as_deref() != Some(command.source.id.as_str())
        || source_object.as_deref() != Some(command.source.object.hex().as_str())
    {
        return Err(BudgetError::Stale);
    }
    Ok(())
}
