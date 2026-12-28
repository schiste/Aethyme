//! The summary line and the first advice rows.

use super::*;

/// What the summary and the first advice rows are drawn from.
pub(super) struct Headline<'a> {
    pub(super) agents: &'a [AgentView],
    pub(super) checkouts: Option<&'a std::collections::BTreeMap<i64, CheckoutInspection>>,
    pub(super) overlap_count: usize,
    pub(super) overlap_pairs: &'a [crate::OverlapPair],
    pub(super) promoted_conflicts: &'a [PromotedConflict],
    pub(super) integration_branch: &'a str,
    pub(super) integration_head: &'a str,
    pub(super) refs: &'a RefFacts,
    pub(super) main_is_ancestor: bool,
    pub(super) ahead_main_commits: u64,
}

pub(super) fn summarize(headline: &Headline<'_>) -> StatusSummary {
    let refs = headline.refs;
    status_summary(
        headline.agents,
        headline.overlap_count,
        OverlapPairCounts {
            pairs: headline.overlap_pairs.len(),
            conflicting: headline
                .overlap_pairs
                .iter()
                .filter(|pair| pair.severity == crate::OverlapSeverity::High)
                .count(),
        },
        headline.promoted_conflicts.len(),
        headline.checkouts.map_or(0, dirty_session_count),
        &SummaryIntegration {
            branch: headline.integration_branch.to_string(),
            head: headline.integration_head.to_string(),
            baseline_ref: refs.baseline_ref.clone(),
            baseline_head: refs.baseline_head.clone(),
            relation: refs.integration_relation,
            ahead_baseline_commits: refs.integration_ahead_main_commits,
            main_head: refs.main_head.clone(),
            main_is_ancestor: headline.main_is_ancestor,
            ahead_main_commits: headline.ahead_main_commits,
        },
    )
}

pub(super) fn opening_advice(
    broker: &Broker,
    headline: &Headline<'_>,
    latest_live_queue: &[MergeQueueEntry],
    promote_config: &PromoteConfig,
    promote_config_warning: Option<String>,
    collaboration_fence: Option<&crate::CollaborationFence>,
) -> Vec<StatusAdvice> {
    let mut advice = broker.status_advice(
        headline.agents,
        headline.promoted_conflicts,
        latest_live_queue,
        (headline.integration_branch, headline.integration_head),
        (
            promote_config.ignored_promotion_setting.clone(),
            promote_config_warning,
            promote_config.ignored_break_glass_setting.clone(),
        ),
        headline.checkouts,
    );
    if collaboration_fence.is_some_and(|fence| fence.state == "pending") {
        advice.push(StatusAdvice {
            id: "collaboration.fence-pending",
            severity: StatusAdviceSeverity::Warning,
            reason: "collaboration_fence_pending",
            summary: format!(
                "the committed config requires collaboration capture, but broker.db's \
                     floor is not yet raised to schema {}: binaries older than that can still \
                     open this repository and submit uncaptured work",
                crate::COLLABORATION_FENCE_SCHEMA
            ),
            session_id: None,
            queue_entry_id: None,
            evidence: Vec::new(),
            commands: vec!["aethyme broker status".into()],
        });
    }
    advice
}
