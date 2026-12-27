//! Setting a journal aside.

use super::*;

pub(super) fn set_aside_path(journal_path: &Path, kind: &str) -> PathBuf {
    let mut name = journal_path.as_os_str().to_owned();
    name.push(".");
    name.push(kind);
    PathBuf::from(name)
}

/// Keep a journal for review as `<journal>.<kind>` with its reason, then
/// remove the original. `raw` is the journal text when the file is not (or
/// no longer) on disk. Returns where it was kept.
pub(super) fn set_aside(
    journal_path: &Path,
    operation_id: i64,
    kind: &'static str,
    reason: &str,
    observed: Option<&str>,
    recorded: Option<&str>,
    raw: Option<String>,
) -> Option<PathBuf> {
    crate::phase_telemetry::add(
        if kind == "refused" {
            "operation_outcome_journal_refused"
        } else {
            "operation_outcome_journal_conflict"
        },
        Duration::ZERO,
    );
    let journal = raw.unwrap_or_else(|| {
        std::fs::read(journal_path)
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
            .unwrap_or_default()
    });
    let record = SetAsideJournal {
        schema: SET_ASIDE_SCHEMA.into(),
        operation_id,
        kind: kind.into(),
        reason: reason.into(),
        set_aside_at: now_ms(),
        observed_status: observed.map(str::to_owned),
        recorded_status: recorded.map(str::to_owned),
        journal,
    };
    let target = set_aside_path(journal_path, kind);
    let written = serde_json::to_vec_pretty(&record)
        .map_err(io::Error::other)
        .and_then(|bytes| write_durably(&target, &bytes));
    match written {
        Ok(()) => {
            remove_journal(journal_path);
            eprintln!(
                "warning: aethyme set aside the outcome journal of coordinated operation \
                 {operation_id} as {kind}: {reason}; kept as {}",
                target.display()
            );
            Some(target)
        }
        Err(error) => {
            eprintln!(
                "warning: aethyme could not set aside the outcome journal of coordinated \
                 operation {operation_id} ({kind}: {reason}): {error}"
            );
            None
        }
    }
}

pub(super) fn now_ms() -> i64 {
    crate::operations::unix_now_ms()
}

/// Why `journal` cannot settle `row` (whose stored nonce is `row_nonce`), or
/// `None` when it is that run's journal.
pub(super) fn journal_mismatch(
    journal: &OutcomeJournal,
    row: &CoordinatedOperation,
    row_nonce: Option<&str>,
) -> Option<String> {
    if command_sha256(&row.command_json) != journal.command_sha256 {
        return Some("the command differs from the journal's".into());
    }
    journal
        .binding(&row.command_json)
        .mismatch(row, row_nonce)
        .map(|field| format!("the {field} differs from the journal's"))
}
