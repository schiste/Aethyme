//! Building the map for the tracked commit.

use super::*;

/// Build the map for the tracking ref's commit, when one is due.
///
/// Safe to run concurrently: the lane lock admits one builder per
/// repository, a second returns [`Outcome::Busy`]. The host-capacity grant is
/// one unit with a five second wait; without it the build is skipped and
/// planned again at the next request.
pub fn build(start: &Path, request: BuildRequest) -> Result<BuildReport, String> {
    let locator = locate(start)?;
    build_with(
        &locator,
        request,
        &mut |locator| acquire_capacity(locator).map(Some),
        true,
    )
}

/// [`build`] with the capacity grant and the priority drop injected.
pub(super) fn build_with(
    locator: &Locator,
    request: BuildRequest,
    capacity: &mut dyn FnMut(&Locator) -> Result<Option<CapacityHold>, String>,
    background: bool,
) -> Result<BuildReport, String> {
    let started = Instant::now();
    let _total = phase_telemetry::span("main_graph_build");
    std::fs::create_dir_all(&locator.root)
        .map_err(|error| format!("cannot create {}: {error}", locator.root.display()))?;

    let lock_file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(locator.root.join(LOCK_FILE))
        .map_err(|error| format!("cannot open the build lock: {error}"))?;
    let Some(_lane) = crate::file_lock::ExclusiveFileLock::try_acquire(lock_file)
        .map_err(|error| format!("cannot take the build lock: {error}"))?
    else {
        phase_telemetry::add("main_graph_build_busy", Duration::ZERO);
        return Ok(BuildReport::bare(Outcome::Busy, None, locator, started));
    };

    // Plan under the lock: another lane may just have finished.
    let now = crate::clock::epoch_ms();
    match plan(locator, now, request.force) {
        Decision::Build => {}
        Decision::UpToDate => {
            return Ok(BuildReport::bare(Outcome::UpToDate, None, locator, started));
        }
        Decision::Throttled => {
            phase_telemetry::add("main_graph_build_throttled", Duration::ZERO);
            return Ok(BuildReport::bare(
                Outcome::Throttled,
                None,
                locator,
                started,
            ));
        }
        Decision::Backoff => {
            phase_telemetry::add("main_graph_build_backoff", Duration::ZERO);
            return Ok(BuildReport::bare(Outcome::Backoff, None, locator, started));
        }
        Decision::NoTrackingRef => {
            return Ok(BuildReport::bare(
                Outcome::NoTrackingRef,
                Some("the repository has no fetched default branch".into()),
                locator,
                started,
            ));
        }
    }
    let Some((tracking_ref, commit)) = tracking(&locator.repo) else {
        return Ok(BuildReport::bare(
            Outcome::NoTrackingRef,
            None,
            locator,
            started,
        ));
    };

    let mut state = load_state(&locator.root);
    let grant = match capacity(locator) {
        Ok(grant) => grant,
        Err(reason) => {
            phase_telemetry::add("main_graph_build_capacity_skipped", Duration::ZERO);
            // A skip is not a failure: the request stays and the next tick plans again.
            state.last_skip = Some(reason.clone());
            save_state(&locator.root, &state);
            return Ok(BuildReport::bare(
                Outcome::SkippedCapacity,
                Some(reason),
                locator,
                started,
            ));
        }
    };

    if background {
        // The macOS background band throttles every disk read, page-ins of
        // this program included: on a busy disk a two-file build did not
        // finish in 30 minutes, with one build unit held throughout. Keep
        // ordinary disk priority there and yield CPU only.
        if cfg!(target_os = "macos") {
            crate::gc::background_priority::raise_for_retirement_lane();
        } else {
            crate::gc::background_priority::lower_current_process();
        }
    }
    state.last_attempt_ms = crate::clock::epoch_ms();
    record_attempt(&locator.root, &state);
    let result = build_generation(locator, &tracking_ref, &commit, request, started);
    if let Some(grant) = grant {
        release_capacity(grant);
    }

    match result {
        Ok(report) => {
            state.failures = 0;
            state.last_error = None;
            state.last_skip = None;
            state.next_attempt_ms = 0;
            state.last_success_ms = crate::clock::epoch_ms();
            save_state(&locator.root, &state);
            Ok(report)
        }
        Err(error) => {
            phase_telemetry::add("main_graph_build_failed", Duration::ZERO);
            state.failures = state.failures.saturating_add(1);
            let shift = state.failures.saturating_sub(1).min(10);
            let backoff = BASE_BACKOFF.saturating_mul(1 << shift).min(MAX_BACKOFF);
            state.next_attempt_ms = crate::clock::epoch_ms().saturating_add(ms_i64(backoff));
            state.last_error = Some(error.clone());
            save_state(&locator.root, &state);
            let mut report = BuildReport::bare(Outcome::Failed, Some(error), locator, started);
            report.commit = Some(commit);
            Ok(report)
        }
    }
}
