//! Incoming edges and edge totals.

use super::*;

impl GraphStore {
    /// Find function/class symbols by exact simple name, case-insensitive.
    pub fn find_symbols(
        &self,
        name: &str,
        kind: Option<StoredNodeKind>,
    ) -> Result<Vec<SymbolLookup>, GraphStoreError> {
        find_symbols_from(&self.db, name, kind)
    }

    /// Return bounded function/class symbol candidates for exact, prefix,
    /// component, path, and area signals.
    pub fn symbols_matching(&self, query: &str) -> Result<Vec<SymbolCandidate>, GraphStoreError> {
        symbols_matching_from(&self.db, query, SymbolMatchOptions::default())
    }
}

impl ReadOnlyGraphStore {
    /// Find function/class symbols by exact simple name, case-insensitive.
    pub fn find_symbols(
        &self,
        name: &str,
        kind: Option<StoredNodeKind>,
    ) -> Result<Vec<SymbolLookup>, GraphStoreError> {
        find_symbols_from(&self.db, name, kind)
    }

    /// Return bounded function/class symbol candidates for exact, prefix,
    /// component, path, and area signals.
    pub fn symbols_matching(&self, query: &str) -> Result<Vec<SymbolCandidate>, GraphStoreError> {
        symbols_matching_from(&self.db, query, SymbolMatchOptions::default())
    }
}
