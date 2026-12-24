//! Linking the fragments of a repository.

use super::*;

/// One-shot helper: walk every fragment in the repo's graph store,
/// resolve `UnresolvedSymbol` placeholders, rewrite + persist.
///
/// Only `ctx.repo_root()` is consulted — `repo_name` and
/// `engine_version` are inputs to indexing (they shape NodeIds and
/// the bootstrap version file), but the linker operates purely on
/// what's already on disk, so it ignores them. Callers that don't
/// have an `IndexerContext` lying around should prefer
/// [`link_repo_path`] (path in, no context construction needed) or
/// [`link_with_store`] (already-opened store).
///
/// Idempotent: re-running on an already-linked repo is a near-no-op
/// (the only placeholders left are the unresolvable ones, which
/// resolve again to the same outcome). Tests cover this.
pub fn link_repo(ctx: &IndexerContext) -> Result<LinkSummary, LinkError> {
    let store = FragmentStore::open(ctx.repo_root()).map_err(LinkError::OpenStore)?;
    link_with_store(&store)
}

/// Same as [`link_repo`] but uses an already-opened
/// [`FragmentStore`]. Useful for callers that want to reuse the
/// store across phases.
pub fn link_with_store(store: &FragmentStore) -> Result<LinkSummary, LinkError> {
    aethyme_graph_storage::ensure_isolated_graph_write(store.repo_root())
        .map_err(LinkError::WriteGuard)?;
    // Phase A: build the in-memory global symbol index.
    //
    // We deliberately materialize this once rather than calling
    // `find_symbols` per placeholder — the linker hits every
    // placeholder × at-least-one-shard, which on MediaWiki-scale
    // (~10K modules, ~40K methods) would be tens of millions of
    // shard reads. The in-memory map fits in RAM (bounded by total
    // named-symbol count, ~7K for Aethyme self).
    let global_index = GlobalSymbolIndex::build(store)?;

    // Phase B: walk every fragment, resolve, rewrite.
    let source_paths = store
        .list_indexed_source_paths()
        .map_err(LinkError::OpenStore)?;

    eprintln!(
        "LINKRUN|{}",
        std::thread::current().name().unwrap_or("?")
    );

    // Rayon-parallel: each fragment's resolution is independent.
    // Per-fragment failures bubble up via collect::<Result>.
    let per_fragment: Vec<FragmentResolution> = source_paths
        .par_iter()
        .map(|source_path| -> Result<FragmentResolution, LinkError> {
            link_one_fragment(store, source_path, &global_index)
        })
        .collect::<Result<Vec<_>, _>>()?;

    // Phase C: aggregate stats from each fragment's resolution.
    let mut summary = LinkSummary {
        fragments_visited: per_fragment.len(),
        source_model_ms: global_index.source_model_ms,
        ..Default::default()
    };
    for r in &per_fragment {
        summary.placeholders_seen += r.placeholders_seen;
        summary.placeholders_resolved += r.placeholders_resolved;
        summary.edges_rewritten += r.edges_rewritten;
        summary.orphans_removed += r.orphans_removed;
        if r.was_rewritten {
            summary.fragments_rewritten += 1;
        }
    }
    Ok(summary)
}

