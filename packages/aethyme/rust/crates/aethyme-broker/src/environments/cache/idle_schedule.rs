//! Running the idle prune when it is due.

use super::{
    BUILDS, CACHE_DIRECTORY, IDLE_BUILD_MAX_AGE_MS, IDLE_PRUNE_INTERVAL_MS, IDLE_PRUNE_MAX_BUDGET,
    IDLE_PRUNE_MIN_BUDGET, IDLE_PRUNE_PACE, IDLE_PRUNE_STAMP, PruneReport,
};
use crate::environments::lifecycle::Lifecycle;
use crate::environments::store::EnvironmentStore;
use std::path::Path;
use std::time::{Duration, Instant};

/// Whether an unattended idle prune is due, given when the last one started.
pub(crate) fn idle_prune_due(last_started_ms: Option<i64>, now_ms: i64) -> bool {
    last_started_ms
        .is_none_or(|last| now_ms.saturating_sub(last) >= IDLE_PRUNE_INTERVAL_MS || last > now_ms)
}

/// The unattended half of the no-build-older-than-a-day rule: at most once
/// an hour (host-wide, claimed by a stamp written before the run), prune
/// builds no live environment uses and nobody used for a day, LRU first and
/// paced, within `deadline`. Best effort: a refusal is recorded in
/// telemetry and retried next hour.
pub(crate) fn prune_idle_builds_if_due(host_state: &Path, now_ms: i64, deadline: Instant) {
    let root = host_state.join(super::super::logs::ENVIRONMENTS_DIRECTORY);
    if !root.join(CACHE_DIRECTORY).join(BUILDS).is_dir() {
        crate::phase_telemetry::add("env_cache_idle_prune_no_cache", Duration::ZERO);
        return;
    }
    let stamp = root.join(IDLE_PRUNE_STAMP);
    // The due check and the stamp write happen under one exclusive lock, so
    // two workers cannot both find the prune due within the same hour. The
    // stamp is replaced by rename, so a reader never sees a partial one.
    let claim_lock = match crate::file_lock::open_lock_file(&root.join("cache-idle-prune.lock"))
        .and_then(crate::file_lock::ExclusiveFileLock::try_acquire)
    {
        Ok(Some(lock)) => lock,
        Ok(None) => {
            crate::phase_telemetry::add("env_cache_idle_prune_claimed_elsewhere", Duration::ZERO);
            return;
        }
        Err(error) => {
            crate::warn_unrecorded::<(), _>("lock the environment cache idle prune", Err(error));
            return;
        }
    };
    let last = std::fs::read_to_string(&stamp)
        .ok()
        .and_then(|text| text.trim().parse::<i64>().ok());
    if !idle_prune_due(last, now_ms) {
        crate::phase_telemetry::add("env_cache_idle_prune_not_due", Duration::ZERO);
        return;
    }
    let budget = deadline
        .saturating_duration_since(Instant::now())
        .min(IDLE_PRUNE_MAX_BUDGET);
    if budget < IDLE_PRUNE_MIN_BUDGET {
        crate::phase_telemetry::add("env_cache_idle_prune_no_time_this_run", Duration::ZERO);
        return;
    }
    let staged = root.join(format!("{IDLE_PRUNE_STAMP}.{}", std::process::id()));
    if let Err(error) =
        std::fs::write(&staged, now_ms.to_string()).and_then(|()| std::fs::rename(&staged, &stamp))
    {
        crate::warn_unrecorded::<(), _>("claim the environment cache idle prune", Err(error));
        return;
    }
    drop(claim_lock);
    let _span = crate::phase_telemetry::span("env_cache_idle_prune");
    let store = match EnvironmentStore::open(&host_state.join(super::super::store::ENVIRONMENTS_DB))
    {
        Ok(store) => store,
        Err(error) => {
            crate::warn_unrecorded::<(), _>("open the environment store to prune", Err(error));
            return;
        }
    };
    let coordinator = match crate::resources::HostResourceCoordinator::open(
        &host_state.join("host-resources.db"),
    ) {
        Ok(coordinator) => coordinator,
        Err(error) => {
            crate::warn_unrecorded::<(), _>("open host resources to prune", Err(error));
            return;
        }
    };
    let mut lifecycle = Lifecycle {
        store,
        coordinator,
        root,
        holder_pid: None,
        hook_timeout: super::super::exec::DEFAULT_HOOK_TIMEOUT,
        actor: "unattended cache prune".into(),
    };
    let report = lifecycle.prune_idle_builds(
        IDLE_BUILD_MAX_AGE_MS,
        now_ms,
        Instant::now() + budget,
        IDLE_PRUNE_PACE,
    );
    if let Some(reason) = report.refused {
        crate::phase_telemetry::add("env_cache_idle_prune_refused", Duration::ZERO);
        eprintln!("warning: unattended environment cache prune refused: {reason}");
    }
}

/// Counters for the telemetry rule: what a prune evicted, kept and refused.
pub(super) fn attach_prune_counters(name: &'static str, report: &PruneReport, bytes_evicted: u64) {
    let deadline_kept = report
        .kept
        .iter()
        .filter(|(_, reason)| reason.contains("bounded deadline") || reason.contains("deadline"))
        .count();
    crate::phase_telemetry::attach(
        name,
        serde_json::json!({
            "evicted": report.evicted.len(),
            "kept": report.kept.len(),
            "kept_deadline": deadline_kept,
            "refused": report.refused.is_some(),
            "bytes_evicted": bytes_evicted,
        }),
    );
}
