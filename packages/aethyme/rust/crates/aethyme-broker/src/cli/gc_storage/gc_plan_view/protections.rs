//! What the plan keeps and why.

use super::*;

/// Blocker summaries, then each blocker.
pub(super) fn render_protections(plan: &crate::GcPlan, detail: bool) {
    if !plan.blocker_summary.is_empty() {
        out!("  protections by kind:");
        for summary in &plan.blocker_summary {
            let age = summary
                .oldest_age_days
                .map(|days| {
                    let member = summary
                        .oldest_id
                        .map(|id| format!(", oldest member {id}"))
                        .unwrap_or_default();
                    let policy = summary
                        .age_policy_days
                        .map(|policy| format!(", policy {policy}d"))
                        .unwrap_or_default();
                    format!(
                        ", oldest {days}d{member}{policy}{}",
                        if summary.age_exceeded {
                            ", age exceeded"
                        } else {
                            ""
                        }
                    )
                })
                .unwrap_or_default();
            out!(
                "    {}: {} {}, {} retained{}",
                summary.kind,
                summary.count,
                crate::broker::plural_word(summary.count, "blocker", "blockers"),
                human_bytes(summary.retained_bytes),
                age,
            );
        }
    }
    if !plan.worktree_blocker_summary.is_empty() {
        out!("  blocked retained bytes by kind:");
        for summary in &plan.worktree_blocker_summary {
            out!(
                "    {}: {} {}, {} retained",
                summary.kind,
                summary.count,
                crate::broker::plural_word(summary.count, "blocker", "blockers"),
                human_bytes(summary.retained_bytes),
            );
        }
    }
    render_capped(&plan.blockers, GC_LIST_CAP, detail, |blocker| {
        out!(
            "  protected: {}{} — {}",
            blocker.kind,
            blocker.id.map(|id| format!(" {id}")).unwrap_or_default(),
            blocker.reason
        );
    });
}
