//! Adding the summary to a status report.

use super::*;

pub(super) fn attach_summary(summary: &RefBacklogSummary) {
    let counters = |rule: &RuleSummary| {
        serde_json::json!({
            "examined": rule.examined,
            "removed": rule.removed,
            "kept_by_reason": rule.kept_by_reason,
            "skipped": rule.skipped,
        })
    };
    crate::phase_telemetry::attach(
        "ref_backlog",
        serde_json::json!({
            "remote_tracking": counters(&summary.remote_tracking),
            "pack_tmp": counters(&summary.pack_tmp),
            "index_tmp": counters(&summary.index_tmp),
            "aethyme_refs": {
                "counts": counters(&summary.aethyme_refs.rule),
                "examined_by_kind": summary.aethyme_refs.examined_by_kind,
                "removed_by_kind": summary.aethyme_refs.removed_by_kind,
                "batches": summary.aethyme_refs.batches,
                "pack_refs": summary.aethyme_refs.pack_refs,
                "migrating": summary.aethyme_refs.migrating,
                "cursor": summary.aethyme_refs.cursor,
            },
        }),
    );
}
