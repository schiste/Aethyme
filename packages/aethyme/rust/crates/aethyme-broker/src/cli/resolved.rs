//! Running one resolved command and recording it.

use super::*;

pub(super) fn run_resolved_with_mode_inner(args: &[String], mode: CompatibilityMode) -> u8 {
    // Top-level aethyme init --help and aethyme certify --help use the
    // internal spelling because those are canonical top-level commands.
    if wants_help(args) {
        return match surface::help_text_for_internal_command(args) {
            Some(text) => {
                out!("{}", text.trim_end());
                0
            }
            None => report_dispatch_error(
                args,
                crate::exit_status::USAGE,
                "unknown internal broker command",
            ),
        };
    }
    if args.is_empty() {
        eprint!("{}", surface::public_help());
        return crate::exit_status::USAGE;
    }
    // Someone waits on this command: stale sessions it finds due are left to
    // the shared detached worker (see `ForegroundCommand`).
    let _foreground_command = crate::file_lock::ForegroundCommand::enter();
    let started = std::time::Instant::now();
    let command_output = crate::cli_output::snapshot();
    let spans = crate::phase_telemetry::Recorder::default();
    let _recording = crate::phase_telemetry::install(spans.clone());
    // Before anything touches a disk: launchd starts the scheduled GC tick
    // throttled, and the storage check and broker open below then wait on a
    // busy volume for tens of minutes. Only that tick is raised.
    let sweep_priority = crate::phase_telemetry::span("command_setup_sweep_priority");
    crate::gc::raise_scheduled_sweep_priority(args);
    drop(sweep_priority);
    // Names this process in broker-database write-lock holder records.
    let process_label = crate::phase_telemetry::span("command_setup_process_label");
    crate::db_busy::set_process_command(safe_command_surface(args));
    drop(process_label);
    // The opt-in host service has its own bounded parser and never opens a
    // repository, runs startup maintenance or fast-forwards a checkout.
    if args.first().map(String::as_str) == Some("service") {
        return service::run_service(&args[1..]);
    }
    let internal_hook = args.first().map(String::as_str) == Some("hooks")
        && matches!(
            args.get(1).map(String::as_str),
            Some("pre-commit" | "post-commit")
        );
    // A command killed by SIGINT, SIGTERM or SIGHUP still writes its metric
    // row, naming the span it was in, before dying of the signal.
    let interrupted_scope = {
        let _setup = crate::phase_telemetry::span("command_setup_interruption_monitor");
        (mode == CompatibilityMode::Normal && !internal_hook)
            .then(|| interrupted::enter(args, started, &spans))
            .flatten()
    };
    interrupted::test_hold();
    // O(1) storage check: a statvfs per root and a read of the ledger
    // summary. Starts the storage worker when a budget or floor is breached;
    // a command that needs space reclaims regenerable data first and refuses
    // only if the volume is still below its floor.
    let storage_check = crate::phase_telemetry::span("command_start_storage_check");
    let storage_refusal = crate::storage_ledger::check::command_start(args);
    drop(storage_check);
    if let Some(code) = storage_refusal {
        return code;
    }
    if command_can_discard_work(args) {
        crate::git::require_fresh_git_probe();
    }
    // Dispatched before the shared parser: the contract check is a CI/gate
    // entry point with its own flags (`--base`, `--pr-body`) and its own
    // exit-code contract (2 = bad invocation), and it deliberately records
    // no command metric — it runs on every submit and would swamp the
    // ledger with noise.
    if args.first().map(String::as_str) == Some("check-contract") {
        return crate::contract_check::run(&args[1..]);
    }
    // The recorder is installed above, so the attempt's phases reach this
    // command's metric line.
    maybe_fast_forward_main_checkout(args, &mode);
    // Only a refusal of this command may attach its structured action.
    crate::session_auto_close::clear_refusal_action();
    telemetry::clear_outcome_reason();
    let (code, record_outcome, error) = match run_inner(args, &mode) {
        Ok(()) => (0, true, None),
        Err(UsageError::Help) => {
            eprint!("{}", surface::public_help());
            (crate::exit_status::USAGE, false, None)
        }
        Err(UsageError::Message(message)) => {
            let code = report_command_error(
                args,
                crate::exit_status::FAILED,
                &message,
                crate::cli_output::output_attempted_since(command_output),
            );
            (code, true, Some(message))
        }
        Err(UsageError::Exit { message, code }) => {
            let code = report_command_error(
                args,
                code,
                &message,
                crate::cli_output::output_attempted_since(command_output),
            );
            (code, true, Some(message))
        }
        Err(UsageError::SilentExit(code)) => (code, true, None),
    };
    let code = {
        let _span = crate::phase_telemetry::span("command_output_exit_code");
        crate::cli_output::exit_code_after_output(command_output, code)
    };
    // The verdict is out. Repository knowledge may add context, never change it.
    crate::agent_hook::knowledge::settle(!crate::cli_output::failed_since(command_output));
    crate::agent_hook::knowledge::refusal::explain(code);
    // The command returned: from here a signal kills as it always did, so
    // the row is written once, below.
    {
        let _span = crate::phase_telemetry::span("command_interruption_monitor_stop");
        drop(interrupted_scope);
    }
    if mode == CompatibilityMode::Normal && !internal_hook && !idle_delivery_poll(code) {
        let ended = std::time::Instant::now();
        if record_outcome {
            record_command_outcome(args, code, error.as_deref());
        }
        record_command_metric(
            args,
            code,
            started,
            ended,
            crate::cli_output::emitted_bytes_since(command_output),
            &spans,
        );
    }
    code
}
