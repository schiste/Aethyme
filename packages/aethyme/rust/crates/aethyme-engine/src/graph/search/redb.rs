//! Scoring a symbol against a query.

use super::*;

/// Redb-backed V2 symbol search. The store owns bounded candidate lookup and
/// multi-signal ranking; this adapter preserves the SearchHit JSON contract.
pub fn symbol_search_redb(
    store: &ReadOnlyGraphStore,
    query: &str,
    limit: usize,
) -> Result<Vec<SearchHit>, GraphStoreError> {
    let tokens: Vec<String> = query.split_whitespace().map(|s| s.to_string()).collect();
    symbol_search_redb_multi(store, &tokens, limit)
}

/// Exact redb lookup for callers that already have tokenized task/query text.
pub fn symbol_search_redb_multi(
    store: &ReadOnlyGraphStore,
    tokens: &[String],
    limit: usize,
) -> Result<Vec<SearchHit>, GraphStoreError> {
    if tokens.is_empty() || limit == 0 {
        return Ok(Vec::new());
    }
    let query = tokens.join(" ");
    let candidates = store.symbols_matching_with(
        &query,
        SymbolMatchOptions {
            limit,
            ..SymbolMatchOptions::default()
        },
    )?;
    Ok(candidates
        .into_iter()
        .map(symbol_candidate_to_search_hit)
        .collect())
}

pub(super) fn stored_symbol_kind(kind: StoredNodeKind) -> &'static str {
    match kind {
        StoredNodeKind::Repository => "repository",
        StoredNodeKind::Directory => "directory",
        StoredNodeKind::Function => "function",
        StoredNodeKind::Class => "class",
        StoredNodeKind::File => "file",
        StoredNodeKind::Area => "area",
        StoredNodeKind::Doc => "doc",
        StoredNodeKind::Config => "config",
        StoredNodeKind::BehaviorTestSurface => "behavior_test_surface",
        StoredNodeKind::CliSurface => "cli_surface",
        StoredNodeKind::CredentialOperation => "credential_operation",
        StoredNodeKind::JobSurface => "job_surface",
        StoredNodeKind::MiddlewareInstallation => "middleware_installation",
        StoredNodeKind::ProxySurface => "proxy_surface",
        StoredNodeKind::QueueSurface => "queue_surface",
        StoredNodeKind::RouteSurface => "route_surface",
        StoredNodeKind::WebhookSurface => "webhook_surface",
        StoredNodeKind::WorkerSurface => "worker_surface",
        StoredNodeKind::Unresolved => "unresolved",
    }
}
