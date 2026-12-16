//! Reading an adapter's `result.json` (`aethyme.proof-result/v1`).
//!
//! The adapter is untrusted input: the file is read with a size cap and its
//! strings and lists are truncated before they reach a ledger row.

use std::io::Read as _;
use std::path::Path;

use serde::Deserialize;

use super::adapter::{AdapterRun, RESULT_SCHEMA};
use super::ledger::{ProofOutcome, TokenUsage};
use super::result_claims::RawClaims;

/// `result.json` as the adapter writes it.
#[derive(Debug, Clone, Deserialize)]
struct ResultFile {
    schema: String,
    outcome: ProofOutcome,
    #[serde(default)]
    replayed: bool,
    #[serde(default)]
    tokens: TokenUsage,
    #[serde(default)]
    compiles: u64,
    report_path: Option<String>,
    #[serde(default)]
    assumptions: Vec<String>,
    adapter_version: Option<String>,
    reason: Option<String>,
    /// Project lanes (flight, cert): additive and informational.
    #[serde(flatten)]
    claims: RawClaims,
}

/// Largest `result.json` read; a bigger file is an `error`.
pub const RESULT_MAX_BYTES: u64 = 64 * 1024;
/// Longest `reason`, `report_path`, `adapter_version` or assumption, in chars.
const TEXT_MAX_CHARS: usize = 512;
/// Most assumptions kept per result.
pub(super) const ASSUMPTIONS_MAX: usize = 50;

pub(super) fn clamp(text: String) -> String {
    match text.char_indices().nth(TEXT_MAX_CHARS) {
        Some((end, _)) => format!("{}...", &text[..end]),
        None => text,
    }
}

fn read_bounded(path: &Path) -> Result<Vec<u8>, String> {
    let file = std::fs::File::open(path).map_err(|error| format!("no result.json: {error}"))?;
    let mut bytes = Vec::new();
    file.take(RESULT_MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("cannot read result.json: {error}"))?;
    if bytes.len() as u64 > RESULT_MAX_BYTES {
        return Err(format!(
            "result.json is larger than {RESULT_MAX_BYTES} bytes"
        ));
    }
    Ok(bytes)
}

/// A run that ended without a decisive answer and reported no tokens may
/// still have spent them (a kill, a crash): charge the per-target cap so the
/// daily token budget cannot be bypassed, and say it is an estimate.
pub(super) fn charge_estimate(run: &mut AdapterRun, max_tokens: u64) {
    // An adapter that declined to start spent nothing.
    if !run.outcome.is_decisive()
        && run.outcome != ProofOutcome::AdapterUnavailable
        && run.tokens.total() == 0
        && max_tokens > 0
    {
        run.tokens = TokenUsage {
            input: max_tokens,
            output: 0,
        };
        run.tokens_estimated = true;
    }
}

/// Read and validate `<out_dir>/result.json`.
pub(super) fn read_result(out_dir: &Path, wall_ms: u64) -> AdapterRun {
    let parsed = read_bounded(&out_dir.join("result.json"))
        .and_then(|bytes| {
            serde_json::from_slice::<ResultFile>(&bytes)
                .map_err(|error| format!("invalid result.json: {error}"))
        })
        .and_then(|result| {
            if result.schema != RESULT_SCHEMA {
                Err(format!(
                    "result.json schema {:?} is not {RESULT_SCHEMA}",
                    clamp(result.schema)
                ))
            } else if matches!(
                result.outcome,
                ProofOutcome::SkippedBudget | ProofOutcome::BudgetExceeded
            ) {
                Err(format!(
                    "result.json outcome {} is reserved for the broker",
                    result.outcome.as_str()
                ))
            } else {
                Ok(result)
            }
        });
    match parsed {
        Ok(result) => AdapterRun {
            claims: result.claims.bounded(),
            outcome: result.outcome,
            // Only a refutation can be replayed.
            replayed: result.replayed && result.outcome == ProofOutcome::Refuted,
            tokens: result.tokens,
            tokens_estimated: false,
            compiles: result.compiles,
            report_path: result.report_path.map(clamp),
            assumptions: result
                .assumptions
                .into_iter()
                .take(ASSUMPTIONS_MAX)
                .map(clamp)
                .collect(),
            adapter_version: result.adapter_version.map(clamp),
            reason: result.reason.map(clamp),
            wall_ms,
        },
        Err(reason) => AdapterRun::failed(ProofOutcome::Error, reason, wall_ms),
    }
}
