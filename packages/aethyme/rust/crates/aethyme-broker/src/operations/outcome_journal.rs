//! Durable outcome journal for coordinated `git`/`gh` operations.
//!
//! Once the provider child has exited, the broker knows the operation's
//! result. Losing that result to a busy broker database used to leave the
//! journal row `running`, which later became `outcome_unknown` and
//! write-blocked the canonical repository for every session until an operator
//! inspected external state and reconciled it by hand -- even though the
//! command itself had succeeded.
//!
//! Invariants:
//!
//! 1. **The known result is durable before the database is asked.** The exit
//!    code, the journal details the broker derived (created URL, pushed refs,
//!    reconciliation evidence) and the child's finish time are written to
//!    `<broker db dir>/run/operation-outcomes/operation-<id>.json` with an
//!    atomic rename and fsync of the file and its directory. Only then are the
//!    operation's coordination locks released and the row updated, in one
//!    `IMMEDIATE` transaction that does nothing else and commits with
//!    `synchronous = FULL`, retried with backoff for up to
//!    [`RECORD_RETRY_BUDGET`]. The journal file is removed only after that
//!    durable commit, so a power loss at any point leaves either the journal
//!    or the record.
//! 2. **A journal settles exactly one run.** It carries the operation id,
//!    session, the SHA-256 of the row's command, the row's `created_at`, the
//!    random `run_nonce` stored on the row when the run started (schema v64),
//!    and the pid that ran the child. The row is settled only when every one
//!    of them matches; a row with no nonce (run by an older binary) is never
//!    settled from a journal. A journal that does not match is set aside as
//!    `*.refused` with its reason and surfaced in `broker status`; it is never
//!    applied.
//! 3. **A pending record recovers itself.** If the database stays busy past
//!    the budget, the command reports the child's true result and names the
//!    operation whose record is pending. Every writable broker open (CLI
//!    commands and the detached worker alike) and every coordinated write,
//!    before it evaluates the write block, replays pending journals for rows
//!    still `running` or `outcome_unknown`. Replay is idempotent. A journal
//!    for a row that already holds the same outcome is discarded.
//! 4. **Disagreement is never silent.** When the row already holds a
//!    different outcome than the one this run observed (an operator
//!    reconciled it another way, for example), the observed result is what
//!    the command reports, an `operation.outcome_conflict` event is recorded,
//!    the journal is kept as `*.conflict`, and `broker status` reports it.
//! 5. **No journal, no inference.** A row with no journal -- the process died
//!    before the child's result was known -- keeps the conservative path:
//!    `outcome_unknown`, a write block, and explicit reconciliation. Success
//!    is never inferred from anything but a journal written after the child
//!    exited.

use crate::broker::{Broker, BrokerOpError};
use crate::error::BrokerError;
use crate::store::{OperationRunBinding, OperationSettlement};
use crate::types::{CoordinatedOperation, OperationStatus};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

mod advice;
mod classes;
mod names;
mod record;
mod replay;
mod replay_one;
mod retry_budget;
mod set_aside;
mod settled;
mod storage;
#[cfg(test)]
mod tests;
mod types;

use advice::MatchedJournal;
use advice::ReplayResult;
pub(crate) use advice::outcome_journal_advice;
use classes::is_busy;
use classes::outcome_class;
pub(crate) use classes::outcome_journal_pending;
use classes::set_aside_operation_id;
pub(crate) use names::command_sha256;
use names::journal_file_name;
use names::journal_operation_id;
pub(crate) use names::outcome_journal_dir;
use retry_budget::record_retry_budget;
#[cfg(test)]
pub(crate) use retry_budget::set_record_retry_budget_for_test;
use set_aside::journal_mismatch;
use set_aside::now_ms;
use set_aside::set_aside;
#[cfg(test)]
use set_aside::set_aside_path;
use settled::record_conflict_event;
use storage::outcomes_conflict;
use storage::remove_journal;
use storage::write_durably;
use storage::write_journal;
pub use types::OutcomeConflict;
pub(crate) use types::OutcomeJournal;
pub(crate) use types::OutcomeReplaySummary;
pub use types::PendingOutcomeRecord;
pub(crate) use types::RecordedOutcome;
use types::SetAsideJournal;

/// Schema tag every journal carries; a journal with another tag is refused.
pub(crate) const OUTCOME_JOURNAL_SCHEMA: &str = "aethyme.coordinated-operation-outcome/v2";

/// Schema of a journal set aside as refused or conflicting.
const SET_ASIDE_SCHEMA: &str = "aethyme.coordinated-operation-outcome-set-aside/v1";

/// Directory, relative to the broker database's directory, holding journals.
const OUTCOME_JOURNAL_DIR: &str = "run/operation-outcomes";

/// How long the command that ran the child keeps retrying its own record.
pub(crate) const RECORD_RETRY_BUDGET: Duration = Duration::from_secs(60);

/// Longest single attempt: the connection's usual busy timeout.
const MAX_ATTEMPT_WAIT: Duration = Duration::from_secs(5);

const FIRST_BACKOFF: Duration = Duration::from_millis(50);

const MAX_BACKOFF: Duration = Duration::from_secs(2);

/// A replay is opportunistic: it runs on every writable open and before
/// every coordinated write, so it waits at most this long for the lock and
/// leaves the journal for the next opener otherwise.
const REPLAY_ATTEMPT_WAIT: Duration = Duration::from_secs(1);

/// `broker status` advises only about a journal older than this.
pub(crate) const UNREPLAYED_ADVICE_AFTER_MS: i64 = 10 * 60 * 1000;

#[cfg(test)]
thread_local! {
    static RECORD_RETRY_BUDGET_OVERRIDE: std::cell::Cell<Option<Duration>> =
        const { std::cell::Cell::new(None) };
}
