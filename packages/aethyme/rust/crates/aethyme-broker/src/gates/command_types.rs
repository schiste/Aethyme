//! The context and outcome of one gate command.

use super::*;

/// Spawn one gate command (`sh -c`, own process group, output to log),
/// maintaining the pidfile for cancellation. Returns the exit code.
pub(super) struct GateCommandContext<'a> {
    pub(super) cwd: &'a Path,
    pub(super) comparison_base: Option<&'a str>,
    /// Free bytes on `cwd`'s filesystem, measured once by the caller: the
    /// headroom check refuses on it and the gate result records it.
    pub(super) available_bytes: Option<u64>,
    pub(super) available_inodes: Option<u64>,
    /// Written into the log header so the log carries its own load context.
    pub(super) environment: &'a GateEnvironment,
    pub(super) log_path: &'a Path,
    pub(super) run_dir: &'a Path,
    pub(super) session_id: Option<i64>,
    pub(super) gate_name: &'a str,
    pub(super) content_gate_v1: bool,
    pub(super) tree: &'a str,
    pub(super) worker_id: &'a str,
    pub(super) owner_paths: &'a [String],
    /// Sanitized PATH shared by profile probes and the gate subprocess.
    pub(super) subprocess_path: Option<&'a std::ffi::OsStr>,
    pub(super) configured_timeout_seconds: Option<u64>,
    pub(super) timeout_seconds: Option<u64>,
    pub(super) absolute_deadline: Option<Instant>,
    pub(super) started: Instant,
    pub(super) progress: &'a dyn GateProgressSink,
    pub(super) resources: Option<&'a GateResourceRuntime>,
    pub(super) managed_cache: Option<&'a ManagedGateCacheRuntime>,
    /// Filled once the command's disposable broker database is prepared, so
    /// the caller can report it whatever the command then does.
    pub(super) broker_database: &'a std::cell::OnceCell<crate::GateBrokerDatabase>,
    /// Set immediately after spawn, including paths returning an I/O error.
    /// Zero means no command started. Tests not exercising finalization can
    /// omit the slot; the production caller always supplies it.
    pub(super) command_process_group: Option<&'a std::sync::atomic::AtomicI32>,
    /// The labels the command puts on what it starts (#287).
    pub(super) run_labels: &'a crate::gate_debris::GateRunLabels,
}

pub(super) struct GateCommandOutcome {
    pub(super) exit_code: Option<i32>,
    pub(super) timed_out: bool,
    pub(super) resource_error: Option<String>,
    pub(super) capture_error: Option<String>,
    pub(super) first_output_ms: Option<i64>,
    pub(super) output_bytes: u64,
}

pub(super) fn format_gate_timeout_diagnostic(
    configured_timeout_seconds: Option<u64>,
    effective_timeout_seconds: u64,
    environment: &GateEnvironment,
    load_at_timeout: Option<crate::gate_admission::LoadSample>,
) -> String {
    let load_at_start = environment
        .load_avg_1m_start
        .zip(environment.cpu_count)
        .filter(|(_, cpus)| *cpus > 0)
        .map(|(load_1m, cpus)| crate::gate_admission::LoadSample { load_1m, cpus });
    let start = load_at_start
        .map(crate::gate_admission::describe_load)
        .unwrap_or_else(|| "unavailable".into());
    let at_timeout = load_at_timeout
        .map(crate::gate_admission::describe_load)
        .unwrap_or_else(|| "unavailable".into());
    let scaled_from = configured_timeout_seconds
        .filter(|configured| *configured < effective_timeout_seconds)
        .map(|configured| format!(" (configured {configured}s, scaled from start load)"))
        .unwrap_or_default();

    format!(
        "aethyme gate timeout exceeded after {effective_timeout_seconds}s{scaled_from}; host load at start: {start}; host load at timeout: {at_timeout}\n"
    )
}
