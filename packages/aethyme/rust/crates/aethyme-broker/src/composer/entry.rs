//! The public entry points of composition.

use super::*;

/// Compose `request` into a candidate in `repo`'s object database, reading
/// every input from `store`.
pub fn compose(
    store: &mut CollaborationStore,
    repo: &Path,
    request: &CompositionRequest,
) -> Result<Composition, ComposeError> {
    compose_inner(
        store,
        repo,
        request,
        CompositionInputs {
            deliveries: &request.deliveries,
            recomposition: None,
            revision_bindings: None,
            seeded_conflict: None,
        },
        None,
        &mut MergeProfile {
            engine: None,
            observations: Vec::new(),
            text_merges: 0,
            accepted_baseline: None,
        },
    )
}

/// Compose a candidate and let the caller attach its retention roots while
/// this composition's archive-use guard is still held. This closes the GC
/// window between writing an unrooted candidate and making it durable to a
/// target. Ordinary composer callers keep the unretained [`compose`] contract.
pub(crate) fn compose_with_candidate_retainer(
    store: &mut CollaborationStore,
    repo: &Path,
    request: &CompositionRequest,
    retainer: &mut CandidateRetainer<'_>,
) -> Result<Composition, ComposeError> {
    compose_inner(
        store,
        repo,
        request,
        CompositionInputs {
            deliveries: &request.deliveries,
            recomposition: None,
            revision_bindings: None,
            seeded_conflict: None,
        },
        Some(retainer),
        &mut MergeProfile {
            engine: None,
            observations: Vec::new(),
            text_merges: 0,
            accepted_baseline: None,
        },
    )
}

/// Internal Local D10 adapter: every delivered contribution must have one
/// exact immutable revision pin, which is copied into the ordered recipe.
/// The caller validates the project/capture/FileId binding before calling.
pub(crate) fn compose_with_candidate_retainer_and_revisions(
    store: &mut CollaborationStore,
    repo: &Path,
    request: &CompositionRequest,
    revisions: &BTreeMap<String, RecordId>,
    retainer: &mut CandidateRetainer<'_>,
) -> Result<Composition, ComposeError> {
    compose_inner(
        store,
        repo,
        request,
        CompositionInputs {
            deliveries: &request.deliveries,
            recomposition: None,
            revision_bindings: Some(revisions),
            seeded_conflict: None,
        },
        Some(retainer),
        &mut MergeProfile {
            engine: None,
            observations: Vec::new(),
            text_merges: 0,
            accepted_baseline: None,
        },
    )
}
