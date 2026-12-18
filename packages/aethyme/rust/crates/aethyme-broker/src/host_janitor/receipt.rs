//! The janitor's receipt: `<host state>/host-janitor/receipt.json`, one
//! bounded JSON document replaced atomically after every applied pass and
//! every scheduled tick. It carries the cadence state (when the routine last
//! ran, when the owner was last notified) and the last pass in full.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::policy::{TickDecision, Tier};
use super::repositories::RepositoryReport;
use super::rules::{CandidateView, RuleId, Skip};
use super::toolgc::ToolReport;

pub const SCHEMA: &str = "aethyme.host-janitor-receipt/v1";
pub const PASS_SCHEMA: &str = "aethyme.host-janitor-pass/v1";
/// The janitor's directory in the host state directory.
pub const DIRECTORY: &str = "host-janitor";
pub const RECEIPT_FILE: &str = "receipt.json";
pub const LOCK_FILE: &str = "janitor.lock";
/// The receipt is never larger than this: lists are truncated to fit.
pub const MAX_RECEIPT_BYTES: usize = 64 * 1024;

/// Per-rule totals of one pass.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleReport {
    pub candidates: u64,
    pub candidate_bytes: u64,
    pub removed: u64,
    pub bytes_reclaimed: u64,
    pub kept: u64,
    pub refused_at_removal: u64,
}

/// One large directory, when free space stayed critical.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Consumer {
    pub path: PathBuf,
    pub bytes: u64,
}

/// One pass: what it saw, proposed, removed and kept.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PassReport {
    pub schema: String,
    pub started_at_unix_ms: u64,
    pub finished_at_unix_ms: u64,
    pub dry_run: bool,
    /// `manual`, `scheduled` or `plan`.
    pub trigger: String,
    pub decision: Option<TickDecision>,
    pub tier: Option<Tier>,
    pub free_before_bytes: Option<u64>,
    pub free_after_bytes: Option<u64>,
    pub bytes_reclaimed: u64,
    pub rules: BTreeMap<String, RuleReport>,
    pub tools: Vec<ToolReport>,
    /// Each repository that had its turn (absent in older receipts).
    #[serde(default)]
    pub repositories: Vec<RepositoryReport>,
    pub candidates: Vec<CandidateView>,
    pub candidates_total: u64,
    pub skipped: Vec<Skip>,
    pub skipped_total: u64,
    pub budget_exhausted: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub top_consumers: Option<Vec<Consumer>>,
    pub notified: bool,
    pub errors: Vec<String>,
    pub phase_timings_ms: BTreeMap<String, u64>,
}

/// The last scheduled tick, also when it did nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TickRecord {
    pub at_unix_ms: u64,
    pub decision: TickDecision,
    pub tier: Tier,
    pub free_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Receipt {
    pub schema: String,
    #[serde(default)]
    pub last_tick: Option<TickRecord>,
    #[serde(default)]
    pub last_routine_unix_ms: Option<u64>,
    #[serde(default)]
    pub last_notified_unix_ms: Option<u64>,
    /// When each repository last had its turn; only recorded ones are kept.
    #[serde(default)]
    pub repositories_served_unix_ms: BTreeMap<PathBuf, u64>,
    #[serde(default)]
    pub last_pass: Option<PassReport>,
    #[serde(default)]
    pub last_error: Option<String>,
}

impl Default for Receipt {
    fn default() -> Self {
        Self {
            schema: SCHEMA.into(),
            last_tick: None,
            last_routine_unix_ms: None,
            last_notified_unix_ms: None,
            repositories_served_unix_ms: BTreeMap::new(),
            last_pass: None,
            last_error: None,
        }
    }
}

pub fn directory(host_state: &Path) -> PathBuf {
    host_state.join(DIRECTORY)
}

pub fn path(host_state: &Path) -> PathBuf {
    directory(host_state).join(RECEIPT_FILE)
}

/// The receipt, or a fresh one when none exists or it cannot be read (an
/// unreadable receipt only costs one early routine).
pub fn read(host_state: &Path) -> Receipt {
    std::fs::read(path(host_state))
        .ok()
        .filter(|bytes| bytes.len() <= MAX_RECEIPT_BYTES)
        .and_then(|bytes| serde_json::from_slice::<Receipt>(&bytes).ok())
        .filter(|receipt| receipt.schema == SCHEMA)
        .unwrap_or_default()
}

fn bounded_text(text: &str, limit: usize) -> String {
    text.chars()
        .filter(|character| !character.is_control())
        .take(limit)
        .collect()
}

