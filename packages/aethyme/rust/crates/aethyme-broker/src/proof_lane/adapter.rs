//! The adapter contract (`aethyme.proof-adapter/v1`): write `target.json`,
//! run `<adapter> --target <target.json> --out <dir>` in its own process
//! group with null stdin, kill the group at the wall deadline, and read
//! `<dir>/result.json` (`aethyme.proof-result/v1`).
//!
//! A missing or invalid result is `error`, never `proved`; the exit code is
//! informational only. A deadline kill is `unknown` with reason `timeout`.
//! The adapter may also write `<dir>/progress.json` (`{"tokens_used": N}`,
//! see [`super::progress`]); the first reading past the per-target token cap
//! kills the group as `budget_exceeded`.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::Serialize;

use super::guard::{kill_group, log_over_cap, truncate_log};
use super::ledger::{ProofOutcome, TokenUsage};
use super::progress::{ProgressWatch, charge_progress};
use super::result::{charge_estimate, read_result};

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

/// What one adapter invocation produced, ready for a ledger row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdapterRun {
    pub outcome: ProofOutcome,
    pub replayed: bool,
    pub tokens: TokenUsage,
    /// The tokens are the per-target cap charged to a run that reported none.
    pub tokens_estimated: bool,
    pub compiles: u64,
    pub report_path: Option<String>,
    pub assumptions: Vec<String>,
    pub adapter_version: Option<String>,
    pub reason: Option<String>,
    pub wall_ms: u64,
    /// What a project-lane adapter says about the project (additive fields
    /// of `result.json`). Informational: the broker derives state itself.
    pub claims: Option<AdapterClaims>,
}

/// The optional `lane`, `state`, `open_decisions` and `pinned_digest` of a
/// project-lane `result.json`, bounded like every adapter string.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct AdapterClaims {
    pub lane: Option<String>,
    pub state: Option<String>,
    pub open_decisions: Vec<String>,
    pub pinned_digest: Option<String>,
    /// Flight: the session was allowed to extend the shared semantics.
    pub semantics_extended: Option<bool>,
    /// Flight, semantics read-only: the semantics directory, and the digest
    /// of its `.lake` build outputs before and after the session (see
    /// `semantics_check`, which the broker recomputes itself).
    pub semantics_dir: Option<String>,
    pub semantics_digest_before: Option<String>,
    pub semantics_digest_after: Option<String>,
}

impl AdapterRun {
    pub(super) fn failed(outcome: ProofOutcome, reason: String, wall_ms: u64) -> Self {
        Self {
            outcome,
            replayed: false,
            tokens: TokenUsage::default(),
            tokens_estimated: false,
            compiles: 0,
            report_path: None,
            assumptions: Vec::new(),
            adapter_version: None,
            reason: Some(reason),
            wall_ms,
            claims: None,
        }
    }
}

/// Run `adapter` on `target` in `cwd`, writing into `out_dir`.
pub fn run_adapter(
    adapter: &Path,
    target: &TargetFile,
    out_dir: &Path,
    cwd: &Path,
    wall: Duration,
) -> AdapterRun {
    run_adapter_json(adapter, target, target.budget, out_dir, cwd, wall)
}

/// [`run_adapter`] for any `target.json` document: the project lanes write a
/// different one. `budget` is what the broker enforces on the run.
pub fn run_adapter_json(
    adapter: &Path,
    target: &impl Serialize,
    budget: TargetBudget,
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
    let mut watch = ProgressWatch::new(started);
    let mut run = supervise(
        &mut child,
        out_dir,
        (started, wall, budget.max_tokens),
        &mut watch,
    );
    charge_progress(&mut run, watch.poll(out_dir, Instant::now(), true));
    if run.outcome == ProofOutcome::AdapterUnavailable && run.tokens.total() > 0 {
        // Declining to start is free; an adapter that spent tokens first
        // is an ordinary failed run, charged as such.
        run.outcome = ProofOutcome::Error;
        run.reason = Some(format!(
            "adapter reported adapter_unavailable after spending {} tokens",
            run.tokens.total()
        ));
    }
    charge_estimate(&mut run, budget.max_tokens);
    run
}

/// Wait for the adapter, enforcing the wall deadline, the token cap (from its
/// progress file) and the log cap, then read its result. The process group is killed on every exit, so a
/// grandchild an adapter left behind does not outlive the target.
fn supervise(
    child: &mut std::process::Child,
    out_dir: &Path,
    (started, wall, max_tokens): (Instant, Duration, u64),
    watch: &mut ProgressWatch,
) -> AdapterRun {
    let elapsed_ms = || u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let deadline = started + wall;
    let log = out_dir.join("adapter.log");
    loop {
        if log_over_cap(&log) {
            kill_group(child.id());
            super::reap::reap(&mut [child], "adapter");
            truncate_log(&log);
            return AdapterRun::failed(
                ProofOutcome::Error,
                "adapter.log grew past 1 MiB".into(),
                elapsed_ms(),
            );
        }
        let used = watch.poll(out_dir, Instant::now(), false);
        if max_tokens > 0 && used > max_tokens {
            kill_group(child.id());
            super::reap::reap(&mut [child], "adapter");
            truncate_log(&log);
            let mut run = AdapterRun::failed(
                ProofOutcome::BudgetExceeded,
                format!("progress reported {used} tokens, past the {max_tokens} cap"),
                elapsed_ms(),
            );
            run.tokens = TokenUsage {
                input: used.max(max_tokens),
                output: 0,
            };
            return run;
        }
        match child.try_wait() {
            Ok(Some(_)) => {
                kill_group(child.id());
                break;
            }
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(50));
            }
            _ => {
                kill_group(child.id());
                super::reap::reap(&mut [child], "adapter");
                truncate_log(&log);
                return AdapterRun::failed(ProofOutcome::Unknown, "timeout".into(), elapsed_ms());
            }
        }
    }
    truncate_log(&log);
    read_result(out_dir, elapsed_ms())
}
