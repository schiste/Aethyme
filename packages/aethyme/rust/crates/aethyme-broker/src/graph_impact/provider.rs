//! The provider backed by the graph store.

use super::*;

impl GraphImpactProvider for GraphStoreImpactProvider {
    fn name(&self) -> &str {
        "caller_frontier"
    }

    fn lookup(&self, query: &GraphImpactQuery<'_>) -> GraphImpactLookup {
        let store_path = query.repo_root.join(".aethyme/graph_store.redb");
        let fragments_path = query.repo_root.join(".aethyme/graph");
        if !store_path.is_file() {
            return GraphImpactLookup::graph_missing(
                "no .aethyme/graph_store.redb found; semantic suggestions are unavailable",
            )
            .with_mode(query.mode);
        }

        let store_modified = match modified(&store_path) {
            Ok(modified) => modified,
            Err(error) => {
                return GraphImpactLookup::provider_error(format!(
                    "could not inspect .aethyme/graph_store.redb freshness: {error}"
                ))
                .with_mode(query.mode);
            }
        };
        let newest_fragment = match newest_modified(&fragments_path) {
            Ok(modified) => modified,
            Err(error) => {
                return GraphImpactLookup::provider_error(format!(
                    "could not inspect .aethyme/graph fragments: {error}"
                ))
                .with_mode(query.mode);
            }
        };
        if newest_fragment.is_some_and(|fragment| fragment > store_modified) {
            return GraphImpactLookup::graph_stale(
                ".aethyme/graph contains fragments newer than graph_store.redb; rebuild the graph before using semantic suggestions",
            )
            .with_mode(query.mode);
        }

        let store = match GraphStore::open_read_only(query.repo_root) {
            Ok(store) => store,
            Err(error) => {
                return GraphImpactLookup::provider_error(format!(
                    "could not open graph_store.redb for impact lookup: {error}"
                ))
                .with_mode(query.mode);
            }
        };
        let lookup = match query.mode {
            GraphImpactMode::Calls => caller_frontier(&store, query),
            GraphImpactMode::Imports => import_frontier(&store, query),
            GraphImpactMode::Documents => document_frontier(&store, query),
        };
        match lookup {
            Ok(lookup) => lookup,
            Err(error) => GraphImpactLookup::provider_error(format!(
                "{} frontier lookup failed: {error}",
                query.mode.as_str()
            ))
            .with_mode(query.mode),
        }
    }
}
