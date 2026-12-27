//! The sentences an overlap is reported with.

use super::*;

/// The one-line heads-up text, when there is anything to say.
pub(super) fn heads_up(check: &PrOverlapCheck) -> Option<String> {
    let first = check
        .overlaps
        .iter()
        .find(|overlap| overlap.conflicting_hunks)
        .or_else(|| check.overlaps.first())?;
    Some(format!(
        "Heads-up: open PR #{} {} {} ({}){}",
        first.pr,
        if first.conflicting_hunks {
            "changes the same lines in"
        } else {
            "touches"
        },
        first.files.first().map(String::as_str).unwrap_or_default(),
        first.url,
        match check.overlaps.len() {
            1 => String::new(),
            more => format!(
                "; {} more open PR(s) overlap -- see broker status",
                more - 1
            ),
        }
    ))
}

pub(super) fn overlap_advice(session_id: i64, check: &PrOverlapCheck) -> Option<StatusAdvice> {
    if check.overlaps.is_empty() {
        return None;
    }
    let conflicting = check
        .overlaps
        .iter()
        .filter(|overlap| overlap.conflicting_hunks)
        .collect::<Vec<_>>();
    let severity = if conflicting.is_empty() {
        StatusAdviceSeverity::Info
    } else {
        StatusAdviceSeverity::Warning
    };
    let named = |overlaps: &[&PrOverlap]| {
        overlaps
            .iter()
            .take(3)
            .map(|overlap| format!("#{}", overlap.pr))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let all = check.overlaps.iter().collect::<Vec<_>>();
    let summary = if conflicting.is_empty() {
        format!(
            "session {session_id} touches files that open PR(s) {} also change, on different lines",
            named(&all)
        )
    } else {
        format!(
            "session {session_id} changes the same lines as open PR(s) {}; expect a conflict \
             when one of them merges",
            named(&conflicting)
        )
    };
    let commands = check
        .overlaps
        .iter()
        .take(3)
        .map(|overlap| {
            if overlap.conflicting_hunks {
                format!(
                    "rebase after #{} merges, or coordinate with #{}",
                    overlap.pr, overlap.pr
                )
            } else {
                format!("coordinate with #{} if the changes interact", overlap.pr)
            }
        })
        .collect();
    Some(StatusAdvice {
        id: "session.pr-overlap",
        severity,
        reason: "the session's change overlaps an open pull request",
        summary,
        session_id: Some(session_id),
        queue_entry_id: None,
        evidence: check
            .overlaps
            .iter()
            .take(3)
            .map(|overlap| {
                format!(
                    "#{} {}: {}",
                    overlap.pr,
                    overlap.url,
                    overlap
                        .files
                        .iter()
                        .take(5)
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            })
            .collect(),
        commands,
    })
}
