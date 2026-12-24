//! The passes the worker lane runs.

use super::*;

/// One background-worker pass: nothing while archiving is off; on a
/// default-on host, nothing until the first-run notice has been shown for
/// 24 hours (the returned report then names the gate and examined nothing);
/// otherwise one paced, budgeted, applied pass.
pub(crate) fn worker_pass<P: OpenFileProbe>(
    environment: &Environment,
    config: &TranscriptsConfig,
    probes: &mut Probes<'_, P>,
    hooks: &mut dyn Hooks,
    now_ms: i64,
) -> Result<RunReport, String> {
    let options = Options {
        apply: true,
        budget: Some(WORKER_RUN_BUDGET),
    };
    if config.archive {
        let state = first_run::read(&environment.host_dir);
        let gate = first_run::gate(config, &state, now_ms);
        if gate != Gate::Open {
            let mut report = RunReport::new(config, options.apply);
            report.first_run_gate = gate;
            return Ok(report);
        }
    }
    run_pass(environment, config, options, probes, hooks, now_ms)
}

/// Record that the owner archived by hand, which lifts the first-run wait
/// for the background worker too. Best effort: a failure only means the
/// worker keeps waiting out the notice.
pub(crate) fn acknowledge_manual_apply(environment: &Environment, now_ms: i64) -> Option<String> {
    first_run::acknowledge(&environment.host_dir, now_ms, "archive_apply").err()
}

/// The background worker's lane: [`worker_pass`] with the host's settings.
/// Runs only inside the detached worker, which has already lowered itself
/// to background CPU and I/O priority. Memory pressure does not pause it:
/// it holds one 1 MiB buffer at a time.
pub(crate) fn run_worker_lane() {
    if !matches!(
        std::env::var(crate::gc::ARTIFACT_SWEEP_WORKER_ENV).as_deref(),
        Ok("1")
    ) {
        return;
    }
    let Some((environment, config)) = super::super::host_settings() else {
        return;
    };
    if !config.archive {
        return;
    }
    let now_ms = super::super::now_ms();
    if !worker_pass_due(&environment.host_dir, now_ms) {
        crate::phase_telemetry::add("transcripts_worker_pass_not_due", Duration::ZERO);
        return;
    }
    let mut open_files = OpenFiles::new(SystemProbe, OPEN_LISTING_MAX_AGE);
    let mut agents = SystemAgents;
    let mut probes = Probes {
        open_files: &mut open_files,
        agents: &mut agents,
    };
    match worker_pass(environment, config, &mut probes, &mut NoHooks, now_ms) {
        Ok(report) => record_worker_pass(&environment.host_dir, &report, now_ms),
        Err(error) => {
            crate::warn_unrecorded("archive closed agent transcripts", Err::<(), _>(error));
        }
    }
}
