//! Status advice about blockers.

use super::*;

/// One status advice entry naming the blockers an operator can clear with
/// `broker unblock`. Cached failing verdicts are left out on purpose: they are
/// the code's verdict until someone shows the host caused them, and advice
/// that points at invalidating them would teach agents to retry red tests.
/// Conflict notices already have their own submit advice.
/// The session-scoped blocker of a session whose regenerable directories
/// the idle strip removed, naming the notice when one was written.
pub(crate) fn idle_strip_blocker(session_id: i64, notice: Option<&Path>) -> Blocker {
    Blocker {
        id: format!("action:{session_id}"),
        kind: BlockerKind::ActionRequired,
        scope: BlockerScope::Session,
        cause: format!(
            "session {session_id}'s regenerable dependency directories were stripped while it \
             was idle; its work is untouched; prepare it again before building or testing{}",
            notice.map_or_else(String::new, |notice| format!(" ({})", notice.display()))
        ),
        session_id: Some(session_id),
        clear: crate::preparation::prepare_command(session_id),
        safe_to_clear_automatically: false,
        inspect: None,
    }
}

pub(crate) fn status_advice(blockers: &[Blocker]) -> Option<crate::StatusAdvice> {
    let actionable: Vec<&Blocker> = blockers
        .iter()
        .filter(|blocker| {
            !matches!(
                blocker.kind,
                BlockerKind::GateCache | BlockerKind::ActionRequired
            )
        })
        .collect();
    if actionable.is_empty() {
        return None;
    }
    let severity = if actionable.iter().any(|blocker| {
        matches!(
            blocker.kind,
            BlockerKind::Operation | BlockerKind::HostOperation
        )
    }) {
        crate::StatusAdviceSeverity::Blocked
    } else if actionable
        .iter()
        .any(|blocker| !blocker.safe_to_clear_automatically)
    {
        crate::StatusAdviceSeverity::Warning
    } else {
        crate::StatusAdviceSeverity::Notice
    };
    let count = actionable.len();
    let owned: Vec<Blocker> = actionable
        .iter()
        .map(|blocker| (*blocker).clone())
        .collect();
    let paired = paired_recovery(&owned);
    Some(crate::StatusAdvice {
        id: "blockers.present",
        severity,
        reason: "coordination state is blocking work; each blocker names the one command that clears it",
        summary: match &paired {
            Some(pair) => format!(
                "{count} {} across broker stores, including the two halves of a killed write ({}); \
                 clear them in order: inspect the remote, record the write's outcome, then \
                 reconcile the lease",
                if count == 1 { "blocker" } else { "blockers" },
                pair.blockers.join(", ")
            ),
            None => format!(
                "{count} {} across broker stores; `aethyme broker unblock` lists them with causes",
                if count == 1 { "blocker" } else { "blockers" }
            ),
        },
        session_id: None,
        queue_entry_id: None,
        evidence: actionable
            .iter()
            .take(5)
            .map(|blocker| format!("{}: {}", blocker.id, blocker.cause))
            .collect(),
        commands: match paired {
            Some(pair) => pair.steps,
            None => actionable
                .iter()
                .take(5)
                .map(|blocker| blocker.clear.clone())
                .collect(),
        },
    })
}
