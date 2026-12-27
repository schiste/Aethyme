//! Contribution dependencies and the composition itself.

use super::*;

pub(super) fn depends_on(
    catalog: &BTreeMap<&str, &ContributionSpec>,
    id: &str,
    target: &str,
) -> bool {
    let mut seen = BTreeSet::new();
    let mut stack = vec![id];
    while let Some(next) = stack.pop() {
        if !seen.insert(next) {
            continue;
        }
        if let Some(spec) = catalog.get(next) {
            for required in &spec.requires {
                if required == target {
                    return true;
                }
                stack.push(required);
            }
        }
    }
    false
}

pub(super) fn catalog(
    request: &CompositionRequest,
) -> Result<BTreeMap<&str, &ContributionSpec>, ComposeError> {
    let mut catalog = BTreeMap::new();
    for spec in &request.catalog {
        if catalog.insert(spec.id.as_str(), spec).is_some() {
            return Err(ComposeError::InvalidRequest(format!(
                "contribution {} appears twice in the catalog",
                spec.id
            )));
        }
    }
    Ok(catalog)
}

pub(super) fn compose_inner(
    store: &mut CollaborationStore,
    repo: &Path,
    request: &CompositionRequest,
    inputs: CompositionInputs<'_>,
    candidate_retainer: Option<&mut CandidateRetainer<'_>>,
    profile: &mut MergeProfile<'_>,
) -> Result<Composition, ComposeError> {
    let archive_guard = crate::collaboration_gc::archive_use(store)
        .map_err(|source| io(&crate::collaboration_gc::lock_path(store), source))?;
    compose_inner_under_archive_guard(
        store,
        repo,
        request,
        inputs,
        candidate_retainer,
        profile,
        &archive_guard,
    )
}
