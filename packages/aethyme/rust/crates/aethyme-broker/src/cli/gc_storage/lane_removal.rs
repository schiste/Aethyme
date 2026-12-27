//! The background lane processes.

use super::*;

/// The detached worker's trash catch-up lane process (`gc __trash-catchup
/// <root>`): it raises its own disk I/O out of the worker's throttled
/// policy, then runs the lane's laps for this repository.
pub(super) fn run_trash_catchup_lane_process(parsed: Parsed) -> Result<(), UsageError> {
    // The same invocation checks as the worker entry, before anything opens.
    validate_artifact_sweep_worker_invocation(
        std::env::var(crate::gc::ARTIFACT_SWEEP_WORKER_ENV)
            .ok()
            .as_deref(),
        parsed.read_only_snapshot,
        parsed.positional.len(),
        artifact_worker_test_or_build_environment(),
    )?;
    let requested_root = std::fs::canonicalize(&parsed.positional[1]).map_err(|error| {
        UsageError::Message(format!(
            "cannot resolve the trash catch-up repository: {error}"
        ))
    })?;
    let discovered = crate::GitRepo::discover(&requested_root)?;
    let repository_root = std::fs::canonicalize(discovered.main_root()?)?;
    if repository_root != requested_root {
        return Err(UsageError::Message(
            "the trash catch-up repository does not match its main checkout".into(),
        ));
    }
    if crate::host_state::path_is_ephemeral(&repository_root)
        || !crate::gc::artifact_worker_runtime_is_aligned()
    {
        return Err(UsageError::Message(
            "the trash catch-up runtime or repository is not eligible".into(),
        ));
    }
    let priority = crate::gc::raise_trash_deleter_priority();
    // What took effect, read back: a raise the platform ignored stays
    // visible in the first reading.
    let effective = crate::gc::current_io_policy();
    if effective == "throttle" {
        crate::phase_telemetry::add(
            "checkout_trash_catchup_priority_not_raised",
            std::time::Duration::ZERO,
        );
    }
    if priority.io_policy == "important" && effective != "throttle" {
        // Below the headroom the drain no longer has the OS throttle as a
        // bound: it is held to the catch-up rate instead of running unpaced.
        crate::checkout_trash::mark_priority_raised();
    }
    crate::phase_telemetry::attach(
        "checkout_trash_catchup_priority",
        serde_json::json!({
            "io_policy": effective,
            "requested": priority.io_policy,
            "darwin_bg_cleared": priority.darwin_bg_cleared,
            "cpu_niced": priority.cpu_niced,
        }),
    );
    // No unrelated startup GC maintenance: this process only drains.
    let Ok(_permit) = crate::gc::coordination::auxiliary("trash.lock") else {
        return Ok(());
    };
    let _scope = crate::phase_telemetry::git_caller("trash");
    let broker = Broker::open_for_cleanup_resolve(&repository_root)?;
    let host_dir = crate::host_state::resolve_host_state_dir().map(|(dir, _)| dir);
    let worker_started_ms = std::env::var(crate::gc::TRASH_CATCHUP_WORKER_STARTED_ENV)
        .ok()
        .and_then(|value| value.parse().ok());
    broker.run_checkout_trash_catchup_process(
        host_dir.as_deref(),
        worker_started_ms,
        effective,
        crate::checkout_trash::sample_host_pressure,
    );
    Ok(())
}

/// The detached worker's checkout retirement lane process (`gc
/// __retire-lane <root>`): normal disk priority, reduced CPU priority, then
/// the lane's slices for this repository (see `broker/retire/lane.rs`).
pub(super) fn run_checkout_retirement_lane_process(parsed: Parsed) -> Result<(), UsageError> {
    // The same invocation checks as the worker entry, before anything opens.
    validate_artifact_sweep_worker_invocation(
        std::env::var(crate::gc::ARTIFACT_SWEEP_WORKER_ENV)
            .ok()
            .as_deref(),
        parsed.read_only_snapshot,
        parsed.positional.len(),
        artifact_worker_test_or_build_environment(),
    )?;
    let requested_root = std::fs::canonicalize(&parsed.positional[1]).map_err(|error| {
        UsageError::Message(format!(
            "cannot resolve the checkout retirement repository: {error}"
        ))
    })?;
    let discovered = crate::GitRepo::discover(&requested_root)?;
    let repository_root = std::fs::canonicalize(discovered.main_root()?)?;
    if repository_root != requested_root {
        return Err(UsageError::Message(
            "the checkout retirement repository does not match its main checkout".into(),
        ));
    }
    if crate::host_state::path_is_ephemeral(&repository_root)
        || !crate::gc::artifact_worker_runtime_is_aligned()
    {
        return Err(UsageError::Message(
            "the checkout retirement runtime or repository is not eligible".into(),
        ));
    }
    let Some((host_dir, _)) = crate::host_state::resolve_host_state_dir() else {
        return Err(UsageError::Message(
            "the checkout retirement lane needs the host state directory".into(),
        ));
    };
    let priority = crate::gc::raise_retirement_lane_priority();
    crate::phase_telemetry::attach(
        "checkout_retirement_lane_priority",
        serde_json::json!({
            "io_policy": crate::gc::current_io_policy(),
            "requested": priority.io_policy,
            "darwin_bg_cleared": priority.darwin_bg_cleared,
            "cpu_niced": priority.cpu_niced,
        }),
    );
    // No unrelated startup GC maintenance: this process only retires.
    let Ok(_permit) = crate::gc::coordination::auxiliary("retirement.lock") else {
        return Ok(());
    };
    let _scope = crate::phase_telemetry::git_caller("retirement");
    let mut broker = Broker::open_for_cleanup_resolve(&repository_root)?;
    broker.run_checkout_retirement_lane_process(
        &host_dir,
        crate::checkout_trash::sample_host_pressure,
    );
    Ok(())
}

/// The refusal of `gc trash drain` while another lane is live.
pub(super) const GC_TRASH_DRAIN_LANE_BUSY: &str = "another checkout trash catch-up lane is running on this host (a background worker's, or another `gc trash drain`); it is the one deleter allowed, so this run removed nothing. Try again once it ends.";
