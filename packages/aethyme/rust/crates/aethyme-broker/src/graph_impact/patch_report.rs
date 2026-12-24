//! The impact report of a patch at a revision.

use super::*;

/// [`revision_bound_impact_report`] plus, when `patch` is given, the
/// `changed_symbols` projection of its base-side line ranges.
#[allow(clippy::too_many_arguments)]
pub fn revision_bound_impact_report_for_patch(
    repo_root: &Path,
    requested_revision: &str,
    resolved_revision: &str,
    changed_files: &[String],
    patch: Option<&ParsedPatch>,
    mode: GraphImpactMode,
    budget: usize,
    provider: &dyn GraphImpactProvider,
) -> Result<GraphImpactReport, GraphImpactContractError> {
    if !(1..=GRAPH_IMPACT_MAX_BUDGET).contains(&budget) {
        return Err(GraphImpactContractError::InvalidBudget);
    }

    let mut canonical_files = BTreeSet::new();
    for path in changed_files {
        if !is_safe_repo_relative(path) {
            return Err(GraphImpactContractError::UnsafePath { path: path.clone() });
        }
        canonical_files.insert(path.clone());
    }
    let changed_files = canonical_files.into_iter().collect::<Vec<_>>();
    let diff_digest = diff_digest(&changed_files);
    let max_nodes = budget.min(GRAPH_IMPACT_MAX_NODES);
    let max_results = budget.min(GRAPH_IMPACT_RESULT_LIMIT);

    let coverage = read_coverage(repo_root).unwrap_or_else(|error| {
        GraphCoverage::unavailable_with_gap(
            env!("CARGO_PKG_VERSION"),
            format!("coverage_artifact_invalid:{error}"),
        )
    });
    let coverage_available = coverage.available;
    let mut explanations = vec![format!(
        "evaluated requested revision {requested_revision:?} as resolved revision {resolved_revision}"
    )];

    let mut graph_revision = None;
    let mut graph_metadata_explanation = None;
    let store_path = repo_root.join(".aethyme/graph_store.redb");
    if store_path.is_file() {
        match GraphStore::open_read_only(repo_root) {
            Ok(store) => match store.repo_metadata() {
                Ok(metadata) => {
                    graph_revision = metadata.and_then(|metadata| metadata.commit_hash);
                }
                Err(error) => {
                    graph_metadata_explanation = Some(format!(
                        "graph repository metadata could not be read: {error}"
                    ));
                }
            },
            Err(error) => {
                graph_metadata_explanation = Some(format!(
                    "graph repository metadata could not be opened: {error}"
                ));
            }
        }
    }
    if graph_revision.is_none() {
        graph_revision = coverage.indexed_revision.clone();
    }

    let lookup = provider
        .lookup(&GraphImpactQuery {
            repo_root,
            changed_files: &changed_files,
            mode,
            max_results,
            max_depth: GRAPH_IMPACT_MAX_DEPTH,
            max_nodes,
        })
        .bounded(max_results);

    let coverage_missing_edge_kinds = missing_edge_kinds(&coverage, mode);
    let graph_revision_matches = graph_revision.as_deref() == Some(resolved_revision)
        && coverage.source_revision.as_deref() == Some(resolved_revision)
        && coverage.indexed_revision.as_deref() == Some(resolved_revision);
    let provider_ready = lookup.status == GraphImpactStatus::Ready;
    let mut status = match lookup.status {
        GraphImpactStatus::GraphStale => GraphImpactContractStatus::Stale,
        GraphImpactStatus::GraphMissing | GraphImpactStatus::ProviderError => {
            GraphImpactContractStatus::Unavailable
        }
        GraphImpactStatus::Ready if !coverage_available => GraphImpactContractStatus::Unavailable,
        GraphImpactStatus::Ready if !graph_revision_matches => GraphImpactContractStatus::Stale,
        GraphImpactStatus::Ready
            if lookup.truncated
                || !coverage.safe_to_use
                || !coverage_missing_edge_kinds.is_empty() =>
        {
            GraphImpactContractStatus::Partial
        }
        GraphImpactStatus::Ready => GraphImpactContractStatus::Complete,
    };

    if let Some(explanation) = graph_metadata_explanation {
        explanations.push(explanation);
        if provider_ready {
            status = GraphImpactContractStatus::Unavailable;
        }
    }
    explanations.push(format!(
        "provider {} returned {}: {}",
        provider.name(),
        lookup.status.as_str(),
        lookup.explanation
    ));
    if !coverage.available {
        explanations.push(
            "coverage is unavailable; an empty impact result is not evidence of zero impact".into(),
        );
    }
    if !coverage.gaps.is_empty() {
        explanations.push(format!("coverage gaps: {}", coverage.gaps.join(", ")));
    }
    if !coverage_missing_edge_kinds.is_empty() {
        explanations.push(format!(
            "required relationship edge kinds are absent from coverage: {}",
            coverage_missing_edge_kinds.join(", ")
        ));
    }
    if !graph_revision_matches {
        explanations.push(format!(
            "graph and coverage are not both bound to resolved revision {resolved_revision}; impact paths are withheld"
        ));
    }
    if lookup.truncated {
        explanations.push(format!(
            "impact traversal reached a configured limit (budget {budget}, nodes {max_nodes}, results {max_results})"
        ));
    }

    let expose_impact = status == GraphImpactContractStatus::Complete
        || (status == GraphImpactContractStatus::Partial
            && provider_ready
            && graph_revision_matches
            && coverage_available);
    let impact = if expose_impact {
        impact_set(&lookup, &changed_files, mode)
    } else {
        GraphImpactSet::default()
    };
    let truncated = lookup.truncated || !coverage.gaps.is_empty();
    let coverage_projection = GraphImpactCoverage {
        mode: coverage.coverage_mode.clone(),
        languages: coverage.by_language.keys().cloned().collect(),
        parsed_files: coverage.files.parsed,
        excluded_files: coverage.files.excluded,
        unsupported_files: coverage.files.unsupported,
        missing_edge_kinds: coverage_missing_edge_kinds.clone(),
        truncated,
    };
    let risk_hints = risk_hints(&changed_files, &impact);
    let confidence = match status {
        GraphImpactContractStatus::Complete => GraphImpactConfidence::High,
        GraphImpactContractStatus::Partial
            if lookup.truncated
                || !coverage.gaps.is_empty()
                || !coverage_missing_edge_kinds.is_empty() =>
        {
            GraphImpactConfidence::Low
        }
        GraphImpactContractStatus::Partial => GraphImpactConfidence::Medium,
        GraphImpactContractStatus::Unavailable | GraphImpactContractStatus::Stale => {
            GraphImpactConfidence::Unknown
        }
    };
    match status {
        GraphImpactContractStatus::Complete => explanations.push(
            "the result is revision-bound, covered, and untruncated; empty impact is a complete empty result".into(),
        ),
        GraphImpactContractStatus::Partial => explanations.push(
            "the result is advisory only because coverage gaps or bounded traversal prevent a complete answer".into(),
        ),
        GraphImpactContractStatus::Unavailable => explanations.push(
            "the graph cannot answer this request; consumers must retain the conservative full verification path".into(),
        ),
        GraphImpactContractStatus::Stale => explanations.push(
            "the graph does not match the requested revision; consumers must retain the conservative full verification path".into(),
        ),
    }

    let repository = GraphImpactRepository {
        root: repo_root
            .canonicalize()
            .unwrap_or_else(|_| repo_root.to_path_buf())
            .display()
            .to_string(),
        revision: resolved_revision.to_string(),
    };
    let request = GraphImpactRequestSummary {
        changed_files: changed_files.len(),
        diff_digest,
        mode,
    };
    let limits = GraphImpactLimits {
        budget,
        max_nodes,
        max_depth: GRAPH_IMPACT_MAX_DEPTH,
        max_results,
        truncated,
    };
    let mut request_value = serde_json::json!({
        "schema_version": GRAPH_IMPACT_CONTRACT_SCHEMA_VERSION,
        "revision": resolved_revision,
        "changed_files": changed_files,
        "diff_digest": request.diff_digest,
        "mode": mode.as_str(),
        "limits": limits,
    });
    if let Some(patch) = patch {
        // Only patch requests carry ranges, so path-only digests are unchanged.
        request_value["patch_ranges"] = serde_json::json!(
            patch
                .files
                .iter()
                .map(|file| (
                    &file.path,
                    &file.base_path,
                    file.whole_file,
                    &file.old_ranges
                ))
                .map(|(path, base, whole, ranges)| serde_json::json!({
                    "path": path,
                    "base_path": base,
                    "whole_file": whole,
                    "old_ranges": ranges.iter().map(|r| [r.start, r.end]).collect::<Vec<_>>(),
                }))
                .collect::<Vec<_>>()
        );
    }
    let request_digest = digest_json(&request_value);
    let provenance = GraphImpactProvenance {
        graph_revision,
        engine_version: coverage.engine_version.clone(),
        request_digest,
        result_digest: String::new(),
    };
    let symbols = symbols_report::changed_symbols(
        repo_root,
        resolved_revision,
        &coverage,
        patch,
        max_results,
    );
    let mut report = GraphImpactReport {
        schema_version: GRAPH_IMPACT_CONTRACT_SCHEMA_VERSION,
        repository,
        request,
        status,
        confidence,
        coverage: coverage_projection,
        impact,
        risk_hints,
        limits,
        provenance,
        explanations,
        changed_symbols: symbols.symbols,
        changed_symbols_status: symbols.status,
        changed_symbols_truncated: symbols.truncated,
        changed_symbols_explanation: symbols.explanation,
        unmapped_hunks: symbols.unmapped_hunks,
    };
    let mut result_value = serde_json::json!({
        "schema_version": report.schema_version,
        "revision": report.repository.revision,
        "request_digest": report.provenance.request_digest,
        "status": report.status,
        "confidence": report.confidence,
        "coverage": report.coverage,
        "impact": report.impact,
        "risk_hints": report.risk_hints,
        "limits": report.limits,
        "explanations": report.explanations,
    });
    if patch.is_some() {
        result_value["changed_symbols"] = serde_json::json!(report.changed_symbols);
        result_value["changed_symbols_status"] = serde_json::json!(report.changed_symbols_status);
        result_value["changed_symbols_truncated"] =
            serde_json::json!(report.changed_symbols_truncated);
        result_value["unmapped_hunks"] = serde_json::json!(report.unmapped_hunks);
    }
    report.provenance.result_digest = digest_json(&result_value);
    Ok(report)
}
