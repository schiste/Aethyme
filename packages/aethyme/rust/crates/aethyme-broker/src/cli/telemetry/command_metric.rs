//! Recording one command's cost.

use super::*;

pub(super) fn session_for_metric(
    args: &[String],
    store: &crate::BrokerStore,
    repo: &crate::GitRepo,
) -> Option<i64> {
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if arg == "--" {
            break;
        }
        if arg == "--session" {
            return args
                .next()?
                .parse::<i64>()
                .ok()
                .filter(|id| store.session(*id).is_ok());
        }
        if super::super::VALUE_FLAGS.contains(&arg.as_str()) {
            args.next();
        }
    }
    store
        .session_for_worktree(repo.root().to_string_lossy().as_ref())
        .ok()
        .flatten()
        .map(|session| session.id)
}

/// Record one command's cost. `output_bytes` counts stdout emitted through
/// `out!`; stderr is excluded because it carries diagnostics rather than the
/// payload an agent pays to read.
pub(in super::super) fn record_command_metric(
    args: &[String],
    exit: u8,
    started: std::time::Instant,
    ended: std::time::Instant,
    output_bytes: u64,
    spans: &crate::phase_telemetry::Recorder,
) {
    let session_id = METRIC_SESSION_ID.with(|slot| slot.take());
    let repository = METRIC_REPOSITORY.with(|path| path.take());
    let duration_ms = (ended - started).as_millis() as i64;
    let details = take_command_metric_details();
    let outcome_reason = take_outcome_reason();
    // Inspection commands are contractually side-effect free: the CLI documents
    // "never writes broker state or command telemetry" and `external_events_cli`
    // asserts the metrics file is byte-identical across them. That invariant
    // also hides the commands that dominate agent token cost, because reads are
    // the frequent, expensive ones. Measuring them is therefore opt-in: unset,
    // nothing changes; set, the operator has accepted that inspection now
    // writes one telemetry line.
    if !command_metric_enabled(args, output_measurement_opted_in(), details.is_some())
        && !slow_read_records_metric(args, ended - started)
    {
        return;
    }
    let Some(label) = safe_command_surface(args) else {
        return;
    };
    // Spans never decide whether a line is written: a read-only command stays
    // telemetry-free however much of its work was timed.
    let mut details = with_spans(details.unwrap_or_default(), spans);
    if let Some(reason) = outcome_reason {
        details.entry("outcome_reason").or_insert(reason.into());
    }
    if let Some(cpu) = process_cpu_ms() {
        details.entry("cpu_ms").or_insert(cpu);
    }
    let Ok(cwd) = repository.map_or_else(std::env::current_dir, Ok) else {
        return;
    };
    let Ok(repo) = crate::GitRepo::discover(&cwd) else {
        return;
    };
    let Ok(main_root) = repo.main_root() else {
        return;
    };
    let session_id = session_id.or_else(|| {
        let store = crate::BrokerStore::open_current_in_repo(&main_root)
            .ok()
            .flatten()?;
        session_for_metric(args, &store, &repo)
    });
    if args.first().is_some_and(|command| command == "hook") && session_id.is_none() {
        return;
    }
    append_command_metric(
        &main_root,
        &label,
        duration_ms,
        exit,
        output_bytes,
        session_id,
        spans.attribution(started, ended),
        details,
    );
}

#[allow(clippy::too_many_arguments)]
pub(super) fn append_command_metric(
    main_root: &std::path::Path,
    label: &str,
    duration_ms: i64,
    exit: u8,
    output_bytes: u64,
    session_id: Option<i64>,
    attribution: serde_json::Value,
    details: serde_json::Map<String, serde_json::Value>,
) {
    let line = command_metric_line(
        label,
        duration_ms,
        exit,
        output_bytes,
        session_id,
        attribution,
        details,
    );
    // Opt-in latency telemetry, not broker state: a command must never fail
    // or grow stderr noise because its own timing line could not be written.
    let Some(path) = command_metrics_path(main_root) else {
        return;
    };
    // Under the shared append lock, so a GC trim replacing this log can never
    // drop the row with the inode it replaces.
    crate::gc::metrics_trim::append_command_metric_line(main_root, &path, line.as_bytes());
}