/// Process one fragment: load it, resolve placeholders, rewrite
/// edges, drop orphans, and persist if anything changed.
fn link_one_fragment(
    store: &FragmentStore,
    source_path: &str,
    global_index: &GlobalSymbolIndex,
) -> Result<FragmentResolution, LinkError> {
    let fragment = store
        .read_fragment(source_path)
        .map_err(|e| LinkError::ReadFragment {
            source_path: source_path.to_string(),
            inner: e,
        })?;

    // Collect placeholders in this fragment, keyed by NodeId for
    // O(1) edge-target lookup below.
    let placeholders: HashMap<&NodeId, &Node> = fragment
        .nodes()
        .iter()
        .filter(|n| n.kind() == NodeKind::UnresolvedSymbol)
        .map(|n| (n.id(), n))
        .collect();
    let placeholders_seen = placeholders.len();

    if placeholders.is_empty() {
        // Fragment has no placeholders → nothing to do, no rewrite.
        return Ok(FragmentResolution {
            placeholders_seen: 0,
            placeholders_resolved: 0,
            edges_rewritten: 0,
            orphans_removed: 0,
            was_rewritten: false,
        });
    }

    // Track which placeholders had at least one of their incoming
    // edges successfully rewritten. Used for the
    // placeholders_resolved stat — distinct from the orphan check
    // below, which only depends on whether ANY edge still points
    // at the placeholder.
    let mut resolved_placeholders: HashSet<NodeId> = HashSet::new();
    let mut edges_rewritten = 0usize;
    let local_import_bindings =
        local_import_bindings(&fragment, &placeholders, source_path, global_index);

    let new_edges: Vec<Edge> = fragment
        .edges()
        .iter()
        .map(|edge| {
            if !placeholders.contains_key(edge.dst_id()) {
                // Edge points at something else — pass through.
                return edge.clone();
            }
            let placeholder = placeholders[edge.dst_id()];
            let traced = global_index.resolve_edge(
                source_path,
                placeholder,
                edge.attributes(),
                &local_import_bindings,
            );
            if matches!(edge.kind(), EdgeKind::Imports | EdgeKind::Calls) {
                let label = match (edge.attributes(), placeholder) {
                    (EdgeAttributes::Imports { import_path, .. }, _) => import_path.to_string(),
                    (_, Node::UnresolvedSymbol(p)) => p.name().to_string(),
                    _ => String::new(),
                };
                eprintln!(
                    "LINKEDGE|{source_path}|{:?}|{label}|{}",
                    edge.kind(),
                    traced.as_ref().map_or("-".to_string(), |t| format!(
                        "{}#{}",
                        t.file, t.symbol
                    ))
                );
            }
            match traced {
                Some(target) => {
                    edges_rewritten += 1;
                    resolved_placeholders.insert(edge.dst_id().clone());
                    edge.clone().with_dst_id(target.node_id)
                }
                None => edge.clone(),
            }
        })
        .collect();

    // A placeholder is an orphan iff no edge in the rewritten
    // edge list points at it. This single check subsumes both
    // "resolved with no surviving edges" and "had a non-Imports
    // edge that kept it alive" — `surviving_node_ids` already
    // reflects whichever case applies.
    let surviving_node_ids: HashSet<&NodeId> =
        new_edges.iter().map(Edge::dst_id).collect::<HashSet<_>>();
    let mut orphans_removed = 0usize;
    let new_nodes: Vec<Node> = fragment
        .nodes()
        .iter()
        .filter(|n| {
            if n.kind() != NodeKind::UnresolvedSymbol {
                return true;
            }
            if surviving_node_ids.contains(n.id()) {
                return true;
            }
            orphans_removed += 1;
            false
        })
        .cloned()
        .collect();

    let placeholders_resolved = resolved_placeholders.len();
    let was_rewritten = edges_rewritten > 0 || orphans_removed > 0;
    if !was_rewritten {
        return Ok(FragmentResolution {
            placeholders_seen,
            placeholders_resolved,
            edges_rewritten,
            orphans_removed,
            was_rewritten,
        });
    }
    let new_fragment = Fragment::new(fragment.file_path(), new_nodes, new_edges).map_err(|e| {
        LinkError::RebuildFragment {
            source_path: source_path.to_string(),
            inner: e,
        }
    })?;
    write_fragment(store.repo_root(), source_path, &new_fragment).map_err(|e| {
        LinkError::WriteFragment {
            source_path: source_path.to_string(),
            inner: e,
        }
    })?;
    Ok(FragmentResolution {
        placeholders_seen,
        placeholders_resolved,
        edges_rewritten,
        orphans_removed,
        was_rewritten,
    })
}

/// Convenience entry point: open a [`FragmentStore`] at the given
/// path and run the linker. Used by the binary CLI.
pub fn link_repo_path(repo_root: PathBuf) -> Result<LinkSummary, LinkError> {
    let store = FragmentStore::open(repo_root).map_err(LinkError::OpenStore)?;
    link_with_store(&store)
}
