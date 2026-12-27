//! Checking the prefix and group roots of a seeded synthesis.

use super::*;

pub(super) fn validate_seeded_synthesis_prefix(
    wave: &Wave,
    binding: &CurrentConflictRequestBinding,
    result_ref: &resolution::RecordRef,
    synthesis: &resolution::UnverifiedSynthesis,
) -> Result<(), WaveError> {
    let order = &binding.plan_payload.order;
    let request = &synthesis.request;
    let prefix_len = request
        .contents()
        .len()
        .checked_add(1)
        .ok_or_else(|| WaveError::Invalid("synthesized prefix length overflow".into()))?;
    if prefix_len >= order.len()
        || binding.plan_payload.prior_completion.is_some()
        || !binding.plan_payload.request.accepted.is_empty()
        || binding.plan_payload.selected != wave.spec.selected
        || synthesis.request.record() != &binding.request
        || synthesis.status.request != binding.request
        || synthesis.group_record != *result_ref
        || synthesis.status.result.as_ref() != Some(result_ref)
        || synthesis.status.input_manifest_sha256 != synthesis.input_manifest.sha256
        || synthesis.request.baseline().snapshot_id.as_str() != wave.spec.baseline
        || synthesis.request.baseline().commit.as_str() != binding.plan_payload.request.baseline
    {
        return Err(WaveError::Invalid(
            "seeded resolver result does not match the frozen middle-conflict request".into(),
        ));
    }
    for (index, member) in request.contents().iter().enumerate() {
        if !order
            .get(index)
            .is_some_and(|entry| conflict_group_member_matches(member, entry))
        {
            return Err(WaveError::Invalid(
                "seeded resolver contents are not the exact frozen prefix".into(),
            ));
        }
    }
    let mut includes_conflict_step = false;
    let mut request_ids = BTreeMap::new();
    let mut candidate_inputs = request
        .contents()
        .iter()
        .map(|member| CandidateInput {
            base: member.base_commit.clone(),
            result: member.result_commit.clone(),
            base_snapshot: Some(member.base.clone()),
            result_snapshot: Some(member.result.clone()),
        })
        .collect::<Vec<_>>();
    let mut input_lineages = request
        .contents()
        .iter()
        .map(|member| member.lineage.as_str().to_owned())
        .collect::<BTreeSet<_>>();
    for member in request.members() {
        let Some((index, entry)) = order
            .iter()
            .enumerate()
            .find(|(_, entry)| entry.id == member.id)
        else {
            return Err(WaveError::Invalid(
                "seeded resolver member is outside the frozen selected order".into(),
            ));
        };
        if index >= prefix_len || !conflict_group_member_matches(member, entry) {
            return Err(WaveError::Invalid(
                "seeded resolver member differs from its frozen prefix source".into(),
            ));
        }
        includes_conflict_step |= index == prefix_len - 1;
        if !input_lineages.insert(member.lineage.as_str().to_owned()) {
            continue;
        }
        candidate_inputs.push(CandidateInput {
            base: member.base_commit.clone(),
            result: member.result_commit.clone(),
            base_snapshot: Some(member.base.clone()),
            result_snapshot: Some(member.result.clone()),
        });
    }
    if !includes_conflict_step {
        return Err(WaveError::Invalid(
            "seeded resolver members omit the conflicting prefix contribution".into(),
        ));
    }
    let resolution::Trigger::Conflict(conflicts) = request.trigger() else {
        return Err(WaveError::Invalid(
            "seeded result is not bound to a conflict trigger".into(),
        ));
    };
    if conflicts.len() != binding.plan_payload.conflicts.len()
        || conflicts
            .iter()
            .zip(&binding.plan_payload.conflicts)
            .any(|(actual, frozen)| {
                actual.path != frozen.path
                    || actual.input.as_str() != frozen.input
                    || actual.reason != frozen.reason
            })
    {
        return Err(WaveError::Invalid(
            "seeded resolver conflicts differ from the frozen request".into(),
        ));
    }
    if synthesis.candidate.inputs != candidate_inputs {
        return Err(WaveError::Invalid(
            "seed candidate inputs do not equal the exact frozen prefix".into(),
        ));
    }
    let mut decision_ids = BTreeSet::new();
    for member in request.decision_members() {
        let Some(entry) = order.iter().find(|entry| entry.id == member.id) else {
            return Err(WaveError::Invalid(
                "seeded decision member is outside the frozen selected order".into(),
            ));
        };
        if !conflict_group_member_matches(member, entry) || !decision_ids.insert(member.id.as_str())
        {
            return Err(WaveError::Invalid(
                "seeded decision members differ from the frozen source".into(),
            ));
        }
    }
    for entry in order.iter().take(prefix_len) {
        if request_ids
            .insert(entry.id.clone(), entry.lineage.clone())
            .is_some()
        {
            return Err(WaveError::Invalid(
                "frozen seeded prefix repeats an id".into(),
            ));
        }
    }
    if input_lineages != request_ids.values().cloned().collect::<BTreeSet<_>>() {
        return Err(WaveError::Invalid(
            "seeded resolver inputs do not cover the exact frozen prefix".into(),
        ));
    }
    Ok(())
}

pub(crate) fn validate_synthesized_group_roots(
    store: &CollaborationStore,
    wave: &Wave,
    synthesis: &resolution::UnverifiedSynthesis,
    provenance: &SynthesizedGroupProvenance,
) -> Result<(), WaveError> {
    let revision = wave.spec.revision.as_str();
    let require_root = |kind: &str, reference: &str| -> Result<(), WaveError> {
        let rooted: bool = store.read_connection().query_row(
            "SELECT EXISTS(SELECT 1 FROM local_target_roots WHERE revision=?1 AND kind=?2 AND reference=?3)",
            params![revision, kind, reference],
            |row| row.get(0),
        )?;
        if !rooted {
            return Err(WaveError::Invalid(format!(
                "synthesized provenance {kind} {reference} is not retained by its revision"
            )));
        }
        Ok(())
    };
    for object_ref in [
        provenance.request_object.as_str(),
        provenance.group_object.as_str(),
        provenance.input_manifest_sha256.as_str(),
    ] {
        require_root("object", object_ref)?;
    }
    for content in synthesis
        .input_manifest
        .entries
        .iter()
        .filter_map(|entry| entry.sha256.as_deref())
    {
        require_root("object", content)?;
    }
    for snapshot_ref in std::iter::once(provenance.baseline_snapshot.as_str())
        .chain(std::iter::once(provenance.candidate_subject.as_str()))
        .chain(
            provenance
                .inputs
                .iter()
                .flat_map(|input| [input.base_snapshot.as_str(), input.result_snapshot.as_str()]),
        )
    {
        require_root("snapshot", snapshot_ref)?;
    }
    for input in &provenance.inputs {
        require_root("contribution", &input.lineage)?;
    }
    Ok(())
}
