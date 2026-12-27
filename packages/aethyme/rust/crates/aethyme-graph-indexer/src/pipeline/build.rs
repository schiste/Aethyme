//! Building the fragments of the source files.

use super::*;

/// One file's build products, gathered in parallel then merged in order.
pub(in crate::pipeline) type PerFile = (
    BuiltFragment,
    u64,
    FileCoverageObservation,
    Option<relationships::PendingNonCode>,
    Option<declared_decisions::DeclaredDecisions>,
);

/// Build a Fragment from a single IndexedFile, optionally enriched
/// by a language-specific indexer.
///
/// If `language_indexer_output` is Some, its nodes + edges are merged
/// with the IndexedFile's top-level node. Pass None for non-code
/// files (NonCodeFile) and for code files whose language has no
/// registered indexer.
pub fn build_fragment(
    indexed: &IndexedFile,
    language_indexer_output: Option<crate::language::LanguageIndexResult>,
) -> Result<BuiltFragment, BuildFragmentError> {
    let (additional_nodes, additional_edges) = match language_indexer_output {
        Some(r) => (r.additional_nodes, r.additional_edges),
        None => (Vec::new(), Vec::new()),
    };
    let mut nodes = Vec::with_capacity(additional_nodes.len() + 1);
    nodes.push(indexed.top_node.clone());
    nodes.extend(additional_nodes);
    let fragment = Fragment::new(&indexed.source_path, nodes, additional_edges)
        .map_err(BuildFragmentError::Fragment)?;
    Ok(BuiltFragment {
        source_path: indexed.source_path.clone(),
        fragment,
    })
}

/// Default registry: includes every language indexer the crate
/// ships. Called by `index_repo_to_disk`; callers who want
/// per-call control can build their own registry and pass it.
pub fn default_registry() -> LanguageRegistry {
    let mut registry = LanguageRegistry::new();
    registry.register(PythonIndexer::new());
    // The walker classifies `.js`/`.jsx`/`.cjs`/`.mjs` as `javascript`
    // (see `language_map::infer_language_from_extension`), so the oxc
    // indexer has to answer to that tag too or every JavaScript file
    // falls through as `parser_unavailable`.
    registry.register_alias(TypeScriptIndexer::new(), "javascript");
    registry.register(RustIndexer::new());
    // PhpIndexer construction can fail (tree-sitter `set_language`
    // returns Result). For the default registry we ignore the
    // error — if PHP support is broken, files just fall through
    // to the filesystem-only path, which is more graceful than
    // failing the whole indexer.
    if let Ok(php) = PhpIndexer::new() {
        registry.register(php);
    }
    registry
}

/// Build SymbolRecord entries from a list of built fragments,
/// grouped by module.
///
/// For each fragment, emit one record per named node (Function,
/// Class, Method, Interface, etc.). The module name is synthesized
/// from the source path (currently `/` → `.` with extension
/// stripped). Container-only kinds without names (Directory,
/// Statement, Expression, untagged Comments) are skipped — they
/// have nothing useful to look up by name.
///
/// Returns a `BTreeMap<module_name, Vec<SymbolRecord>>` so the
/// caller can write one shard per module.
pub fn build_index_records(
    built_fragments: &[BuiltFragment],
) -> BTreeMap<String, Vec<SymbolRecord>> {
    let mut records_by_module: BTreeMap<String, Vec<SymbolRecord>> = BTreeMap::new();
    for built in built_fragments {
        let module = synthesize_module_name(&built.source_path);
        for node in built.fragment.nodes() {
            let Some(symbol_name) = node.name() else {
                // Unnamed kinds (Statement, Expression, anon
                // comments) don't go into the symbol index.
                continue;
            };
            // For the top-level File node, the basename without
            // extension is more useful as the "symbol" than the
            // path-derived synthesized name (which is already in
            // the module field).
            let symbol_text = if matches!(
                node.kind(),
                aethyme_graph_schema::NodeKind::File | aethyme_graph_schema::NodeKind::NonCodeFile
            ) {
                continue; // File/NonCodeFile name() returns None anyway
            } else {
                symbol_name.to_string()
            };
            records_by_module
                .entry(module.clone())
                .or_default()
                .push(SymbolRecord {
                    module: module.clone().into(),
                    symbol: symbol_text.into(),
                    kind: node.kind(),
                    node_id: node.id().clone(),
                    file: built.source_path.clone(),
                });
        }
    }
    records_by_module
}

/// Module name from a source path: replace `/` with `.`, strip the
/// file extension. Example: `src/cli.py` → `src.cli`. Languages
/// with non-path-based module naming (e.g. Rust's `mod` declarations)
/// will override this when their indexers land.
pub(in crate::pipeline) fn synthesize_module_name(source_path: &str) -> String {
    let without_ext = source_path
        .rsplit_once('.')
        .map(|(stem, _)| stem)
        .unwrap_or(source_path);
    without_ext.replace('/', ".")
}
