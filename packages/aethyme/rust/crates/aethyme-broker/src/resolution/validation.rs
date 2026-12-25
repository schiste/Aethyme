//! Refusing a composition the request did not produce.

use super::*;

/// Refuse a composition that `request` did not produce: an order naming
/// something not delivered, or a baseline or recipe that disagrees.
pub(super) fn validate(
    store: &CollaborationStore,
    request: &CompositionRequest,
    composition: &Composition,
) -> Result<Option<String>, ResolutionError> {
    for id in &composition.order {
        if !request.deliveries.contains(id) && !request.catalog.iter().any(|s| s.id == *id) {
            return Err(invalid(format!(
                "the composition applied {id}, which the request does not know"
            )));
        }
    }
    let baseline = match &composition.outcome {
        CompositionOutcome::Candidate(candidate) => Some(&candidate.baseline),
        CompositionOutcome::Conflict { baseline, .. }
        | CompositionOutcome::NoChange { baseline } => Some(baseline),
        _ => None,
    };
    if let Some(baseline) = baseline
        && *baseline != request.baseline
    {
        return Err(invalid(format!(
            "the composition is on {}, the request on {}",
            baseline.as_str(),
            request.baseline.as_str()
        )));
    }
    let Some(candidate) = composition.outcome.candidate() else {
        return Ok(None);
    };
    let Some(recipe) = &composition.recipe else {
        return Err(invalid("a candidate without its recipe"));
    };
    let record = composer::read_recipe(store, recipe)?;
    if record.get("accepted_baseline").is_some() {
        return Err(invalid(
            "incremental accepted-baseline resolution needs its own appointed profile",
        ));
    }
    let field = |name: &str| match record.get(name) {
        Some(Value::String(text)) => text.clone(),
        _ => String::new(),
    };
    if field("candidate") != candidate.subject.as_str()
        || field("candidate_commit") != candidate.commit.as_str()
        || field("baseline_commit") != request.baseline.as_str()
        || field("profile") != candidate.producer.profile()
    {
        return Err(invalid(
            "the candidate does not match its recipe: subject, commit, baseline or profile",
        ));
    }
    Ok(Some(field("profile")))
}
