//! Repository cleanup from the host's one schedule: each repository Aethyme
//! recorded on this host gets its own `aethyme broker gc sweep`, so one that
//! has no per-repository service still empties its checkout trash and expired
//! build caches.
//!
//! The janitor decides only who is next. What goes, and at what pace, stays
//! with that repository's broker, its policy and the one host-wide deleter.
//! This process reads recorded paths and file metadata only; it never
//! lists a worktree root, because a launchd job that opens a directory on a
//! removable volume can wait for ever on a privacy prompt nobody sees. Only
//! the bounded child opens those, and a timeout ends it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::policy::Tier;

/// A repository whose own service finished a pass this recently is left to it.
const OWN_SERVICE_FRESH_MS: u64 = 2 * 60 * 60 * 1000;
/// One child's longest run; never longer than what the pass has left.
const CHILD_TIMEOUT: Duration = Duration::from_secs(300);
/// With less than this left, the next repository waits for the next tick.
const CHILD_MINIMUM: Duration = Duration::from_secs(30);

/// What one repository's turn did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepositoryReport {
    pub repository: PathBuf,
    /// `would_run`, `ok`, `failed:<code>`, `timed_out`, `output_limit` or
    /// `spawn_failed`.
    pub sweep: String,
    /// The same for `gc trash drain`; absent when the sweep failed or no
    /// time was left.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drain: Option<String>,
    pub elapsed_ms: u64,
}

impl RepositoryReport {
    /// Whether this was the repository's turn. A drain that exits with an
    /// error is refused at once, mostly because another repository's deleter
    /// holds the one host-wide slot, so it costs little to ask again soon.
    pub fn counts(&self) -> bool {
        self.drain
            .as_deref()
            .is_none_or(|drain| !drain.starts_with("failed:"))
    }
}

/// Runs `aethyme <args>` in one repository; tests replace it.
pub type Runner<'a> = dyn FnMut(&Path, &[&str], Duration) -> String + 'a;

/// Every main checkout recorded on this host, deleted ones included.
pub fn ever_recorded(host_state: &Path) -> BTreeSet<PathBuf> {
    let mut paths: BTreeSet<PathBuf> = crate::storage_ledger::checkout_counts(host_state)
        .into_keys()
        .map(PathBuf::from)
        .collect();
    paths.extend(crate::storage_ledger::check::registered_repositories(
        host_state,
    ));
    paths
}

/// Main checkouts recorded on this host that still exist. Records of deleted
/// test repositories outnumber real ones, so a path must be an absolute, real
/// directory holding a `.git` directory, outside temp and session scratch.
pub fn recorded(host_state: &Path) -> Vec<PathBuf> {
    let mut paths = ever_recorded(host_state);
    paths.retain(|path| {
        path.is_absolute()
            && !path
                .components()
                .any(|part| part.as_os_str() == crate::session_scratch::SCRATCH_CONTAINER)
            && std::fs::symlink_metadata(path).is_ok_and(|found| found.is_dir())
            && std::fs::symlink_metadata(path.join(".git")).is_ok_and(|found| found.is_dir())
            && !crate::host_state::path_is_ephemeral(path)
    });
    paths.into_iter().collect()
}

/// Repositories whose own scheduled service recently finished a sweep. A
/// service that stopped, or that records an error on every tick, does not
/// exempt its repository.
pub fn served_by_own_service(services: &Path, now_ms: u64) -> BTreeSet<PathBuf> {
    let read = |path: PathBuf| -> Option<serde_json::Value> {
        serde_json::from_slice(&std::fs::read(path).ok()?).ok()
    };
    std::fs::read_dir(services)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let last = read(entry.path().join("last-pass.json"))?;
            let swept = matches!(
                last["outcome"].as_str(),
                Some("sweep_complete" | "sweep_paused")
            );
            let finished = last["finished_at_unix_ms"].as_u64()?;
            if !swept || now_ms.saturating_sub(finished) >= OWN_SERVICE_FRESH_MS {
                return None;
            }
            Some(PathBuf::from(
                read(entry.path().join("plan.json"))?["repository"].as_str()?,
            ))
        })
        .collect()
}

/// Who is due, longest-waiting first: every 6 hours, hourly when disk space
/// is low, on every tick when it is critical. A turn recorded in the future
/// (the clock went back) is due.
pub fn due(
    repositories: Vec<PathBuf>,
    own_service: &BTreeSet<PathBuf>,
    served: &BTreeMap<PathBuf, u64>,
    tier: Tier,
    now_ms: u64,
) -> Vec<PathBuf> {
    let interval_ms: u64 = match tier {
        Tier::Routine => 6 * 60 * 60 * 1000,
        Tier::Low => 60 * 60 * 1000,
        Tier::Critical => 0,
    };
    let last = |path: &PathBuf| served.get(path).copied().unwrap_or(0);
    let mut due: Vec<PathBuf> = repositories
        .into_iter()
        .filter(|path| !own_service.contains(path))
        .filter(|path| last(path) > now_ms || now_ms - last(path) >= interval_ms)
        .collect();
    due.sort_by_key(|path| (last(path), path.clone()));
    due
}

/// Give each due repository its turn until `deadline`, one at a time. `stop`
/// is asked before every child: the janitor lock was lost, or host memory is
/// critical and another process would make it worse.
pub fn serve(
    due: &[PathBuf],
    dry_run: bool,
    deadline: Instant,
    stop: &mut dyn FnMut() -> bool,
    run: &mut Runner<'_>,
) -> Vec<RepositoryReport> {
    let _span = crate::phase_telemetry::span("host_janitor_repositories");
    let mut reports = Vec::new();
    for repository in due {
        let mut report = RepositoryReport {
            repository: repository.clone(),
            sweep: "would_run".into(),
            drain: None,
            elapsed_ms: 0,
        };
        if !dry_run {
            let left = deadline.saturating_duration_since(Instant::now());
            if left < CHILD_MINIMUM || stop() {
                break;
            }
            let started = Instant::now();
            report.sweep = run(
                repository,
                &["broker", "gc", "sweep", "--json"],
                CHILD_TIMEOUT.min(left),
            );
            let left = deadline.saturating_duration_since(Instant::now());
            // The sweep only confirms trash. Its deleter starts with ordinary
            // broker commands, which a quiet repository never runs.
            if report.sweep == "ok" && left >= CHILD_MINIMUM && !stop() {
                report.drain = Some(run(
                    repository,
                    &[
                        "broker",
                        "gc",
                        "trash",
                        "drain",
                        "--max-minutes",
                        "4",
                        "--json",
                    ],
                    CHILD_TIMEOUT.min(left),
                ));
            }
            report.elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        }
        reports.push(report);
    }
    reports
}
