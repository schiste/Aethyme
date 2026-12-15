//! The proof ledger: append-only NDJSON under the main checkout's
//! `.aethyme/run/proof-ledger.ndjson` (`aethyme.proof-ledger/v1`), shared by
//! every worktree. Appends take an exclusive file lock, like command metrics.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const LEDGER_SCHEMA: &str = "aethyme.proof-ledger/v1";
const LEDGER_FILE: &str = "proof-ledger.ndjson";
const LEDGER_LOCK: &str = "proof-ledger.lock";

/// What one target's attempt ended as.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProofOutcome {
    Proved,
    Refuted,
    Unknown,
    Error,
    SkippedBudget,
}

impl ProofOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Proved => "proved",
            Self::Refuted => "refuted",
            Self::Unknown => "unknown",
            Self::Error => "error",
            Self::SkippedBudget => "skipped_budget",
        }
    }

    /// An adapter actually ran (everything but a budget refusal).
    pub fn is_run(self) -> bool {
        self != Self::SkippedBudget
    }

    /// Proved or refuted: the symbol at this digest needs no new attempt.
    pub fn is_decisive(self) -> bool {
        matches!(self, Self::Proved | Self::Refuted)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenUsage {
    pub input: u64,
    pub output: u64,
}

impl TokenUsage {
    pub fn total(self) -> u64 {
        self.input.saturating_add(self.output)
    }
}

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

/// Every readable row, oldest first. A missing ledger is empty; an
/// unreadable line is skipped and counted in the second value.
pub fn load(main_root: &Path) -> (Vec<LedgerRow>, usize) {
    let _span = crate::phase_telemetry::span("proof_ledger_load");
    let Ok(text) = std::fs::read_to_string(ledger_path(main_root)) else {
        return (Vec::new(), 0);
    };
    let mut rows = Vec::new();
    let mut invalid = 0usize;
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        match serde_json::from_str::<LedgerRow>(line) {
            Ok(row) if row.schema == LEDGER_SCHEMA => rows.push(row),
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
