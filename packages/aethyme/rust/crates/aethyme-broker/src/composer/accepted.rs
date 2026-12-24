//! Composing onto an accepted baseline.

use super::*;

/// Internal wave adapter only: the caller has rechecked a private completion
/// and its accepted wave against the exact baseline. All constituents remain
/// in the lineage/dependency plan and recipe; delivered deltas are not replayed.
#[cfg(test)]
pub(crate) fn compose_after_accepted(
    store: &mut CollaborationStore,
    repo: &Path,
    request: &CompositionRequest,
    completion: RecordId,
    members: Vec<String>,
) -> Result<Composition, ComposeError> {
    compose_after_accepted_inner(store, repo, request, completion, members, None, None)
}

pub(crate) fn compose_after_accepted_with_candidate_retainer(
    store: &mut CollaborationStore,
    repo: &Path,
    request: &CompositionRequest,
    completion: RecordId,
    members: Vec<String>,
    retainer: &mut CandidateRetainer<'_>,
) -> Result<Composition, ComposeError> {
    compose_after_accepted_inner(
        store,
        repo,
        request,
        completion,
        members,
        None,
        Some(retainer),
    )
}

pub(crate) fn compose_after_accepted_with_candidate_retainer_and_revisions(
    store: &mut CollaborationStore,
    repo: &Path,
    request: &CompositionRequest,
    completion: RecordId,
    members: Vec<String>,
    revisions: &BTreeMap<String, RecordId>,
    retainer: &mut CandidateRetainer<'_>,
) -> Result<Composition, ComposeError> {
    compose_after_accepted_inner(
        store,
        repo,
        request,
        completion,
        members,
        Some(revisions),
        Some(retainer),
    )
}

fn compose_after_accepted_inner(
    store: &mut CollaborationStore,
    repo: &Path,
    request: &CompositionRequest,
    completion: RecordId,
    members: Vec<String>,
    revision_bindings: Option<&BTreeMap<String, RecordId>>,
    retainer: Option<&mut CandidateRetainer<'_>>,
) -> Result<Composition, ComposeError> {
    let mut lineages = BTreeSet::new();
    for member in &members {
        if !request.deliveries.contains(member) {
            return Err(ComposeError::InvalidRequest(
                "accepted member is absent from cumulative delivery".into(),
            ));
        }
        let lineage = request
            .catalog
            .iter()
            .find(|s| &s.id == member)
            .and_then(|s| s.lineage.clone())
            .ok_or_else(|| {
                ComposeError::InvalidRequest("accepted lineage is unavailable".into())
            })?;
        lineages.insert(lineage);
    }
    compose_inner(
        store,
        repo,
        request,
        CompositionInputs {
            deliveries: &request.deliveries,
            recomposition: None,
            revision_bindings,
            seeded_conflict: None,
        },
        retainer,
        &mut MergeProfile {
            engine: None,
            observations: Vec::new(),
            text_merges: 0,
            accepted_baseline: Some(AcceptedBaseline {
                completion,
                members,
                lineages,
            }),
        },
    )
}
