//! The adapter contract (`aethyme.proof-adapter/v1`): write `target.json`,
//! run `<adapter> --target <target.json> --out <dir>` in its own process
//! group with null stdin, kill the group at the wall deadline, and read
//! `<dir>/result.json` (`aethyme.proof-result/v1`).
//!
//! A missing or invalid result is `error`, never `proved`; the exit code is
//! informational only. A deadline kill is `unknown` with reason `timeout`.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::ledger::{ProofOutcome, TokenUsage};

pub const TARGET_SCHEMA: &str = "aethyme.proof-adapter/v1";
pub const RESULT_SCHEMA: &str = "aethyme.proof-result/v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct TargetBudget {
    pub max_tokens: u64,
    pub max_wall_seconds: u64,
}

/// `target.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TargetFile {
    pub schema: &'static str,
    pub repo_root: String,
    pub revision: String,
    pub node_ref: String,
    pub path: String,
    pub symbol_identity: Option<String>,
    pub start_line: u32,
    pub end_line: u32,
    pub content_digest: String,
    pub budget: TargetBudget,
}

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

/// What one adapter invocation produced, ready for a ledger row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdapterRun {
    pub outcome: ProofOutcome,
    pub replayed: bool,
    pub tokens: TokenUsage,
    pub compiles: u64,
    pub report_path: Option<String>,
    pub assumptions: Vec<String>,
    pub adapter_version: Option<String>,
    pub reason: Option<String>,
    pub wall_ms: u64,
}

impl AdapterRun {
    fn failed(outcome: ProofOutcome, reason: String, wall_ms: u64) -> Self {
        Self {
            outcome,
            replayed: false,
            tokens: TokenUsage::default(),
            compiles: 0,
            report_path: None,
            assumptions: Vec::new(),
            adapter_version: None,
            reason: Some(reason),
            wall_ms,
        }
    }
}

/// Read and validate `<out_dir>/result.json`.
fn read_result(out_dir: &Path, wall_ms: u64) -> AdapterRun {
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

#[cfg(unix)]
fn kill_group(pid: u32) {
    // SAFETY: killpg only sends a signal; the adapter leads its own group.
    unsafe {
        libc::killpg(pid as libc::pid_t, libc::SIGKILL);
    }
}

#[cfg(not(unix))]
fn kill_group(_pid: u32) {}

/// Run `adapter` on `target` in `cwd`, writing into `out_dir`.
pub fn run_adapter(
    adapter: &Path,
    target: &TargetFile,
    out_dir: &Path,
    cwd: &Path,
    wall: Duration,
) -> AdapterRun {
    let started = Instant::now();
    let elapsed_ms =
        |started: Instant| u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let target_path: PathBuf = out_dir.join("target.json");
    let prepared = std::fs::create_dir_all(out_dir)
        .and_then(|()| {
            std::fs::write(
                &target_path,
                serde_json::to_vec_pretty(target).map_err(std::io::Error::other)?,
            )
        })
        .and_then(|()| std::fs::File::create(out_dir.join("adapter.log")))
        .and_then(|log| Ok((log.try_clone()?, log)));
    let (stdout, stderr) = match prepared {
        Ok(pair) => pair,
        Err(error) => {
            return AdapterRun::failed(
                ProofOutcome::Error,
                format!("cannot prepare the adapter directory: {error}"),
                elapsed_ms(started),
            );
        }
    };
    let mut command = std::process::Command::new(adapter);
    command
        .arg("--target")
        .arg(&target_path)
        .arg("--out")
        .arg(out_dir)
        .current_dir(cwd)
        .stdin(std::process::Stdio::null())
        .stdout(stdout)
        .stderr(stderr);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        command.process_group(0);
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            return AdapterRun::failed(
                ProofOutcome::Error,
                format!("cannot start the adapter: {error}"),
                elapsed_ms(started),
            );
        }
    };
    let deadline = started + wall;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(50));
            }
            _ => {
                kill_group(child.id());
                let _ = child.wait();
                return AdapterRun::failed(
                    ProofOutcome::Unknown,
                    "timeout".into(),
                    elapsed_ms(started),
                );
            }
        }
    }
    read_result(out_dir, elapsed_ms(started))
}
