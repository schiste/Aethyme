//! Head-side digests of the symbols a plan found.

use super::inputs::PlanInputs;
use super::plan::{SkipReason, Skipped};

/// Replace each candidate's base digest with its head digest, or skip it
/// when its file or lines are gone at head.
pub(super) fn locate_at_head(repo: &crate::GitRepo, head: &str, inputs: &mut PlanInputs) {
    let _span = crate::phase_telemetry::span("proof_locate_head");
    let mut located = Vec::new();
    for mut candidate in std::mem::take(&mut inputs.candidates) {
        let digest = repo
            .file_at_commit(head, &candidate.path)
            .ok()
            .flatten()
            .and_then(|content| {
                aethyme_graph_indexer::unit_digest::line_range_digest(
                    &content,
                    candidate.start_line,
                    candidate.end_line,
                )
            });
        match digest {
            Some(digest) => {
                candidate.content_digest = digest;
                located.push(candidate);
            }
            None => inputs.skipped.push(Skipped {
                reason: SkipReason::RemovedAtHead,
                candidate: Some(candidate),
                detail: None,
            }),
        }
    }
    inputs.candidates = located;
}
