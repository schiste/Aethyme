//! The graph provider `proof plan` hands to `changed_symbols`.

use crate::{GraphImpactLookup, GraphImpactProvider, GraphImpactQuery};

/// `changed_symbols` needs no impact traversal; this provider answers
/// "missing" without opening the graph store.
pub(super) struct SymbolsOnly;

impl GraphImpactProvider for SymbolsOnly {
    fn name(&self) -> &str {
        "proof_lane_symbols_only"
    }

    fn lookup(&self, _query: &GraphImpactQuery<'_>) -> GraphImpactLookup {
        GraphImpactLookup::graph_missing("proof plan reads changed symbols only")
    }
}
