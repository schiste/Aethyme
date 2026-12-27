//! The advice status shows.

use super::*;

/// `cleanup.merged-session-branches`: local branches of cleaned sessions
/// remain. Reads the last slice's summary only.
pub(crate) fn status_advice(store: &crate::BrokerStore) -> Option<crate::StatusAdvice> {
    let summary = store
        .meta_get(SUMMARY_KEY)
        .ok()
        .flatten()
        .and_then(|text| serde_json::from_str::<MergedBranchSummary>(&text).ok())?;
    if summary.cleaned_session_branches == 0 {
        return None;
    }
    let kept = summary
        .kept_by_reason
        .iter()
        .map(|(reason, count)| format!("{reason} {count}"))
        .collect::<Vec<_>>()
        .join(", ");
    let mut evidence = vec![
        format!(
            "local branches of cleaned sessions: {}",
            summary.cleaned_session_branches
        ),
        format!(
            "deleted by the last slice (at {}): {}; in all: {}",
            summary.at, summary.deleted, summary.deleted_total
        ),
    ];
    if !kept.is_empty() {
        evidence.push(format!("kept by the last slice: {kept}"));
    }
    if let Some(why) = &summary.skipped {
        evidence.push(format!("last slice skipped: {why}"));
    }
    Some(crate::StatusAdvice {
        id: ADVICE_ID,
        severity: crate::StatusAdviceSeverity::Notice,
        reason: "local branches of cleaned sessions slow every Git command that lists refs; merged ones are deleted a bounded slice at a time by the background worker",
        summary: format!(
            "{} local branch(es) of cleaned sessions remain; the background worker deletes the merged ones ({} so far)",
            summary.cleaned_session_branches, summary.deleted_total
        ),
        session_id: None,
        queue_entry_id: None,
        evidence,
        commands: vec![
            "set [cleanup] delete_merged_session_branches = false in .aethyme/config.toml to stop it".into(),
        ],
    })
}
