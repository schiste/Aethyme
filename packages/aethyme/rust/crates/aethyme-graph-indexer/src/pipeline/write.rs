//! Indexing a repository to disk.

use super::*;

/// One-shot helper: walk the repo, dispatch each code file to its
/// registered language indexer, build all fragments + index shards,
/// write them through the storage layer to their canonical paths.
///
/// Uses the default registry (which currently includes only
/// PythonIndexer). For per-call control, use `index_repo_to_disk_with`.
pub fn index_repo_to_disk(
    ctx: &IndexerContext,
    options: &WalkOptions,
) -> Result<IndexRepoSummary, IndexRepoError> {
    let registry = default_registry();
    index_repo_to_disk_with(ctx, options, &registry)
}

/// Same as [`index_repo_to_disk`] but accepts an explicit registry.
///
/// Source discovery, in-memory indexing, and fragment serialization are
/// separate measured phases. The per-file indexing and serialization phases
/// remain parallelized across rayon's thread pool.
pub fn index_repo_to_disk_with(
    ctx: &IndexerContext,
    options: &WalkOptions,
    registry: &LanguageRegistry,
) -> Result<IndexRepoSummary, IndexRepoError> {
    aethyme_graph_storage::ensure_isolated_graph_write(ctx.repo_root())
        .map_err(IndexRepoError::WriteGuard)?;
    let discovery_started = Instant::now();
    let walk = walk_source_tree(ctx, options).map_err(IndexRepoError::Walk)?;
    let source_discovery_elapsed_us = discovery_started.elapsed().as_micros();
    let total_files = walk.files.len();
    let total_skipped = walk.skipped.len();

    let indexing_started = Instant::now();
    // Build every fragment in memory first so parsing/indexing and serialization
    // have distinct wall-clock boundaries instead of an ambiguous combined time.
    let per_file: Vec<PerFile> = walk
        .files
        .par_iter()
        .map(|indexed| -> Result<PerFile, IndexRepoError> {
            let language_indexer = registry.get(&indexed.language);
            // The walker already skipped files above the size limit, so
            // every file reaching here is bounded.
            let needs_parse = language_indexer.is_some() || surface_flow::should_scan(indexed);
            let needs_content = needs_parse || relationships::should_read(indexed);
            let mut read_error = None;
            let content = if needs_content {
                let abs = ctx.repo_root().join(&*indexed.source_path);
                match std::fs::read_to_string(&abs) {
                    Ok(content) => Some(content),
                    // A document read only for its links (say, a
                    // non-UTF-8 Markdown file) is simply left unlinked;
                    // it is not a coverage failure.
                    Err(error) => {
                        if needs_parse {
                            read_error = Some(error.to_string());
                        }
                        None
                    }
                }
            } else {
                None
            };

            let is_code_file = matches!(&indexed.top_node, aethyme_graph_schema::Node::File(_));
            let mut status = if !is_code_file {
                CoverageFileStatus::NonCode
            } else if language_indexer.is_some() {
                CoverageFileStatus::Parsed
            } else {
                CoverageFileStatus::Unsupported
            };
            let mut parser = language_indexer.map(|indexer| indexer.parser());
            let mut exclusion_reason = if is_code_file && language_indexer.is_none() {
                Some(ExclusionReason::ParserUnavailable)
            } else {
                None
            };
            if read_error.is_some() {
                if is_code_file && language_indexer.is_some() {
                    status = CoverageFileStatus::Partial;
                }
                exclusion_reason = Some(ExclusionReason::ReadError);
            }
            let mut combined = LanguageIndexResult::default();
            if let (Some(indexer), Some(content)) = (language_indexer, content.as_deref()) {
                match indexer.index_file(ctx, indexed, content) {
                    Ok(output) => {
                        combined.additional_nodes.extend(output.additional_nodes);
                        combined.additional_edges.extend(output.additional_edges);
                    }
                    Err(error) => {
                        status = CoverageFileStatus::Partial;
                        exclusion_reason = Some(language_error_reason(&error));
                    }
                }
            }
            if surface_flow::should_scan(indexed)
                && let Some(content) = content.as_deref()
            {
                match surface_flow::index_file(ctx, indexed, content) {
                    Ok(output) => {
                        combined.additional_nodes.extend(output.additional_nodes);
                        combined.additional_edges.extend(output.additional_edges);
                    }
                    Err(error) => {
                        if status == CoverageFileStatus::Parsed {
                            status = CoverageFileStatus::Partial;
                        }
                        if exclusion_reason.is_none() {
                            exclusion_reason = Some(language_error_reason(&error));
                        }
                    }
                }
            }
            let lang_output =
                if combined.additional_nodes.is_empty() && combined.additional_edges.is_empty() {
                    None
                } else {
                    Some(combined)
                };

            let built = build_fragment(indexed, lang_output).map_err(IndexRepoError::Build)?;

            let source_bytes = content.as_ref().map_or(0, |content| content.len() as u64);
            let pending_relationships = content.as_deref().and_then(|content| {
                relationships::index_non_code(ctx.repo_name(), indexed, content)
            });
            let declared = content
                .as_deref()
                .and_then(|content| declared_decisions::read(indexed, content));
            let observation = observe_file(
                indexed,
                &built,
                content.as_deref(),
                parser.take(),
                status,
                exclusion_reason,
            );
            Ok((
                built,
                source_bytes,
                observation,
                pending_relationships,
                declared,
            ))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut built_fragments: Vec<BuiltFragment> = Vec::with_capacity(per_file.len());
    let mut observations = Vec::with_capacity(per_file.len());
    let mut pending_relationships = Vec::new();
    let mut declared_decisions = Vec::new();
    let mut source_bytes_read = 0_u64;
    for (built, source_bytes, observation, pending, declared) in per_file {
        declared_decisions.extend(declared);
        source_bytes_read += source_bytes;
        built_fragments.push(built);
        observations.push(observation);
        if let Some(pending) = pending {
            pending_relationships.push(pending);
        }
    }

    relationships::apply(&mut built_fragments, pending_relationships)
        .map_err(|error| IndexRepoError::Build(BuildFragmentError::Fragment(error)))?;
    let declared_stats = declared_apply::apply(&mut built_fragments, declared_decisions)
        .map_err(|error| IndexRepoError::Build(BuildFragmentError::Fragment(error)))?;
    let source_indexing_elapsed_us = indexing_started.elapsed().as_micros();

    let mut counts_by_kind: BTreeMap<NodeKind, usize> = BTreeMap::new();
    let mut total_edges = 0_usize;
    for built in &built_fragments {
        for node in built.fragment.nodes() {
            *counts_by_kind.entry(node.kind()).or_default() += 1;
        }
        total_edges += built.fragment.edge_count();
    }

    // Captured before this pass rewrites `units.ndjson`, so pruning can tell
    // what the previous run owned.
    let previously_indexed = previously_indexed_paths(ctx.repo_root());

    let serialization_started = Instant::now();
    let fragments_written: Vec<PathBuf> = built_fragments
        .par_iter()
        .map(|built| {
            write_fragment(ctx.repo_root(), &built.source_path, &built.fragment)
                .map_err(IndexRepoError::FragmentWrite)
        })
        .collect::<Result<Vec<_>, _>>()?;

    // Index shards: emit SymbolRecords from each built fragment's
    // FULL node list, not just the file-level walk. This is what
    // makes find_symbols by name work for AST-extracted symbols
    // (Function, Class, Method, etc.).
    let records = build_index_records(&built_fragments);
    let records_vec: Vec<(String, Vec<SymbolRecord>)> = records.into_iter().collect();
    let mut shards_written: Vec<PathBuf> = records_vec
        .par_iter()
        .map(|(module, recs)| -> Result<PathBuf, IndexRepoError> {
            write_index_shard(ctx.repo_root(), module, recs)
                .map_err(IndexRepoError::IndexShardWrite)
        })
        .collect::<Result<Vec<_>, _>>()?;
    // Canonical sort by path for deterministic summary output.
    shards_written.sort();

    let currently_indexed: std::collections::HashSet<String> = built_fragments
        .iter()
        .map(|built| built.source_path.to_string())
        .collect();

    // A module may also lose its last symbol while its file survives.
    // The complete set of emitted shards accounts for shared module names.
    //
    // Writing is not enough to keep the fragment store accurate: a
    // deleted or renamed source leaves its `*.bin` fragment and its
    // `_index/*.ndjson` shard behind forever. The linker keeps reading
    // those shards, so symbols from a file that no longer exists stay
    // in the symbol index and resolve as if they were live.
    //
    // `aethyme graph refresh` avoided this by deleting the whole graph
    // directory before rebuilding, so the divergence was invisible on
    // that path; only a direct `index_repo_to_disk` accumulated stale
    // artifacts. Pruning here makes both paths behave the same.
    let stale_artifacts = prune_stale_artifacts(
        ctx.repo_root(),
        &previously_indexed,
        &currently_indexed,
        &shards_written,
    )
    .map_err(IndexRepoError::WriteGuard)?;

    let coverage = assemble(ctx, &walk, &observations, &built_fragments);
    let coverage_paths = if ctx.source_revision().is_some() {
        let (coverage_path, units_path) =
            write_coverage_artifacts(ctx.repo_root(), &coverage.report, &coverage.units)
                .map_err(IndexRepoError::CoverageWrite)?;
        vec![coverage_path, units_path]
    } else {
        Vec::new()
    };
    let fragment_serialization_elapsed_us = serialization_started.elapsed().as_micros();
    let fragment_bytes_written = fragments_written
        .iter()
        .chain(shards_written.iter())
        .chain(coverage_paths.iter())
        .filter_map(|path| std::fs::metadata(path).ok().map(|metadata| metadata.len()))
        .sum();
    let total_nodes = counts_by_kind.values().sum();

    Ok(IndexRepoSummary {
        total_files,
        total_skipped,
        fragments_written,
        shards_written,
        stale_artifacts_removed: stale_artifacts.len(),
        counts_by_kind,
        total_nodes,
        total_edges,
        coverage,
        observability: IndexRepoObservability {
            source_discovery_elapsed_us,
            source_indexing_elapsed_us,
            fragment_serialization_elapsed_us,
            source_bytes_read,
            fragment_bytes_written,
            decision_edges: declared_stats.decision_edges,
            deprecation_edges: declared_stats.deprecation_edges,
            unresolved_decision_targets: declared_stats.unresolved_decision_targets,
            declaration_diagnostics: declared_stats.diagnostics,
        },
    })
}
