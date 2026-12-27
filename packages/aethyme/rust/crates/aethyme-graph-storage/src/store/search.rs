//! Finding symbols and the fragment that holds a node.

use aethyme_graph_schema::{NodeId, NodeKind};

use super::{FragmentStore, StoreLookupError};
use crate::disk::IndexShardReadError;
use crate::fragment::Fragment;
use crate::index_shard::SymbolRecord;

impl FragmentStore {
    /// Look up symbols by (optional module, name, optional kind).
    ///
    /// If `module` is `Some`, only that module's shard is consulted
    /// (fast path: one shard read). If `None`, every shard is
    /// scanned (slow path: O(shards × records)). If `kind` is
    /// `Some`, results are filtered to that kind.
    pub fn find_symbols(
        &self,
        module: Option<&str>,
        name: &str,
        kind: Option<NodeKind>,
    ) -> Result<Vec<SymbolRecord>, StoreLookupError> {
        let modules = match module {
            Some(m) => vec![m.to_string()],
            None => self.list_modules().map_err(StoreLookupError::Open)?,
        };
        let mut hits = Vec::new();
        for m in &modules {
            let records = match self.read_index_shard(m) {
                Ok(r) => r,
                // A missing shard for a listed module would be
                // weird, but we'd rather skip than fail the
                // whole query.
                Err(IndexShardReadError::Io(_)) => continue,
                Err(e) => return Err(StoreLookupError::Read(e)),
            };
            for record in records {
                if &*record.symbol != name {
                    continue;
                }
                if let Some(want_kind) = kind
                    && record.kind != want_kind
                {
                    continue;
                }
                hits.push(record);
            }
        }
        hits.sort_by(|a, b| {
            a.module
                .cmp(&b.module)
                .then_with(|| a.kind.name().cmp(b.kind.name()))
                .then_with(|| a.file.cmp(&b.file))
        });
        Ok(hits)
    }

    /// Look up the fragment containing a specific NodeId.
    ///
    /// Returns the fragment, or None if no fragment claims to
    /// hold that NodeId.
    pub fn fragment_for_node(
        &self,
        node_id: &NodeId,
    ) -> Result<Option<Fragment>, StoreLookupError> {
        // Walk fragments and check each for the node. O(fragments)
        // — fine for repos with hundreds of fragments, becomes
        // slow at MediaWiki scale (~10K fragments). A
        // node_id → source_path index is a natural future
        // optimization once we have a use case.
        let source_paths = self
            .list_indexed_source_paths()
            .map_err(StoreLookupError::Open)?;
        for source_path in source_paths {
            let frag = self
                .read_fragment(&source_path)
                .map_err(StoreLookupError::Fragment)?;
            if frag.nodes().iter().any(|n| n.id() == node_id) {
                return Ok(Some(frag));
            }
        }
        Ok(None)
    }
}
