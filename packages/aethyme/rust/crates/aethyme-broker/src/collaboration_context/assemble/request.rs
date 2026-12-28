//! Checking a request and reading what it brought.

use super::*;

/// The request's scope, sorted and without repeats, or why the request is
/// refused: an out-of-range budget first, then the size caps, then the paths.
pub(super) fn checked_scope(query: &ContextQuery) -> Result<Vec<Vec<u8>>, ContextError> {
    query.budget.check()?;
    if query.scope.is_empty() {
        return Err(ContextError::EmptyScope);
    }
    if query.scope.len() > MAX_SCOPE_PATHS
        || query
            .scope
            .iter()
            .any(|path| path.len() > MAX_SCOPE_PATH_BYTES)
        || query.analysis.len() > MAX_ANALYSIS_ENVELOPES
    {
        return Err(ContextError::RequestTooLarge);
    }
    let mut scope = query.scope.clone();
    scope.sort();
    scope.dedup();
    for path in &scope {
        validate_scope_path(path)?;
    }
    Ok(scope)
}

/// The request's analysis envelopes, checked and summarised.
pub(super) struct Analysed {
    pub(super) summaries: Vec<AnalysisSummary>,
    pub(super) scoped: Vec<bool>,
    pub(super) producer_statuses: Vec<Value>,
    pub(super) related_truncated: bool,
}

pub(super) fn analyse(
    store: &CollaborationStore,
    query: &ContextQuery,
    scope: &[Vec<u8>],
) -> Result<Analysed, ContextError> {
    let mut analysis = Vec::new();
    let mut scoped = Vec::with_capacity(query.analysis.len());
    let mut producer_statuses = Vec::with_capacity(query.analysis.len());
    for envelope in &query.analysis {
        let (checked, producer_status) =
            checked_analysis_envelope(store, envelope, query.source.as_ref());
        let bit = envelope_is_scoped(store, &checked, scope)?;
        scoped.push(bit);
        producer_statuses.push(text(producer_status.as_str()));
        analysis.push(AnalysisSummary::of(&checked, query.source.as_ref(), bit));
    }
    let mut related_seen = 0;
    let mut related_truncated = false;
    for summary in &mut analysis {
        let keep = MAX_RELATED_PATHS.saturating_sub(related_seen);
        if summary.related.len() > keep {
            summary.related.truncate(keep);
            related_truncated = true;
        }
        related_seen += summary.related.len();
    }
    Ok(Analysed {
        summaries: analysis,
        scoped,
        producer_statuses,
        related_truncated,
    })
}

/// The request as the result echoes it and the cache key commits to it.
pub(super) fn query_value(
    query: &ContextQuery,
    scope: &[Vec<u8>],
    producer_statuses: Vec<Value>,
) -> Value {
    object(
        [
            Some((
                "scope",
                Value::Array(scope.iter().map(|path| path_value(path)).collect()),
            )),
            query
                .source
                .as_ref()
                .map(|source| ("source", text(source.as_str()))),
            Some((
                "analysis",
                Value::Array(
                    query
                        .analysis
                        .iter()
                        .map(|envelope| text(envelope.to_record().1.as_str()))
                        .collect(),
                ),
            )),
            Some(("analysis_producer_status", Value::Array(producer_statuses))),
            Some((
                "budget",
                object(vec![
                    ("max_items", integer(query.budget.max_items)),
                    ("max_brief_tokens", integer(query.budget.max_brief_tokens)),
                    ("max_matched_paths", integer(query.budget.max_matched_paths)),
                    ("max_bytes", integer(query.budget.max_bytes)),
                ]),
            )),
        ]
        .into_iter()
        .flatten()
        .collect(),
    )
}
