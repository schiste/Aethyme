//! The proof ledger: append-only NDJSON under the main checkout's
//! `.aethyme/run/proof-ledger.ndjson` (`aethyme.proof-ledger/v1`), shared by
//! every worktree. Appends take an exclusive file lock, like command metrics.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub use super::ledger_lane::load;
pub use super::outcome::{ProofOutcome, TokenUsage};

pub const LEDGER_SCHEMA: &str = "aethyme.proof-ledger/v1";
const LEDGER_FILE: &str = "proof-ledger.ndjson";
const LEDGER_LOCK: &str = "proof-ledger.lock";

/// One ledger row. `content_digest` is the head digest of the symbol's
/// lines (the `GraphUnit.content_digest` framing); `start_line`/`end_line`
/// are its head-side lines. `assumptions` lists the callee contracts and
/// domain restrictions the result relied on: they never make another symbol
/// fresh.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LedgerRow {
    pub schema: String,
    pub ts: String,
    pub session_id: Option<i64>,
    pub pr: Option<u64>,
    /// `breeze`, `flight` or `cert`; rows written before the project lanes
    /// have no lane and read as breeze.
    #[serde(default)]
    pub lane: String,
    pub node_ref: String,
    pub path: String,
    pub symbol_identity: Option<String>,
    pub start_line: u32,
    pub end_line: u32,
    pub content_digest: String,
    pub outcome: ProofOutcome,
    pub replayed: bool,
    pub tokens: TokenUsage,
    /// `tokens` is the per-target cap charged because the run was not
    /// decisive and reported none, not a measurement.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tokens_estimated: bool,
    pub wall_ms: u64,
    pub compiles: u64,
    pub report_path: Option<String>,
    pub adapter: String,
    pub adapter_version: Option<String>,
    pub reason: Option<String>,
    #[serde(default)]
    pub assumptions: Vec<String>,
    /// For `skipped_budget`: the budget key that refused the target.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget: Option<String>,
    /// Flight and cert: the project the session worked on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// Flight and cert: digest of the owner-only files (`pinned/`, `Props/`)
    /// when the session ended (see `owner_files`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_digest: Option<String>,
    /// Those files differ from the previous session's record.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pinned_changed: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pinned_changed_paths: Vec<String>,
    /// Flight: the session could write the shared semantics
    /// (`allow_semantics_extension`), so its build outputs are not pinned.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub semantics_extended: bool,
}

impl LedgerRow {
    /// Milliseconds since the epoch of `ts`; 0 when unreadable.
    pub fn ts_ms(&self) -> i64 {
        crate::audit::parse_utc_ms(&self.ts).unwrap_or(0)
    }
}

/// Where the ledger lives (it may not exist yet).
pub fn ledger_path(main_root: &Path) -> PathBuf {
    main_root.join(".aethyme/run").join(LEDGER_FILE)
}

/// Every readable row of every lane, oldest first; a row with no lane is a
/// breeze row. A missing ledger is empty; an unreadable line is skipped and
/// counted in the second value.
pub fn load_all(main_root: &Path) -> (Vec<LedgerRow>, usize) {
    let _span = crate::phase_telemetry::span("proof_ledger_load");
    // Bytes, not a string: one invalid UTF-8 byte must cost one line, not
    // the whole ledger (an empty read would reset every budget and dedupe).
    let Ok(bytes) = std::fs::read(ledger_path(main_root)) else {
        return (Vec::new(), 0);
    };
    let mut rows = Vec::new();
    let mut invalid = 0usize;
    for line in bytes
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.iter().all(u8::is_ascii_whitespace))
    {
        match serde_json::from_slice::<LedgerRow>(line) {
            Ok(mut row) if row.schema == LEDGER_SCHEMA => {
                if row.lane.is_empty() {
                    row.lane = "breeze".into();
                }
                rows.push(row);
            }
            _ => invalid += 1,
        }
    }
    (rows, invalid)
}

/// Append `rows` as one write under the ledger lock.
pub fn append(main_root: &Path, rows: &[LedgerRow]) -> std::io::Result<()> {
    if rows.is_empty() {
        return Ok(());
    }
    let _span = crate::phase_telemetry::span("proof_ledger_append");
    let run_dir = crate::file_lock::repository_run_directory(main_root)?;
    let lock = crate::file_lock::open_lock_file(&run_dir.join(LEDGER_LOCK))?;
    let _held = crate::file_lock::ExclusiveFileLock::acquire(lock)?;
    let mut buffer = String::new();
    for row in rows {
        buffer.push_str(&serde_json::to_string(row).map_err(std::io::Error::other)?);
        buffer.push('\n');
    }
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(run_dir.join(LEDGER_FILE))?;
    file.write_all(buffer.as_bytes())?;
    file.sync_data()
}
