//! Wording about integration and what was removed.

use super::*;

/// Size a tree, abandoning the walk when `deadline` passes.
///
/// `None` means the budget ran out. A partial sum is deliberately not
/// returned: written to the size records it would be a wrong number that
/// outlives the walk that produced it, and there is no way to tell it apart
/// from a real one afterwards. A routine check that cannot finish a
/// measurement learns nothing, which is the honest outcome.
pub(crate) fn plural_word(
    count: usize,
    singular: &'static str,
    plural: &'static str,
) -> &'static str {
    if count == 1 { singular } else { plural }
}

/// The summary's integration clause. It names the baseline it counts
/// against, and when the local checkout sits somewhere else -- typically a
/// fast-forward not yet pushed -- it says where, so the clause cannot be read
/// as contradicting the integration head it reports (#374).
pub(in super::super) fn integration_summary_phrase(integration: &SummaryIntegration) -> String {
    let branch = &integration.branch;
    let label = baseline_label(&integration.baseline_ref);
    let mut phrase = match integration.relation {
        StatusIntegrationRelation::NotChecked => {
            format!("{branch} relation to {label} not checked")
        }
        StatusIntegrationRelation::CurrentWithMain => format!("{branch} current with {label}"),
        StatusIntegrationRelation::AheadOfMain => format!(
            "{branch} ahead of {label} by {} {}",
            integration.ahead_baseline_commits,
            plural_word(
                integration.ahead_baseline_commits as usize,
                "commit",
                "commits"
            )
        ),
        StatusIntegrationRelation::DivergedFromMain => format!("{branch} diverged from {label}"),
    };
    if integration.relation != StatusIntegrationRelation::NotChecked
        && integration.baseline_ref != "HEAD"
        && integration.main_head != integration.baseline_head
    {
        let local = if integration.main_head == integration.head {
            "local checkout matches integration".to_string()
        } else if integration.main_is_ancestor {
            format!(
                "local checkout {} {} behind integration",
                integration.ahead_main_commits,
                plural_word(integration.ahead_main_commits as usize, "commit", "commits")
            )
        } else {
            "local checkout diverged from integration".to_string()
        };
        phrase.push_str(&format!(" ({local})"));
    }
    phrase
}

/// The `status` row for a configuration that still carries a promoting
/// setting. Local promotion was removed; the setting is ignored and the
/// repository verifies only, so the operator should delete it.
pub(in super::super) fn promotion_removed_advice(setting: &str) -> StatusAdvice {
    StatusAdvice {
        id: "promote.mode-removed",
        severity: StatusAdviceSeverity::Warning,
        reason: "local promotion was removed; the promoting setting is ignored",
        summary: format!(
            "[promote] {setting} is ignored: local promotion was removed, so submit verifies \
             and the work lands through the session's pull request. Delete the setting from \
             .aethyme/config.toml"
        ),
        session_id: None,
        queue_entry_id: None,
        evidence: vec![format!(".aethyme/config.toml [promote] {setting}")],
        commands: Vec::new(),
    }
}

/// The `status` row for a configuration that still carries
/// `[publication] allow_break_glass`. It authorized the deleted
/// `ship execute --break-glass`; the key is ignored, so the operator should
/// delete it.
pub(in super::super) fn break_glass_removed_advice(setting: &str) -> StatusAdvice {
    StatusAdvice {
        id: "config.allow-break-glass-removed",
        severity: StatusAdviceSeverity::Warning,
        reason: "break-glass publication was removed; the setting is ignored",
        summary: format!(
            "[publication] {setting} is ignored: break-glass publication was removed with the \
             ship commands, so work lands only through the session's pull request. Delete the \
             setting from .aethyme/config.toml"
        ),
        session_id: None,
        queue_entry_id: None,
        evidence: vec![format!(".aethyme/config.toml [publication] {setting}")],
        commands: Vec::new(),
    }
}
