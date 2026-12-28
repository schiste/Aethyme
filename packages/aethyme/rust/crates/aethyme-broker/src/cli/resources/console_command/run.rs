//! `console run`: reserve the console, supervise the command, release.

use super::*;

/// What a supervised run records as it goes.
#[derive(Default)]
pub(super) struct ConsoleRunRecords {
    pub(super) marker_path: Option<PathBuf>,
    pub(super) phase_timings_ms: std::collections::BTreeMap<String, u128>,
}

pub(super) fn console_run(checkout: &ConsoleCheckout, parsed: &Parsed) -> Result<(), UsageError> {
    if parsed.exec_command.is_empty() {
        return Err(UsageError::Message(
            "console run requires -- <command> [args...]".into(),
        ));
    }
    let run_id = console_run_id();
    let Some(request) = crate::console_request_with_options(
        &checkout.config,
        &checkout.repository,
        &checkout.worktree_root,
        &run_id,
        Some(std::process::id()),
        parsed.allow_parallel,
    ) else {
        // Unmanaged reserves nothing, so there is nothing to supervise.
        // Running the command anyway keeps one spelling of "start the
        // console" working in every mode.
        return run_unmanaged_console(&parsed.exec_command, &checkout.worktree_root, parsed.json);
    };
    let wait = parsed
        .wait
        .as_deref()
        .map(parse_resource_duration)
        .transpose()?
        .unwrap_or_default();
    let mut coordinator = crate::HostResourceCoordinator::open_default()?;
    let mut records = ConsoleRunRecords::default();
    let report = supervise_console(
        &mut coordinator,
        checkout,
        parsed,
        &request,
        wait,
        &mut records,
    );
    let report = match report {
        Ok(report) => report,
        Err(error) => {
            return Err(console_run_failure(
                error,
                &checkout.repository,
                records.marker_path.as_deref(),
            )?);
        }
    };
    finish_console_run(&report, &records, parsed.json)
}

fn console_run_id() -> String {
    format!(
        "pid{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis()
    )
}

fn supervise_console(
    coordinator: &mut crate::HostResourceCoordinator,
    checkout: &ConsoleCheckout,
    parsed: &Parsed,
    request: &crate::HostResourceRequest,
    wait: std::time::Duration,
    records: &mut ConsoleRunRecords,
) -> Result<crate::HostResourceRunReport, crate::HostResourceRunError> {
    let json = parsed.json;
    let ConsoleRunRecords {
        marker_path,
        phase_timings_ms,
    } = records;
    coordinator.run_supervised_with_environment_observed(
        request,
        wait,
        &parsed.exec_command,
        parsed.cleanup_command.as_deref(),
        &checkout.worktree_root,
        |grant| publish_console_marker(grant, checkout, parsed.allow_parallel, json, marker_path),
        |message| print_console_run_event(message, &request.request_id, json),
        |phase, duration_ms| record_resource_run_phase(phase_timings_ms, phase, duration_ms),
    )
}
