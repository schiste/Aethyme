//! Reading an adapter's `result.json` (`aethyme.proof-result/v1`).

use std::path::Path;

use serde::Deserialize;

use super::adapter::{AdapterRun, RESULT_SCHEMA};
use super::ledger::{ProofOutcome, TokenUsage};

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
}

/// Read and validate `<out_dir>/result.json`.
pub(super) fn read_result(out_dir: &Path, wall_ms: u64) -> AdapterRun {
    let path = out_dir.join("result.json");
    let parsed = std::fs::read_to_string(&path)
        .map_err(|error| format!("no result.json: {error}"))
        .and_then(|text| {
            serde_json::from_str::<ResultFile>(&text)
                .map_err(|error| format!("invalid result.json: {error}"))
        })
        .and_then(|result| {
            if result.schema != RESULT_SCHEMA {
                Err(format!(
                    "result.json schema {:?} is not {RESULT_SCHEMA}",
                    result.schema
                ))
            } else if result.outcome == ProofOutcome::SkippedBudget {
                Err("result.json outcome skipped_budget is reserved for the broker".into())
            } else {
                Ok(result)
            }
        });
    match parsed {
        Ok(result) => AdapterRun {
            outcome: result.outcome,
            // Only a refutation can be replayed.
            replayed: result.replayed && result.outcome == ProofOutcome::Refuted,
            tokens: result.tokens,
            compiles: result.compiles,
            report_path: result.report_path,
            assumptions: result.assumptions,
            adapter_version: result.adapter_version,
            reason: result.reason,
            wall_ms,
        },
        Err(reason) => AdapterRun::failed(ProofOutcome::Error, reason, wall_ms),
    }
}
