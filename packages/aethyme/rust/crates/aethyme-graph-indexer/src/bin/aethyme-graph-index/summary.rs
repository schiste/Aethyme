//! Printing the summary of an indexing run.

use super::*;

pub(crate) fn emit_text_summary(summary: &IndexRepoSummary, elapsed: &std::time::Duration) {
    println!(
        "aethyme-graph-index: indexed {} files ({} skipped) in {:.2}s",
        summary.total_files,
        summary.total_skipped,
        elapsed.as_secs_f64(),
    );
    println!(
        "  wrote {} fragments, {} index shards",
        summary.fragments_written.len(),
        summary.shards_written.len(),
    );
    println!(
        "  graph: {} nodes, {} edges; source read: {} bytes; fragments written: {} bytes",
        summary.total_nodes,
        summary.total_edges,
        summary.observability.source_bytes_read,
        summary.observability.fragment_bytes_written,
    );
    println!(
        "  coverage: {} files, {} units; safe to use: {}",
        summary.coverage.report.files.discovered,
        summary.coverage.report.unit_count,
        summary.coverage.report.safe_to_use,
    );
    for gap in &summary.coverage.report.gaps {
        println!("    coverage gap: {gap}");
    }
    if !summary.counts_by_kind.is_empty() {
        println!("  nodes by kind:");
        // BTreeMap iteration is sorted by kind; canonical-order
        // output matches the rest of the crate's determinism
        // discipline.
        for (kind, count) in &summary.counts_by_kind {
            println!("    {} = {}", kind.name(), count);
        }
    }
}

pub(crate) fn emit_json_summary(
    summary: &IndexRepoSummary,
    elapsed_ms: u64,
    index_elapsed_ms: u64,
    link: Option<&LinkSummary>,
) {
    // Keep the legacy summary fields explicitly controlled, while using the
    // storage crate's serde representation for the revision-bound contract.
    print!("{{");
    print!("\"total_files\":{},", summary.total_files);
    print!("\"total_skipped\":{},", summary.total_skipped);
    print!("\"fragments_written\":{},", summary.fragments_written.len());
    print!("\"shards_written\":{},", summary.shards_written.len());
    print!("\"elapsed_ms\":{},", elapsed_ms);
    print!("\"index_elapsed_ms\":{},", index_elapsed_ms);
    print!("\"total_nodes\":{},", summary.total_nodes);
    print!("\"total_edges\":{},", summary.total_edges);
    print!("\"observability\":{{");
    print!(
        "\"source_discovery_elapsed_us\":{},",
        summary.observability.source_discovery_elapsed_us
    );
    print!(
        "\"source_indexing_elapsed_us\":{},",
        summary.observability.source_indexing_elapsed_us
    );
    print!(
        "\"fragment_serialization_elapsed_us\":{},",
        summary.observability.fragment_serialization_elapsed_us
    );
    print!(
        "\"source_bytes_read\":{},",
        summary.observability.source_bytes_read
    );
    print!(
        "\"fragment_bytes_written\":{}",
        summary.observability.fragment_bytes_written
    );
    print!("}},");
    print!("\"counts_by_kind\":{{");
    for (i, (kind, count)) in summary.counts_by_kind.iter().enumerate() {
        if i > 0 {
            print!(",");
        }
        print!("\"{}\":{}", kind.name(), count);
    }
    print!("}}");
    print!(
        ",\"coverage\":{}",
        serde_json::to_string(&summary.coverage.report).expect("coverage is serializable")
    );
    if let Some(link) = link {
        print!(",\"link\":{{");
        print!("\"fragments_visited\":{},", link.fragments_visited);
        print!("\"fragments_rewritten\":{},", link.fragments_rewritten);
        print!("\"placeholders_seen\":{},", link.placeholders_seen);
        print!("\"placeholders_resolved\":{},", link.placeholders_resolved);
        print!("\"edges_rewritten\":{},", link.edges_rewritten);
        print!("\"orphans_removed\":{},", link.orphans_removed);
        print!("\"source_model_ms\":{}", link.source_model_ms);
        print!("}}");
    }
    print!("}}");
    println!();
}
