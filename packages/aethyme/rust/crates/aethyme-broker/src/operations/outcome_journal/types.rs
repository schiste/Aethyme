//! The outcome journal and its records.

use super::*;

/// The known result of one run of one coordinated operation, as written to
/// disk before the database is asked to record it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct OutcomeJournal {
    pub schema: String,
    pub operation_id: i64,
    pub session_id: i64,
    /// SHA-256 of the row's exact `command_json`.
    pub command_sha256: String,
    /// The row's `created_at`: an id reused after a reset has another one.
    pub operation_created_at: i64,
    /// The random nonce stored on the row when this run started.
    pub run_nonce: String,
    /// The process that ran the child; the row's `pid`.
    pub writer_pid: i64,
    pub status: String,
    pub exit_code: Option<i64>,
    pub details_json: String,
    /// When the child's result became known, in epoch milliseconds.
    pub child_finished_at: i64,
}

impl OutcomeJournal {
    /// The run binding this journal claims, completed with the row's own
    /// command (whose hash was already checked against the journal).
    pub(super) fn binding(&self, command_json: &str) -> OperationRunBinding {
        OperationRunBinding {
            operation_id: self.operation_id,
            session_id: self.session_id,
            command_json: command_json.to_string(),
            created_at: self.operation_created_at,
            run_nonce: self.run_nonce.clone(),
            pid: self.writer_pid,
        }
    }
}

/// A journal that was refused or conflicted, kept for review with its reason.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) struct SetAsideJournal {
    pub(super) schema: String,
    pub(super) operation_id: i64,
    /// `refused` or `conflict`.
    pub(super) kind: String,
    pub(super) reason: String,
    pub(super) set_aside_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) observed_status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) recorded_status: Option<String>,
    /// The journal as it was on disk (lossy UTF-8 when it was unreadable).
    pub(super) journal: String,
}

/// Evidence that an operation's outcome is journaled but not yet recorded.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct PendingOutcomeRecord {
    pub operation_id: i64,
    pub journal_path: String,
    pub database_error: String,
    pub attempts: u32,
    pub waited_ms: u64,
}

impl PendingOutcomeRecord {
    /// The line a command prints when its record is pending.
    pub fn message(&self, status: OperationStatus) -> String {
        format!(
            "operation {} finished ({}) but the broker database stayed busy for {}; \
             its outcome is journaled and will be recorded automatically by the next \
             broker command (inspect: aethyme broker advanced operations show {} --json)",
            self.operation_id,
            status.as_str(),
            crate::operations::humanize_ms(self.waited_ms),
            self.operation_id,
        )
    }
}

/// This run observed one outcome, the database holds another.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct OutcomeConflict {
    pub operation_id: i64,
    /// What this run's child actually did; this is what the command reports.
    pub observed_status: String,
    /// What the database row holds (`missing` when the row is gone).
    pub recorded_status: String,
    pub reason: String,
    /// Where the journal was kept for review, when it could be written.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub journal_path: Option<String>,
}

impl OutcomeConflict {
    pub fn message(&self) -> String {
        format!(
            "operation {}: this run observed {} but the broker database records {} ({}); \
             the observed result is reported, the database was not changed, and the journal \
             is kept{} for review (inspect: aethyme broker advanced operations show {} --json)",
            self.operation_id,
            self.observed_status,
            self.recorded_status,
            self.reason,
            self.journal_path
                .as_deref()
                .map(|path| format!(" as {path}"))
                .unwrap_or_default(),
            self.operation_id,
        )
    }
}

pub(crate) struct RecordedOutcome {
    pub operation: CoordinatedOperation,
    pub pending: Option<PendingOutcomeRecord>,
    pub conflict: Option<OutcomeConflict>,
}

/// What one replay pass did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub(crate) struct OutcomeReplaySummary {
    pub replayed: usize,
    pub discarded: usize,
    pub refused: usize,
    pub conflicts: usize,
    /// Journals left in place because the database was still busy.
    pub pending: usize,
}
