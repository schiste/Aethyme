//! Advice on sessions whose landing cannot be proved.

use super::*;

/// The `status` row naming sessions whose landed proof timed out even with
/// the rest of a pass's share: the background worker keeps them open and
/// asks again, but a person may need to look. Session ids only; the
/// checkout paths are omitted.
pub(super) fn push_landed_proof_unprovable_advice(
    view: &mut StatusView,
    sessions: &std::collections::BTreeSet<i64>,
) {
    let Some(&first) = sessions.first() else {
        return;
    };
    view.advice.push(StatusAdvice {
        id: "cleanup.landed-proof-unprovable",
        severity: StatusAdviceSeverity::Notice,
        reason: "the landed proof of these sessions ran out of time even with the rest of a retirement pass, so they stay open and are asked again",
        summary: format!(
            "{} session(s) could not be proved landed within a full pass",
            sessions.len()
        ),
        session_id: Some(first),
        queue_entry_id: None,
        evidence: unprovable_advice_evidence(sessions),
        commands: Vec::new(),
    });
}

/// Sessions the unprovable advice names at most; the total is given too.
const UNPROVABLE_ADVICE_SESSIONS: usize = 20;

/// The first [`UNPROVABLE_ADVICE_SESSIONS`] session ids, then the total when
/// there are more.
pub(crate) fn unprovable_advice_evidence(
    sessions: &std::collections::BTreeSet<i64>,
) -> Vec<String> {
    let mut evidence = sessions
        .iter()
        .take(UNPROVABLE_ADVICE_SESSIONS)
        .map(|session_id| format!("session {session_id}"))
        .collect::<Vec<_>>();
    if sessions.len() > UNPROVABLE_ADVICE_SESSIONS {
        evidence.push(format!(
            "{} more; {} in total",
            sessions.len() - UNPROVABLE_ADVICE_SESSIONS,
            sessions.len()
        ));
    }
    evidence
}
