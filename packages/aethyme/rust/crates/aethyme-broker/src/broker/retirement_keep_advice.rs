//! Advice on checkouts retirement kept or could not reach.

use super::*;

/// The retirement lane retiring nothing for several runs in a row while
/// closed checkouts wait: a lane that examines and retires none says so.
/// The closed checkouts the retirement lane keeps on purpose and no longer
/// judges every run (remembered with the keep back-off), by reason, so the
/// owner sees what is stuck and why.
pub(super) fn push_retirement_keeps_advice(
    view: &mut StatusView,
    keeps: &std::collections::BTreeMap<i64, retire::RetireKeep>,
) {
    if keeps.is_empty() {
        return;
    }
    let mut by_reason: std::collections::BTreeMap<&str, Vec<(i64, Option<&str>)>> =
        std::collections::BTreeMap::new();
    for (session_id, keep) in keeps {
        by_reason
            .entry(keep.reason.as_str())
            .or_default()
            .push((*session_id, keep.detail.as_deref()));
    }
    let evidence = by_reason
        .iter()
        .map(|(reason, sessions)| {
            let ids = sessions
                .iter()
                .take(8)
                .map(|(id, _)| id.to_string())
                .collect::<Vec<_>>()
                .join(", ");
            let detail = sessions
                .iter()
                .find_map(|(_, detail)| *detail)
                .map(|detail| format!(" (e.g. {detail})"))
                .unwrap_or_default();
            format!(
                "{reason}: {} checkout(s), sessions {ids}{}{detail}",
                sessions.len(),
                if sessions.len() > 8 { ", ..." } else { "" }
            )
        })
        .collect();
    view.advice.push(StatusAdvice {
        id: "cleanup.retirement-kept",
        severity: StatusAdviceSeverity::Notice,
        reason: "closed checkouts the retirement lane keeps on purpose are judged again only after a back-off (1 h, 6 h, then 24 h) or once the checkout changes; each reason says what would let it retire",
        summary: format!(
            "{} closed checkout(s) kept by the retirement lane",
            keeps.len()
        ),
        session_id: None,
        queue_entry_id: None,
        evidence,
        commands: Vec::new(),
    });
}

/// Closed checkouts wait because the only retirement passes that ran were
/// sandboxed (a worker inherits the sandbox of the agent command that spawned
/// it) and cannot write the snapshot every removal needs. The scheduled GC
/// sweep service runs outside any agent sandbox.
pub(super) fn push_retirement_sandboxed_advice(
    view: &mut StatusView,
    sandboxed_at_ms: Option<i64>,
    last_unsandboxed_lap_ms: Option<i64>,
    now_ms: i64,
    sweep_service_recent: bool,
) {
    let Some(at_ms) = sandboxed_at_ms else {
        return;
    };
    let Some(severity) =
        sandboxed_advice_severity(last_unsandboxed_lap_ms, now_ms, sweep_service_recent)
    else {
        return;
    };
    view.advice.push(StatusAdvice {
        id: "cleanup.retirement-sandboxed",
        severity,
        reason: "checkout retirement and parking need a snapshot, which writes into the repository's Git directory; a worker started from a sandboxed agent command inherits that sandbox and cannot, so it stood down (reason sandboxed_context) and nothing is removed until a pass outside any sandbox runs: the scheduled GC sweep service, or `aethyme broker gc sweep` from a terminal",
        summary: "checkout retirement stood down: the process that ran it is sandboxed".into(),
        session_id: None,
        queue_entry_id: None,
        evidence: vec![format!("last sandboxed stand-down at {at_ms} ms since the epoch")],
        commands: vec![
            "aethyme broker gc service plan".into(),
            "aethyme broker gc service status --json".into(),
        ],
    });
}

/// How loudly a sandboxed stand-down is advised. Nothing while the GC sweep
/// service is installed and finished a pass recently (it is doing the work
/// the sandboxed passes leave); a warning only when no unsandboxed lap has
/// run for over a day; otherwise information, since sandboxed passes are
/// routine under an agent sandbox.
pub(super) fn sandboxed_advice_severity(
    last_unsandboxed_lap_ms: Option<i64>,
    now_ms: i64,
    sweep_service_recent: bool,
) -> Option<StatusAdviceSeverity> {
    const STALE_AFTER_MS: i64 = 24 * 3_600_000;
    if sweep_service_recent {
        return None;
    }
    Some(match last_unsandboxed_lap_ms {
        Some(last) if now_ms.saturating_sub(last) > STALE_AFTER_MS => StatusAdviceSeverity::Warning,
        _ => StatusAdviceSeverity::Info,
    })
}
