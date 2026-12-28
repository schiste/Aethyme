//! Which refs the document speaks about, and the last artifact sweep.

use super::*;

pub(super) fn print_refs(status: &crate::StatusView) {
    out!(
        "Integration: {} @ {}",
        status.integration_branch,
        &status.integration_head[..12.min(status.integration_head.len())]
    );
    // Name the ref the lead is counted against. Calling the
    // checkout "main" reported a 382-commit lead over an
    // eleven-day-old feature branch that happened to be checked
    // out, and an agent refused to publish on that number.
    out!(
        "Baseline:    {} @ {}",
        status.publication_baseline_ref,
        short_commit(&status.publication_baseline_head)
    );
    if status.main_head != status.publication_baseline_head {
        out!("Checkout:    {}", short_commit(&status.main_head));
    }
    if let (Some(upstream_ref), Some(upstream_head)) = (&status.upstream_ref, &status.upstream_head)
    {
        out!(
            "Upstream:    {} @ {} ({})",
            upstream_ref,
            short_commit(upstream_head),
            upstream_relation(
                status.main_ahead_upstream_commits,
                status.main_behind_upstream_commits,
            )
        );
    }
    out!("Summary: {}", status.summary.message);
}

pub(super) fn print_artifact_sweep(status: &crate::StatusView) {
    if let Some(sweep) = &status.cleanup_retention.last_artifact_sweep {
        let completeness = if sweep.complete {
            "complete"
        } else {
            "incomplete"
        };
        out!(
            "Artifact cache sweep: {} at {} ({completeness}), {} directories, {} entries, {} logical file bytes observed during traversal for later-unlinked entries",
            sweep.scope,
            sweep.at_ms,
            sweep.directories_reclaimed,
            sweep.entries_reclaimed,
            human_bytes(sweep.observed_logical_file_bytes),
        );
        if !sweep.bytes_accounting_complete {
            out!("  artifact-sweep byte accounting is incomplete");
        }
        if sweep.blockers.total > 0 {
            let by_reason = sweep
                .blockers
                .by_reason
                .iter()
                .map(|(reason, count)| format!("{reason}={count}"))
                .collect::<Vec<_>>()
                .join(", ");
            out!(
                "  artifact-sweep blockers: {} ({by_reason}); {} examples omitted",
                sweep.blockers.total,
                sweep.blockers.omitted_examples
            );
            for example in sweep.blockers.examples.iter().take(3) {
                out!(
                    "    {}{}",
                    example.reason,
                    example
                        .path
                        .as_deref()
                        .map(|path| format!(": {path}"))
                        .unwrap_or_default()
                );
            }
        }
    } else if let Some(error) = &status.cleanup_retention.last_artifact_sweep_error {
        out!("Artifact cache sweep report unavailable: {error}");
    }
}
