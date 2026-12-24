//! Task localization and symbol lookups against the graph store.

use super::*;

pub(in crate::explore) fn task_localize_redb(
    store: &ReadOnlyGraphStore,
    request: &str,
) -> Result<serde_json::Value, ExploreError> {
    let task = TaskInput::from_task_text(request);
    let anchors = task_anchors_view_redb(store, &task)
        .map_err(|e| ExploreError::EngineAnalyzer(e.to_string()))?;
    let scope = task_scope_view_redb(store, &task)
        .map_err(|e| ExploreError::EngineAnalyzer(e.to_string()))?;
    let next = task_next_view_redb(store, &task)
        .map_err(|e| ExploreError::EngineAnalyzer(e.to_string()))?;
    let rendered = crate::json::task_localization_view(&anchors, &scope, &next);
    serde_json::from_str(&rendered)
        .map_err(|e| ExploreError::InvalidResponse(format!("redb task-localize JSON: {e}")))
}

pub(in crate::explore) fn symbol_batch_redb(
    store: &ReadOnlyGraphStore,
    queries: &[String],
    limit: usize,
) -> Result<SymbolBatchResults, ExploreError> {
    let mut by_query: std::collections::BTreeMap<String, Vec<SymbolHit>> =
        std::collections::BTreeMap::new();
    for query in queries {
        let parsed = symbol_search_redb(store, query, limit)
            .map_err(|e| ExploreError::EngineAnalyzer(e.to_string()))?
            .into_iter()
            .map(SymbolHit::from_search_hit)
            .collect();
        by_query.insert(query.clone(), parsed);
    }
    Ok(SymbolBatchResults {
        query_order: queries.to_vec(),
        by_query,
    })
}

impl SymbolHit {
    fn from_search_hit(hit: SearchHit) -> Self {
        SymbolHit {
            name: hit.name,
            kind: hit.kind,
            file: hit.file,
            line: hit.line as u64,
            score: i64::from(hit.score),
        }
    }
}
