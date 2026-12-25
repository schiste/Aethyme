//! The status lines of open claims.

use super::*;

/// `3h05m ago`-style age for status lines; claims live for hours, so the
/// seconds a submit label carries would only be noise.
pub(crate) fn age_label(ms: i64) -> String {
    let minutes = ms.max(0) / 60_000;
    match minutes {
        0 => "under a minute".to_string(),
        1..=59 => format!("{minutes}m"),
        _ => format!("{}h{:02}m", minutes / 60, minutes % 60),
    }
}

/// One status line per open claim: who drives what, and whether they still
/// are. Informational -- the claim itself is the coordination.
pub(crate) fn ownership_claim_advice(
    claims: &[OwnershipClaimView],
    now_ms: i64,
) -> Vec<StatusAdvice> {
    claims
        .iter()
        .map(|view| {
            let holder = describe_holder(view);
            let quiet = age_label(now_ms.saturating_sub(view.last_active_at));
            let mut evidence = vec![format!("purpose: {}", view.claim.purpose)];
            if let Some(reason) = view.last_operation_reason.as_deref() {
                let at = view.last_operation_at.unwrap_or(view.last_active_at);
                evidence.push(format!(
                    "last coordinated operation {} ago: {reason}",
                    age_label(now_ms.saturating_sub(at))
                ));
            }
            if let Some(previous) = view.claim.taken_over_from {
                evidence.push(format!("taken over from session {previous}"));
            }
            StatusAdvice {
                id: "ownership.claimed",
                severity: StatusAdviceSeverity::Info,
                reason: "a session declared it is driving this operation",
                summary: if view.working {
                    format!(
                        "\"{}\" is being driven by {holder} (working, last active {quiet} ago); \
                         coordinate with it before acting on the same operation",
                        view.claim.name
                    )
                } else {
                    format!(
                        "\"{}\" is held by {holder}, {} and quiet for {quiet}; a claim from \
                         another session takes it over",
                        view.claim.name,
                        view.holder_status.as_str()
                    )
                },
                session_id: Some(view.claim.session_id),
                queue_entry_id: None,
                evidence,
                commands: vec![if view.working {
                    format!(
                        "aethyme broker advanced note send --session <id> --to-session {} \
                         --message \"…\"",
                        view.claim.session_id
                    )
                } else {
                    format!(
                        "aethyme broker advanced ownership claim {} --session <id> --reason \"…\"",
                        shell_word(&view.claim.name)
                    )
                }],
            }
        })
        .collect()
}

/// `session 12 [Codex <x@y>] (release-cut)`, as much as is known.
pub(crate) fn describe_holder(view: &OwnershipClaimView) -> String {
    let mut text = format!("session {}", view.claim.session_id);
    if let Some(agent) = view.holder_agent.as_deref() {
        text.push_str(&format!(" [{agent}]"));
    }
    if let Some(short) = view.holder_short_name.as_deref() {
        text.push_str(&format!(" ({short})"));
    }
    text
}

pub(super) fn shell_word(value: &str) -> String {
    if value
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "-_./:".contains(c))
    {
        value.to_string()
    } else {
        format!("'{}'", value.replace('\'', "'\\''"))
    }
}
