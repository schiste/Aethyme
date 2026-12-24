//! Building the repository-wide symbol index.

use super::*;

impl FileImport {
    /// Every import `fragment` declares. An edge an earlier run resolved no
    /// longer has a placeholder, so its binding is the last path segment.
    fn read(fragment: &Fragment) -> Vec<Self> {
        let names: HashMap<&NodeId, &str> = fragment
            .nodes()
            .iter()
            .filter_map(|node| match node {
                Node::UnresolvedSymbol(p) => Some((node.id(), p.name())),
                _ => None,
            })
            .collect();
        fragment
            .edges()
            .iter()
            .filter_map(|edge| {
                let mut import = Self::of(edge.attributes(), "")?;
                import.binding = names
                    .get(edge.dst_id())
                    .copied()
                    .or_else(|| import.path.rsplit(['.', ':', '\\']).next())
                    .unwrap_or_default()
                    .to_string();
                Some(import)
            })
            .collect()
    }

    pub(in crate::linker) fn of(attrs: &EdgeAttributes, binding: &str) -> Option<Self> {
        let EdgeAttributes::Imports {
            import_path,
            is_namespace,
            is_named,
            ..
        } = attrs
        else {
            return None;
        };
        Some(FileImport {
            binding: binding.to_string(),
            path: import_path.to_string(),
            is_namespace: *is_namespace,
            is_named: *is_named,
        })
    }
}

impl GlobalSymbolIndex {
    pub(in crate::linker) fn build(store: &FragmentStore) -> Result<Self, LinkError> {
        // Two passes:
        //   1. Walk fragments for the file nodes and the imports each file
        //      declares (needed to follow re-exports).
        //   2. Walk index shards to populate the symbol maps.
        let mut files: HashMap<String, ResolvedRecord> = HashMap::new();
        let mut imports: HashMap<String, Vec<FileImport>> = HashMap::new();

        let source_paths = store
            .list_indexed_source_paths()
            .map_err(LinkError::OpenStore)?;
        for source_path in &source_paths {
            let fragment =
                store
                    .read_fragment(source_path)
                    .map_err(|e| LinkError::ReadFragment {
                        source_path: source_path.clone(),
                        inner: e,
                    })?;
            for node in fragment.nodes() {
                if let Node::File(_) = node {
                    files.insert(
                        source_path.clone(),
                        ResolvedRecord {
                            module: synthesize_module_name(source_path),
                            symbol: source_path.clone(),
                            kind: NodeKind::File,
                            node_id: node.id().clone(),
                            file: source_path.clone(),
                        },
                    );
                }
            }
            let declared = FileImport::read(&fragment);
            if !declared.is_empty() {
                imports.insert(source_path.clone(), declared);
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

        let started = Instant::now();
        let python = PythonRoots::new(&source_paths);
        let php = PhpNamespaces::new(store.repo_root(), &source_paths);
        let rust = imports
            .keys()
            .any(|path| Language::of(path) == Language::Rust)
            .then(|| RustPaths::build(store.repo_root(), &source_paths));

        Ok(GlobalSymbolIndex {
            by_name,
            by_module_and_name,
            files,
            imports,
            python,
            php,
            rust,
            source_model_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        })
    }
}
