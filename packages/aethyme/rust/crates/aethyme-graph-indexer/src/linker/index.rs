//! Building the repository-wide symbol index.

use super::*;

impl GlobalSymbolIndex {
    pub(in crate::linker) fn build(store: &FragmentStore) -> Result<Self, LinkError> {
        // Two passes:
        //   1. Walk fragments to populate `module_to_file_node`
        //      (needed for namespace-import resolution).
        //   2. Walk index shards to populate the symbol maps.
        let mut module_to_file_node: HashMap<String, ResolvedRecord> = HashMap::new();

        for source_path in store
            .list_indexed_source_paths()
            .map_err(LinkError::OpenStore)?
        {
            let fragment =
                store
                    .read_fragment(&source_path)
                    .map_err(|e| LinkError::ReadFragment {
                        source_path: source_path.clone(),
                        inner: e,
                    })?;
            for node in fragment.nodes() {
                if let Node::File(_) = node {
                    let module = synthesize_module_name(&source_path);
                    module_to_file_node.insert(
                        module.clone(),
                        ResolvedRecord {
                            module,
                            symbol: source_path.clone(),
                            kind: NodeKind::File,
                            node_id: node.id().clone(),
                            file: source_path.clone(),
                        },
                    );
                }
            }
        }

        let mut by_name: HashMap<String, Vec<ResolvedRecord>> = HashMap::new();
        let mut by_module_and_name: HashMap<(String, String), Vec<ResolvedRecord>> = HashMap::new();

        let modules = store.list_modules().map_err(LinkError::OpenStore)?;
        for module in &modules {
            let records =
                store
                    .read_index_shard(module)
                    .map_err(|e| LinkError::ReadIndexShard {
                        module: module.clone(),
                        inner: e,
                    })?;
            for record in records {
                if record.kind == NodeKind::UnresolvedSymbol {
                    // Imports-from-imports: skip these in the
                    // global index. We don't want one file's
                    // placeholder to resolve to another file's
                    // placeholder — that'd just be a redirected
                    // dead end.
                    continue;
                }
                let resolved = symbol_record_to_resolved(&record);
                by_name
                    .entry(resolved.symbol.clone())
                    .or_default()
                    .push(resolved.clone());
                by_module_and_name
                    .entry((resolved.module.clone(), resolved.symbol.clone()))
                    .or_default()
                    .push(resolved);
            }
        }

        Ok(GlobalSymbolIndex {
            by_name,
            by_module_and_name,
            module_to_file_node,
        })
    }
}
