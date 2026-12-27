//! What status says about operation history.

use super::*;

/// `cleanup.jj-concurrent-head`: a JJ operation landed while the trim
/// abandoned history, so JJ may have merged forked history. Shown until
/// seven days after the heads are back to one.
pub(crate) fn status_advice(store: &crate::BrokerStore) -> Option<crate::StatusAdvice> {
    let record: ConcurrentHead = store
        .meta_get(CONCURRENT_HEAD_KEY)
        .ok()
        .flatten()
        .and_then(|text| serde_json::from_str(&text).ok())?;
    if record
        .settled_at
        .is_some_and(|at| crate::clock::epoch_ms() - at > CONCURRENT_HEAD_ADVICE_MS)
    {
        return None;
    }
    let mut evidence = vec![
        format!("repository: {}", record.repository),
        format!("recorded at: {}", record.at),
    ];
    evidence.push(match record.settled_at {
        Some(at) => format!("heads back to one at: {at}; abandons resumed"),
        None => "several operation heads remain; operation-history abandons are off".into(),
    });
    Some(crate::StatusAdvice {
        id: CONCURRENT_HEAD_ADVICE_ID,
        severity: crate::StatusAdviceSeverity::Warning,
        reason: "a JJ operation landed while the operation-history trim abandoned old operations, so JJ may have merged forked history",
        summary: format!(
            "a JJ operation landed in {} during an operation-history abandon; check it for divergent changes",
            record.repository
        ),
        session_id: None,
        queue_entry_id: None,
        evidence,
        commands: vec![
            format!("cd {} && jj op log", record.repository),
            "jj log   # divergent changes show as `??` beside their change id".into(),
        ],
    })
}