/// Truncate a pass's lists (and its error texts) until the receipt fits
/// [`MAX_RECEIPT_BYTES`]; the totals keep counting what was dropped.
pub fn cap(receipt: &mut Receipt) -> Vec<u8> {
    if let Some(error) = receipt.last_error.as_mut() {
        *error = bounded_text(error, 512);
    }
    if let Some(pass) = receipt.last_pass.as_mut() {
        pass.errors.truncate(20);
        pass.repositories.truncate(100);
        for error in &mut pass.errors {
            *error = bounded_text(error, 512);
        }
    }
    loop {
        let bytes = serde_json::to_vec(receipt).unwrap_or_default();
        if bytes.len() <= MAX_RECEIPT_BYTES {
            return bytes;
        }
        let Some(pass) = receipt.last_pass.as_mut() else {
            return bytes;
        };
        let longest = pass.candidates.len().max(pass.skipped.len());
        if longest == 0 {
            // Nothing left to drop but the lists of tools and consumers.
            pass.top_consumers = None;
            pass.errors.clear();
            if serde_json::to_vec(receipt).unwrap_or_default().len() > MAX_RECEIPT_BYTES {
                receipt.last_pass = None;
            }
            continue;
        }
        let keep = longest / 2;
        pass.candidates.truncate(keep);
        pass.skipped.truncate(keep);
    }
}

/// Replace the receipt atomically (synced temporary, rename, synced
/// directory).
pub fn write(host_state: &Path, receipt: &mut Receipt) -> std::io::Result<()> {
    let directory = directory(host_state);
    std::fs::create_dir_all(&directory)?;
    crate::host_state::protect_host_state_path(&directory, true)?;
    let bytes = cap(receipt);
    let target = directory.join(RECEIPT_FILE);
    crate::atomic_file::with_synced_temporary(&target, &bytes, |temporary| {
        std::fs::rename(temporary, &target)
    })?;
    std::fs::File::open(&directory)?.sync_all()
}

/// Add a rule's discovery to the pass totals.
pub fn rule(pass: &mut PassReport, rule: RuleId) -> &mut RuleReport {
    pass.rules.entry(rule.as_str().to_string()).or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn big_pass(entries: usize) -> PassReport {
        PassReport {
            schema: PASS_SCHEMA.into(),
            candidates: (0..entries)
                .map(|index| CandidateView {
                    rule: RuleId::UserCaches,
                    path: PathBuf::from(format!("/Users/me/Library/Caches/tool-{index:05}")),
                    bytes: index as u64,
                    files: 1,
                })
                .collect(),
            candidates_total: entries as u64,
            skipped: (0..entries)
                .map(|index| Skip {
                    rule: RuleId::AgentScratch,
                    path: PathBuf::from(format!("/private/tmp/claude-501/s/{index}")),
                    reason: "process_cwd_inside".into(),
                })
                .collect(),
            skipped_total: entries as u64,
            errors: vec!["x\n".repeat(5000)],
            ..PassReport::default()
        }
    }

    #[test]
    fn the_receipt_is_capped_and_keeps_its_totals() {
        let mut receipt = Receipt {
            last_pass: Some(big_pass(5000)),
            last_error: Some("e".repeat(10_000)),
            ..Receipt::default()
        };
        let bytes = cap(&mut receipt);
        assert!(bytes.len() <= MAX_RECEIPT_BYTES, "{}", bytes.len());
        let pass = receipt.last_pass.as_ref().unwrap();
        assert!(pass.candidates.len() < 5000 && !pass.candidates.is_empty());
        assert_eq!(pass.candidates_total, 5000);
        assert_eq!(pass.skipped_total, 5000);
        assert!(!pass.errors[0].contains('\n'));
        assert_eq!(receipt.last_error.as_ref().unwrap().len(), 512);
        let parsed: Receipt = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(parsed.last_pass.unwrap().candidates_total, 5000);
    }

    #[test]
    fn write_then_read_round_trips_and_a_foreign_file_reads_as_fresh() {
        let host = tempfile::tempdir().unwrap();
        assert_eq!(read(host.path()), Receipt::default());
        let mut receipt = Receipt {
            last_routine_unix_ms: Some(42),
            last_tick: Some(TickRecord {
                at_unix_ms: 43,
                decision: TickDecision::Idle,
                tier: Tier::Low,
                free_bytes: Some(7),
            }),
            last_pass: Some(big_pass(3)),
            ..Receipt::default()
        };
        write(host.path(), &mut receipt).unwrap();
        assert_eq!(read(host.path()), receipt);
        std::fs::write(path(host.path()), br#"{"schema":"other/v9"}"#).unwrap();
        assert_eq!(read(host.path()), Receipt::default());
        std::fs::write(path(host.path()), b"not json").unwrap();
        assert_eq!(read(host.path()), Receipt::default());
    }
}
