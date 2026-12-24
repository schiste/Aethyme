//! Assembling the coverage report.

use super::*;

pub(crate) fn assemble(
    ctx: &IndexerContext,
    walk: &FilesystemIndexResult,
    observations: &[FileCoverageObservation],
    built_fragments: &[BuiltFragment],
) -> IndexCoverage {
    let mut report = GraphCoverage {
        schema_version: aethyme_graph_storage::GRAPH_COVERAGE_SCHEMA_VERSION,
        available: true,
        source_revision: ctx.source_revision().map(str::to_owned),
        indexed_revision: ctx.source_revision().map(str::to_owned),
        source_tree_sha256: ctx.source_tree_digest().map(str::to_owned),
        indexed_tree_sha256: ctx.source_tree_digest().map(str::to_owned),
        engine_version: ctx.engine_version().to_string(),
        coverage_mode: "partial".into(),
        safe_to_use: false,
        gaps: Vec::new(),
        files: CoverageFiles {
            discovered: (walk.files.len() + walk.skipped.len()) as u64,
            ..CoverageFiles::default()
        },
        bytes: CoverageBytes::default(),
        by_language: BTreeMap::new(),
        use_evidence_by_language: Some(use_evidence(observations, built_fragments)),
        by_parser: BTreeMap::new(),
        exclusion_reasons: BTreeMap::new(),
        node_counts_by_kind: BTreeMap::new(),
        node_counts_by_category: BTreeMap::new(),
        edge_counts_by_kind: BTreeMap::new(),
        edge_counts_by_category: BTreeMap::new(),
        unit_count: 0,
    };
    // The current indexer emits Tests relationships when present. A complete
    // index with none is still evidence that this edge kind was checked.
    report
        .edge_counts_by_kind
        .insert(EdgeKind::Tests.name().into(), 0);
    let mut units = Vec::new();
    let mut unlocated_units = 0;

    for observation in observations {
        observe_file_counts(&mut report, observation, ctx.repo_root());
        unlocated_units += observation.unlocated_units;
        units.extend(observation.units.iter().cloned());
    }

    for skipped in &walk.skipped {
        let bytes = std::fs::metadata(ctx.repo_root().join(&*skipped.source_path))
            .map(|metadata| metadata.len())
            .unwrap_or(0);
        report.files.excluded += 1;
        report.bytes.excluded += bytes;
        report.bytes.discovered += bytes;
        let reason = skip_reason(skipped.reason);
        *report.exclusion_reasons.entry(reason).or_default() += 1;
    }

    for fragment in built_fragments {
        for node in fragment.fragment.nodes() {
            increment(&mut report.node_counts_by_kind, node.kind().name());
            increment(
                &mut report.node_counts_by_category,
                node.kind().category().name(),
            );
        }
        for edge in fragment.fragment.edges() {
            increment(&mut report.edge_counts_by_kind, edge.kind().name());
            increment(
                &mut report.edge_counts_by_category,
                edge.kind().category().name(),
            );
        }
    }

    sort_units(&mut units);
    report.unit_count = units.len() as u64;
    if ctx.source_revision().is_none() {
        report.gaps.push("source_revision_unbound".into());
    }
    if ctx.source_tree_digest().is_none() {
        report.gaps.push("source_tree_unbound".into());
    }
    if report.files.excluded > 0 {
        report.gaps.push("excluded_files".into());
    }
    if report.files.unsupported > 0 {
        report.gaps.push("unsupported_languages".into());
    }
    if report.files.partial > 0 {
        report.gaps.push("partial_parses".into());
    }
    if unlocated_units > 0 {
        report.gaps.push("unlocated_units".into());
        *report
            .exclusion_reasons
            .entry(ExclusionReason::SourceRangeUnavailable)
            .or_default() += unlocated_units;
    }
    report.coverage_mode = if report.gaps.is_empty() {
        "complete".into()
    } else {
        "partial".into()
    };
    report.safe_to_use = report.available && report.gaps.is_empty();
    IndexCoverage { report, units }
}
