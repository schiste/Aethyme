//! Checking a plan seeded from a conflict.

use super::*;

pub(super) fn validate_seeded_plan(
    request: &CompositionRequest,
    plan: &Plan,
    seed: &SeededConflict<'_>,
) -> Result<(), Refused> {
    let refuse = |reason, detail: &str| Err(refused(reason, detail));
    let frozen = &seed.binding.plan_payload;
    let resolution_request = &seed.synthesis.request;
    if frozen.prior_completion.is_some() || !request.accepted.is_empty() {
        return refuse(
            Refusal::InseparableSelection,
            "synthesized suffix recomposition cannot use an accepted baseline",
        );
    }
    if frozen.order.len() != plan.steps.len()
        || frozen.selected != request.deliveries
        || frozen.request.deliveries != request.deliveries
        || plan.baseline.commit != request.baseline
    {
        return refuse(
            Refusal::UnsafePlan,
            "replanned selection differs from the frozen conflict source",
        );
    }
    for (step, source) in plan.steps.iter().zip(&frozen.order) {
        if source.id != step.spec.id
            || source.lineage != step.retained.lineage_record_id.as_str()
            || source.base_commit != step.retained.base.commit.as_str()
            || source.result_commit != step.retained.result.commit.as_str()
            || source.base_snapshot != step.retained.base.snapshot_id.as_str()
            || source.result_snapshot != step.retained.result.snapshot_id.as_str()
        {
            return refuse(
                Refusal::UnsafePlan,
                "replanned lineage or source locator differs from the frozen conflict order",
            );
        }
    }
    if seed.prefix_len != resolution_request.contents().len().saturating_add(1)
        || seed.prefix_len >= plan.steps.len()
        || resolution_request.record() != &seed.binding.request
        || seed.synthesis.status.request != seed.binding.request
        || seed.synthesis.group_record != *seed.result
        || seed.synthesis.status.result.as_ref() != Some(seed.result)
        || seed.synthesis.status.input_manifest_sha256 != seed.synthesis.input_manifest.sha256
        || seed.synthesis.candidate.baseline != plan.baseline.commit
        || seed.synthesis.request.baseline().commit != plan.baseline.commit
        || seed.synthesis.request.baseline().snapshot_id != plan.baseline.snapshot_id
    {
        return refuse(
            Refusal::UnsafePlan,
            "strict synthesized result does not bind the frozen prefix and baseline",
        );
    }

    let conflict_step = &plan.steps[seed.prefix_len - 1];
    for (index, member) in resolution_request.contents().iter().enumerate() {
        if !group_member_matches_step(member, &plan.steps[index]) {
            return refuse(
                Refusal::UnsafePlan,
                "resolver contents are not the exact frozen order prefix",
            );
        }
    }
    let mut includes_conflict_step = false;
    for member in resolution_request.members() {
        let Some(index) = plan.steps.iter().position(|step| step.spec.id == member.id) else {
            return refuse(
                Refusal::UnsafePlan,
                "resolver member is outside the frozen selected order",
            );
        };
        if index >= seed.prefix_len || !group_member_matches_step(member, &plan.steps[index]) {
            return refuse(
                Refusal::UnsafePlan,
                "resolver member is not an exact source from the synthesized prefix",
            );
        }
        includes_conflict_step |= index == seed.prefix_len - 1;
    }
    if !includes_conflict_step {
        return refuse(
            Refusal::UnsafePlan,
            "resolver members omit the contribution that raised the conflict",
        );
    }
    let crate::resolution::Trigger::Conflict(trigger_conflicts) = resolution_request.trigger()
    else {
        return refuse(
            Refusal::UnsafePlan,
            "tail recomposition requires a frozen conflict request",
        );
    };
    if trigger_conflicts.is_empty()
        || trigger_conflicts
            .iter()
            .any(|conflict| conflict.input != conflict_step.retained.result.commit)
        || trigger_conflicts.len() != frozen.conflicts.len()
        || trigger_conflicts
            .iter()
            .zip(&frozen.conflicts)
            .any(|(conflict, source)| {
                conflict.path != source.path
                    || conflict.input.as_str() != source.input
                    || conflict.reason != source.reason
            })
    {
        return refuse(
            Refusal::UnsafePlan,
            "resolver trigger differs from the frozen conflict step",
        );
    }

    let mut expected_inputs: Vec<&crate::resolution::GroupMember> =
        resolution_request.contents().iter().collect();
    for member in resolution_request.members() {
        if !expected_inputs
            .iter()
            .any(|existing| existing.lineage == member.lineage)
        {
            expected_inputs.push(member);
        }
    }
    let expected_inputs: Vec<CandidateInput> = expected_inputs
        .into_iter()
        .map(|member| CandidateInput {
            base: member.base_commit.clone(),
            result: member.result_commit.clone(),
            base_snapshot: Some(member.base.clone()),
            result_snapshot: Some(member.result.clone()),
        })
        .collect();
    if seed.synthesis.candidate.inputs != expected_inputs {
        return refuse(
            Refusal::UnsafePlan,
            "resolver candidate inputs do not equal the exact ordered prefix",
        );
    }
    let mut decision_members = BTreeSet::new();
    for member in resolution_request.decision_members() {
        let Some(step) = plan.steps.iter().find(|step| step.spec.id == member.id) else {
            return refuse(
                Refusal::UnsafePlan,
                "resolver decision member is outside the frozen full selection",
            );
        };
        if !group_member_matches_step(member, step) || !decision_members.insert(member.id.as_str())
        {
            return refuse(
                Refusal::UnsafePlan,
                "resolver decision member differs from its frozen source",
            );
        }
    }

    let prefix_ids: BTreeSet<&str> = plan.steps[..seed.prefix_len]
        .iter()
        .map(|step| step.spec.id.as_str())
        .collect();
    let suffix_ids: BTreeSet<&str> = plan.steps[seed.prefix_len..]
        .iter()
        .map(|step| step.spec.id.as_str())
        .collect();
    let mut group_sides: BTreeMap<&str, (bool, bool)> = BTreeMap::new();
    for step in &plan.steps {
        let Some(group) = step.spec.atomic_group.as_deref() else {
            continue;
        };
        let sides = group_sides.entry(group).or_default();
        if prefix_ids.contains(step.spec.id.as_str()) {
            sides.0 = true;
        }
        if suffix_ids.contains(step.spec.id.as_str()) {
            sides.1 = true;
        }
    }
    if group_sides
        .values()
        .any(|(prefix, suffix)| *prefix && *suffix)
    {
        return refuse(
            Refusal::InseparableSelection,
            "an atomic contribution group crosses the synthesized prefix boundary",
        );
    }
    Ok(())
}

fn group_member_matches_step(member: &crate::resolution::GroupMember, step: &Planned) -> bool {
    member.id == step.spec.id
        && member.lineage == step.retained.lineage_record_id
        && member.base == step.retained.base.snapshot_id
        && member.result == step.retained.result.snapshot_id
        && member.base_commit == step.retained.base.commit
        && member.result_commit == step.retained.result.commit
}
