//! What is computed from a map: edge counts and the query index.

use super::{EdgeKind, ImportMap, ImportQuery};

impl ImportMap {
    pub fn edge_count(&self) -> usize {
        self.files
            .iter()
            .flat_map(|file| &file.refs)
            .map(|reference| reference.targets.len())
            .sum()
    }

    /// Local-looking references that resolved to nothing.
    pub fn unresolved_local_count(&self) -> usize {
        self.files
            .iter()
            .flat_map(|file| &file.refs)
            .filter(|reference| {
                reference.targets.is_empty()
                    && reference.kind != EdgeKind::DataRef
                    && looks_local(&reference.spec)
            })
            .count()
    }

    /// Build the reverse index used by [`Related`](super::Related) queries.
    pub fn query(&self) -> ImportQuery<'_> {
        ImportQuery::new(self)
    }
}

fn looks_local(spec: &str) -> bool {
    spec.starts_with('.') || spec.starts_with("@/") || spec.starts_with("~/")
}
