//! Store-wide counts over every fragment.

use std::collections::BTreeSet;

use aethyme_graph_schema::NodeKind;

use super::{FragmentStore, StoreLookupError};

impl FragmentStore {
    /// Count nodes by kind across the whole store. Useful for
    /// observability/health checks.
    pub fn count_nodes_by_kind(
        &self,
    ) -> Result<std::collections::BTreeMap<NodeKind, usize>, StoreLookupError> {
        let mut counts: std::collections::BTreeMap<NodeKind, usize> = Default::default();
        let source_paths = self
            .list_indexed_source_paths()
            .map_err(StoreLookupError::Open)?;
        for source_path in source_paths {
            let frag = self
                .read_fragment(&source_path)
                .map_err(StoreLookupError::Fragment)?;
            for node in frag.nodes() {
                *counts.entry(node.kind()).or_default() += 1;
            }
        }
        Ok(counts)
    }

    /// Distinct languages observed across all `File` nodes in the
    /// store. Read from each File's `language` field. Useful for
    /// "which languages does this repo have?"
    pub fn list_languages(&self) -> Result<BTreeSet<String>, StoreLookupError> {
        use aethyme_graph_schema::Node;
        let mut langs: BTreeSet<String> = BTreeSet::new();
        let source_paths = self
            .list_indexed_source_paths()
            .map_err(StoreLookupError::Open)?;
        for source_path in source_paths {
            let frag = self
                .read_fragment(&source_path)
                .map_err(StoreLookupError::Fragment)?;
            for node in frag.nodes() {
                if let Node::File(f) = node {
                    langs.insert(f.language().to_string());
                }
            }
        }
        Ok(langs)
    }
}
