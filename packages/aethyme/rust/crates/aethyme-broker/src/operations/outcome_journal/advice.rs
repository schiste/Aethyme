//! Unreplayed journals and their advice.

use super::*;

/// A journal checked against the current run of its row.
pub(super) struct MatchedJournal {
    pub(super) journal: OutcomeJournal,
    pub(super) status: OperationStatus,
    pub(super) row: CoordinatedOperation,
}

pub(super) enum ReplayResult {
    Replayed,
    Discarded,
    Refused,
    Conflict,
    Pending,
}

/// Journals that have waited longer than [`UNREPLAYED_ADVICE_AFTER_MS`], as
/// `(operation id, age in ms)`, oldest first.
pub(crate) fn unreplayed_outcome_journals(db_path: &Path, now_ms: i64) -> Vec<(i64, i64)> {
    let Some(dir) = outcome_journal_dir(db_path) else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut stale: Vec<(i64, i64)> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let id = journal_operation_id(entry.file_name().to_str()?)?;
            let written_at = std::fs::read(entry.path())
                .ok()
                .and_then(|bytes| serde_json::from_slice::<OutcomeJournal>(&bytes).ok())
                .map(|journal| journal.child_finished_at)
                .or_else(|| {
                    let modified = entry.metadata().ok()?.modified().ok()?;
                    let since = modified.duration_since(std::time::UNIX_EPOCH).ok()?;
                    Some(since.as_millis() as i64)
                })?;
            let age = now_ms.saturating_sub(written_at);
            (age > UNREPLAYED_ADVICE_AFTER_MS).then_some((id, age))
        })
        .collect();
    stale.sort_by_key(|entry| std::cmp::Reverse(entry.1));
    stale
}

/// `broker status` warnings for outcome journals:
/// - one per journal that has stayed unreplayed for more than ten minutes (a
///   fresh journal is normal and silent: the next writable open records it);
/// - one per refused journal while its operation is still unresolved, naming
///   the reason, because that operation keeps its write block;
/// - one per conflicting journal, until it is reviewed and removed.
pub(crate) fn outcome_journal_advice(
    store: &crate::BrokerStore,
    now_ms: i64,
) -> Vec<crate::StatusAdvice> {
    let db_path = store.db_path();
    let mut advice: Vec<crate::StatusAdvice> = unreplayed_outcome_journals(db_path, now_ms)
        .into_iter()
        .map(|(operation_id, age_ms)| crate::StatusAdvice {
            id: "operation.outcome-journal-unreplayed",
            severity: crate::StatusAdviceSeverity::Warning,
            reason: "a coordinated operation's known outcome is journaled but not yet recorded",
            summary: format!(
                "operation {operation_id}'s outcome has waited {} in its journal because the \
                 broker database stayed busy; any writable broker command records it",
                crate::operations::humanize_ms(age_ms.max(0) as u64)
            ),
            session_id: None,
            queue_entry_id: None,
            evidence: vec![format!(
                "journal: {OUTCOME_JOURNAL_DIR}/{}",
                journal_file_name(operation_id)
            )],
            commands: vec![format!(
                "aethyme broker advanced operations show {operation_id} --json"
            )],
        })
        .collect();
    let Some(dir) = outcome_journal_dir(db_path) else {
        return advice;
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        return advice;
    };
    let mut kept: Vec<(i64, &'static str, PathBuf)> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let (id, kind) = set_aside_operation_id(entry.file_name().to_str()?)?;
            Some((id, kind, entry.path()))
        })
        .collect();
    kept.sort();
    for (operation_id, kind, path) in kept {
        let record = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<SetAsideJournal>(&bytes).ok());
        let reason = record
            .as_ref()
            .map(|record| record.reason.clone())
            .unwrap_or_else(|| "reason not recorded".into());
        let file = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let show = format!("aethyme broker advanced operations show {operation_id} --json");
        if kind == "refused" {
            // Only while the refusal still explains something: an operation
            // that has since been settled or reconciled blocks nothing.
            let unresolved = match store.coordinated_operation(operation_id) {
                Ok(Some(row)) => matches!(
                    row.status,
                    OperationStatus::Running | OperationStatus::OutcomeUnknown
                ),
                Ok(None) => true,
                Err(_) => true,
            };
            if !unresolved {
                continue;
            }
            advice.push(crate::StatusAdvice {
                id: "operation.outcome-journal-refused",
                severity: crate::StatusAdviceSeverity::Warning,
                reason: "an outcome journal was refused, so its operation keeps an unknown outcome",
                summary: format!(
                    "operation {operation_id}'s outcome journal was refused ({reason}); it was \
                     not applied, so the operation keeps its unknown outcome and write block \
                     until external state is inspected and it is reconciled"
                ),
                session_id: None,
                queue_entry_id: None,
                evidence: vec![format!("refused journal: {OUTCOME_JOURNAL_DIR}/{file}")],
                commands: vec![show],
            });
        } else {
            let observed = record
                .as_ref()
                .and_then(|record| record.observed_status.clone())
                .unwrap_or_else(|| "unknown".into());
            let recorded = record
                .as_ref()
                .and_then(|record| record.recorded_status.clone())
                .unwrap_or_else(|| "unknown".into());
            advice.push(crate::StatusAdvice {
                id: "operation.outcome-journal-conflict",
                severity: crate::StatusAdviceSeverity::Warning,
                reason: "a coordinated operation's observed outcome disagrees with its record",
                summary: format!(
                    "operation {operation_id}: its run observed {observed} but the database \
                     records {recorded} ({reason}); inspect external state, correct the record \
                     if needed, then remove the conflict file"
                ),
                session_id: None,
                queue_entry_id: None,
                evidence: vec![format!("conflict journal: {OUTCOME_JOURNAL_DIR}/{file}")],
                commands: vec![show],
            });
        }
    }
    advice
}
