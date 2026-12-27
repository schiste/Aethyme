//! Checking the selected map and its transitions.

use super::*;

pub(super) fn validate_selected_map(
    spec: &TargetSpec,
    revisions: &[D10RevisionPin],
) -> Result<(), TargetError> {
    let selected: BTreeSet<_> = spec.selected.iter().map(String::as_str).collect();
    let mut supplied = BTreeSet::new();
    for revision in revisions {
        if !supplied.insert(revision.contribution.as_str()) {
            return Err(TargetError::Invalid(
                "duplicate D10 contribution mapping".into(),
            ));
        }
    }
    if selected != supplied {
        return Err(TargetError::Invalid(
            "D10 revision map must exactly match selected contributions".into(),
        ));
    }
    Ok(())
}

pub(in super::super) fn validate_selected_identity_transitions(
    selected: &[String],
    transitions: &BTreeMap<String, FileIdentityTransition>,
) -> Result<(), TargetError> {
    let mut by_proposal = BTreeMap::<String, FileIdentityTransition>::new();
    let mut proposals = Vec::new();
    for contribution in selected {
        let transition = transitions
            .get(contribution)
            .ok_or_else(|| TargetError::Invalid("D10 selected transition is missing".into()))?;
        let proposal_id = transition.proposal_id().to_string();
        if let Some(previous) = by_proposal.get(&proposal_id) {
            if previous != transition {
                return Err(TargetError::FileNamespaceConflict(
                    "one logical contribution has different selected identity transitions".into(),
                ));
            }
            continue;
        }
        by_proposal.insert(proposal_id, transition.clone());
        proposals.push(transition.clone());
    }
    let mut by_base = BTreeMap::new();
    for proposal in proposals {
        by_base
            .entry(proposal.base().clone())
            .or_insert_with(Vec::new)
            .push(proposal);
    }
    for proposals in by_base.values() {
        aethyme_contracts::experimental_v0::validate_file_proposals(proposals)
            .map_err(|error| TargetError::FileNamespaceConflict(error.to_string()))?;
    }
    Ok(())
}

pub(in super::super) fn validate_selected_transition_order(
    spec: &TargetSpec,
    selected: &[String],
    revisions: &BTreeMap<String, ContributionRevision>,
    transitions: &BTreeMap<String, FileIdentityTransition>,
) -> Result<(), TargetError> {
    validate_dependency_dag(spec, selected)?;
    let contributions: BTreeMap<_, _> = spec
        .contributions
        .iter()
        .map(|contribution| (contribution.id.as_str(), contribution))
        .collect();
    let order: BTreeMap<_, _> = selected
        .iter()
        .enumerate()
        .map(|(index, id)| (id.as_str(), index))
        .collect();
    let baseline = SourceSnapshotId::parse(&spec.baseline)
        .map_err(|_| TargetError::Invalid("D10 target baseline".into()))?;
    let has_dependencies = selected.iter().any(|target_id| {
        contributions
            .get(target_id.as_str())
            .is_some_and(|contribution| !contribution.requires.is_empty())
    });
    if !has_dependencies {
        for target_id in selected {
            let revision = revisions
                .get(target_id)
                .ok_or_else(|| TargetError::Invalid("D10 selected revision is missing".into()))?;
            let transition = transitions
                .get(target_id)
                .ok_or_else(|| TargetError::Invalid("D10 selected transition is missing".into()))?;
            if transition.base() != revision.base() || transition.result() != revision.result() {
                return Err(TargetError::Invalid(
                    "D10 transition does not match its revision snapshots".into(),
                ));
            }
            if revision.base() != &baseline {
                return Err(TargetError::FileNamespaceConflict(
                    "D10 independent source base is not the target baseline".into(),
                ));
            }
        }
        return validate_selected_identity_transitions(selected, transitions);
    }

    // Until the composer can prove merge convergence, the bound profile
    // accepts one exact chain only: a baseline root followed by each selected
    // child based on the immediately preceding selected revision. Parallel
    // roots remain valid only in the all-baseline case above, where namespace
    // conflicts are checked together at their shared base.
    if selected.is_empty() || selected.len() == 1 {
        return Err(TargetError::Invalid(
            "D10 dependent selection is not a source-ordered chain".into(),
        ));
    }
    for (index, target_id) in selected.iter().enumerate() {
        let contribution = contributions
            .get(target_id.as_str())
            .ok_or_else(|| TargetError::Invalid("D10 selected contribution is missing".into()))?;
        for dependency in &contribution.requires {
            if order
                .get(dependency.as_str())
                .is_none_or(|dependency_index| *dependency_index >= index)
            {
                return Err(TargetError::Invalid(
                    "D10 selected dependencies must precede their dependents".into(),
                ));
            }
        }
        let revision = revisions
            .get(target_id)
            .ok_or_else(|| TargetError::Invalid("D10 selected revision is missing".into()))?;
        let transition = transitions
            .get(target_id)
            .ok_or_else(|| TargetError::Invalid("D10 selected transition is missing".into()))?;
        if transition.base() != revision.base() || transition.result() != revision.result() {
            return Err(TargetError::Invalid(
                "D10 transition does not match its revision snapshots".into(),
            ));
        }
        if index == 0 {
            if !contribution.requires.is_empty() || revision.base() != &baseline {
                return Err(TargetError::FileNamespaceConflict(
                    "D10 ordered chain must start at the target baseline".into(),
                ));
            }
            continue;
        }
        let expected_parent = &selected[index - 1];
        if contribution.requires.len() != 1
            || contribution.requires.first().map(String::as_str) != Some(expected_parent.as_str())
        {
            return Err(TargetError::Invalid(
                "D10 dependent selection must have one exact preceding parent".into(),
            ));
        }
        let parent_revision = revisions
            .get(expected_parent)
            .ok_or_else(|| TargetError::Invalid("D10 dependency revision is missing".into()))?;
        if revision.base() != parent_revision.result() {
            return Err(TargetError::FileNamespaceConflict(
                "D10 child source base does not match its exact preceding parent result".into(),
            ));
        }
    }
    validate_selected_identity_transitions(selected, transitions)
}
