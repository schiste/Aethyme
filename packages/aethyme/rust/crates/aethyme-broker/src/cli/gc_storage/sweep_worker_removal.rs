//! The worker that continues an artifact sweep.

use super::*;

/// Private detached-worker entry point. It is absent from help and refuses to
/// open a broker unless the exact installed worker environment, repository,
/// runtime pair, and singleton lock all agree.
pub(super) fn run_artifact_sweep_continuation_worker(parsed: Parsed) -> Result<(), UsageError> {
    validate_artifact_sweep_worker_invocation(
        std::env::var(crate::gc::ARTIFACT_SWEEP_WORKER_ENV)
            .ok()
            .as_deref(),
        parsed.read_only_snapshot,
        parsed.positional.len(),
        artifact_worker_test_or_build_environment(),
    )?;
    // Nobody waits on this process: its starved background lanes may queue
    // for the lifecycle lock (see `DetachedBackgroundWorker`).
    let _detached_worker = crate::file_lock::DetachedBackgroundWorker::enter();
    // Nobody waits on this process: drop to background CPU and I/O priority
    // before anything else runs, so every later child inherits it.
    let priority = crate::gc::lower_artifact_worker_priority();
    // This worker removes checkouts unattended: its Git is probed here, never
    // taken from the per-user probe cache.
    crate::git::require_fresh_git_probe();
    let requested_root = std::fs::canonicalize(&parsed.positional[1]).map_err(|error| {
        UsageError::Message(format!(
            "cannot resolve automatic artifact continuation repository: {error}"
        ))
    })?;

    // Hold the OS lock before anything slow (the fresh Git probe the first
    // Git call runs takes seconds on a loaded machine) and before
    // Broker::open. The parent drops it only after this process has been
    // spawned, so no second detached worker can enter. Taken while the probe
    // ran, the gap let a broker open in between launch a second worker, and
    // whichever lost the lock exited 1 with nothing done.
    // The launcher still owns the lock while the child starts: wait for that
    // handoff (40 tries, 50 ms apart), but never queue behind an active
    // worker, which serves this repository's backlog: nothing failed.
    let Some(worker_lock) = crate::gc::take_artifact_sweep_worker_lock_after_handoff(
        &requested_root,
        40,
        std::time::Duration::from_millis(50),
    )?
    else {
        return Ok(());
    };
    // One detached worker for the whole host: a second repository's worker,
    // spawned in the same instant, leaves at once. Its request is durable.
    let _host_worker = match crate::gc::try_host_artifact_worker_slot() {
        crate::gc::HostWorkerSlot::Busy => return Ok(()),
        crate::gc::HostWorkerSlot::Held(lock) => Some(lock),
        crate::gc::HostWorkerSlot::Unavailable
            if crate::host_state::default_host_state_dir()
                .is_some_and(|host| crate::gc::coordination::enabled(&host)) =>
        {
            crate::gc::coordination::note("slot_unavailable");
            return Ok(());
        }
        crate::gc::HostWorkerSlot::Unavailable => None,
    };
    let discovered = crate::GitRepo::discover(&requested_root)?;
    let repository_root = std::fs::canonicalize(discovered.main_root()?)?;
    if repository_root != requested_root {
        return Err(UsageError::Message(
            "automatic artifact continuation repository does not match its main checkout".into(),
        ));
    }
    if crate::host_state::path_is_ephemeral(&repository_root)
        || !crate::gc::artifact_worker_runtime_is_aligned()
    {
        return Err(UsageError::Message(
            "automatic artifact continuation runtime or repository is not eligible".into(),
        ));
    }
    // Hold the singleton briefly before reading the backlog: `finish` calls
    // arriving in a burst find this worker alive and are served by this run.
    std::thread::sleep(crate::gc::ARTIFACT_WORKER_COALESCE_WINDOW);
    let _run_scopes = enter_worker_run_scopes(&repository_root, priority);
    let mut broker = Broker::open(&repository_root)?;
    // The read-only cache measurement may walk for minutes: the worker
    // releases this repository's lock before it, so the next deletion run
    // can start.
    let mut host_turn = _host_worker;
    let coordinated = crate::host_state::default_host_state_dir()
        .is_some_and(|h| crate::gc::coordination::enabled(&h));
    let result = broker.run_artifact_sweep_recovery_worker(|| {
        drop(worker_lock);
        if coordinated {
            drop(host_turn.take());
        }
    });
    // Opt-in host lane: archive closed agent transcripts at this worker's
    // background priority. A no-op unless the host enabled it.
    if let Ok(_archive) = crate::gc::coordination::auxiliary("transcripts.lock") {
        crate::transcripts::run_worker_lane();
    }
    result?;
    Ok(())
}

/// The detached worker's run-wide scopes, in order. Where this run reads
/// `[cleanup]` from is resolved first, once, and is visible to every thread;
/// then every unlink the process makes is paced, at a rate the pacing reads
/// from that `[cleanup]`.
pub(super) fn enter_worker_run_scopes(
    repository_root: &std::path::Path,
    priority: crate::gc::BackgroundPriority,
) -> (
    crate::cleanup_config::RunScope,
    crate::gc::unattended_pacing::UnattendedPacingScope,
) {
    let cleanup_config = crate::cleanup_config::RunScope::enter(repository_root);
    let pacing = crate::gc::install_unattended_deletion_pacing(repository_root, priority);
    (cleanup_config, pacing)
}

pub(super) fn validate_artifact_sweep_worker_invocation(
    worker_environment: Option<&str>,
    read_only_snapshot: bool,
    positional_count: usize,
    test_or_build_environment: bool,
) -> Result<(), UsageError> {
    if worker_environment != Some("1") {
        return Err(UsageError::Message(
            "automatic artifact continuation is an internal worker command".into(),
        ));
    }
    if read_only_snapshot || positional_count != 2 {
        return Err(UsageError::Message(
            "automatic artifact continuation requires one repository path and writable broker state".into(),
        ));
    }
    if test_or_build_environment {
        return Err(UsageError::Message(
            "automatic artifact continuation cannot run from a test or build environment".into(),
        ));
    }
    Ok(())
}
