//! What a check decides and the commands to run next.

use super::*;

pub(super) fn decision(
    marker: PrMarker,
    checked_activity: bool,
    new_activity: bool,
    should_dispatch: bool,
) -> PrDecision {
    if marker == PrMarker::ThumbsUp {
        return PrDecision {
            status: PrDecisionStatus::AllGoodMarker,
            should_check_activity: false,
            should_dispatch: false,
            summary: "PR body has thumbs-up marker; broker treats it as all good".into(),
        };
    }
    if !checked_activity {
        return PrDecision {
            status: PrDecisionStatus::NoNewActivity,
            should_check_activity: false,
            should_dispatch: false,
            summary: "activity check skipped".into(),
        };
    }
    if !new_activity {
        return PrDecision {
            status: PrDecisionStatus::NoNewActivity,
            should_check_activity: true,
            should_dispatch: false,
            summary: "no new PR activity since the last broker check".into(),
        };
    }
    if !should_dispatch {
        return PrDecision {
            status: PrDecisionStatus::NewActivityNoAction,
            should_check_activity: true,
            should_dispatch: false,
            summary: "new PR activity detected, but no actionable comments/reviews/check failures were found"
                .into(),
        };
    }
    PrDecision {
        status: PrDecisionStatus::NeedsAgent,
        should_check_activity: true,
        should_dispatch,
        summary: "new PR activity needs Push2prod follow-up".into(),
    }
}

pub(super) fn next_commands(options: &PrCheckOptions, decision: &PrDecision) -> Vec<String> {
    if decision.should_dispatch && !options.dispatch {
        return vec![format!(
            "aethyme broker advanced pr check --target {}{} --dispatch",
            shell_word(&options.target_branch),
            options
                .pr_number
                .map(|number| format!(" --pr {number}"))
                .unwrap_or_default()
        )];
    }
    if decision.status == PrDecisionStatus::NoOpenPr {
        return vec![format!(
            "gh pr list --state open --base {}",
            shell_word(&options.target_branch)
        )];
    }
    Vec::new()
}
