//! The adapter's optional progress file: `<out>/progress.json`
//! `{"tokens_used": N}`, rewritten atomically while the adapter works.
//!
//! The broker reads it at most every [`READ_INTERVAL`] while it waits, and
//! kills the adapter when `tokens_used` passes the per-target cap. The file
//! is untrusted: it is read with a size cap and anything malformed is
//! ignored, never an error.

use std::io::Read as _;
use std::path::Path;
use std::time::{Duration, Instant};

use serde::Deserialize;

use super::adapter::AdapterRun;
use super::ledger::TokenUsage;

pub const PROGRESS_FILE: &str = "progress.json";
/// Largest `progress.json` read; a bigger file is ignored.
pub const PROGRESS_MAX_BYTES: u64 = 4096;
/// How often the broker reads the file.
pub const READ_INTERVAL: Duration = Duration::from_secs(2);

#[derive(Deserialize)]
struct ProgressFile {
    tokens_used: u64,
}

/// `tokens_used` from `<out_dir>/progress.json`, or `None` when the file is
/// missing, too large or not `{"tokens_used": <unsigned integer>}`.
pub(super) fn read_tokens(out_dir: &Path) -> Option<u64> {
    let file = std::fs::File::open(out_dir.join(PROGRESS_FILE)).ok()?;
    let mut bytes = Vec::new();
    file.take(PROGRESS_MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > PROGRESS_MAX_BYTES {
        return None;
    }
    serde_json::from_slice::<ProgressFile>(&bytes)
        .ok()
        .map(|progress| progress.tokens_used)
}

/// The highest `tokens_used` seen so far, read on a throttle.
pub(super) struct ProgressWatch {
    next_read: Instant,
    pub(super) highest: u64,
}

impl ProgressWatch {
    pub(super) fn new(started: Instant) -> Self {
        Self {
            next_read: started + READ_INTERVAL,
            highest: 0,
        }
    }

    /// Read the file when the interval has passed (or `force`), and return
    /// the highest value seen.
    pub(super) fn poll(&mut self, out_dir: &Path, now: Instant, force: bool) -> u64 {
        if force || now >= self.next_read {
            let _span = crate::phase_telemetry::span("proof_progress_read");
            self.next_read = now + READ_INTERVAL;
            if let Some(tokens) = read_tokens(out_dir) {
                self.highest = self.highest.max(tokens);
            }
        }
        self.highest
    }
}

/// Charge the higher of the progress tokens and the result's tokens: an
/// adapter that under-reports in `result.json` is still charged what it
/// said it had used while it ran. The difference is booked as input.
pub(super) fn charge_progress(run: &mut AdapterRun, progress: u64) {
    let reported = run.tokens.total();
    if progress > reported {
        run.tokens = TokenUsage {
            input: run.tokens.input.saturating_add(progress - reported),
            output: run.tokens.output,
        };
    }
}
