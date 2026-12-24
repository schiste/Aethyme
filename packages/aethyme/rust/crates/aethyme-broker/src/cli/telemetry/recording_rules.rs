//! Which invocations write a timing line.

/// Whether this invocation should contribute command-latency telemetry.
/// Report-only commands stay telemetry-free; variants that mutate broker,
/// repository, or installation state remain observable.
/// Whether the operator opted into measuring read-only command output.
///
/// Off by default so inspection stays side-effect free. `AETHYME_MEASURE_OUTPUT`
/// is read per invocation rather than cached, so enabling it needs no restart of
/// anything and a wrapper can scope it to a single command.
pub(crate) fn output_measurement_opted_in() -> bool {
    std::env::var_os("AETHYME_MEASURE_OUTPUT")
        .map(|value| {
            let value = value.to_string_lossy().to_ascii_lowercase();
            !matches!(value.as_str(), "" | "0" | "false" | "no" | "off")
        })
        .unwrap_or(false)
}

pub(in super::super) fn command_records_metric(args: &[String]) -> bool {
    if super::super::routine_status(args) {
        return false;
    }
    match args.first().map(String::as_str) {
        // Quick-test owns a temporary repository that is removed before the
        // dispatcher records telemetry; there is no durable repository target.
        Some("quick-test") => false,
        // `insights` reads the same history `metrics` accounts for. Polling it
        // from cron must not write a telemetry line, or the report would be one
        // of the things it reports on.
        Some(
            "certify" | "readiness" | "queue" | "metrics" | "insights" | "handoff" | "exec-status"
            | "worktree-root" | "worktrees" | "owners",
        ) => false,
        Some("advisories") => matches!(args.get(1).map(String::as_str), Some("ack" | "suppress")),
        Some("exposures") => args.get(1).map(String::as_str) == Some("apply"),
        // A plan stays telemetry-free like every other read view.
        Some("main-checkout") => args.iter().any(|arg| arg == "--apply"),
        // A status read stays quiet; a build is the lane, and its own row is
        // how the build's time is attributed (see cross-process-consumers.md).
        Some("main-graph") => args.get(1).map(String::as_str) != Some("status"),
        // Every proof verb records its row: plan, check and stats are cheap,
        // and the row is how the lane's own cost is measured.
        Some("proof") => true,
        Some("report") => args.get(1).map(String::as_str) == Some("file"),
        Some("quality-report") => args.get(1).map(String::as_str) != Some("plan"),
        Some("issues" | "outcomes") => true,
        // Read views stay side-effect free, and background watch polls stay
        // quiet unless an operator opts into detailed measurement.
        Some("watch") => match args.get(2).map(String::as_str) {
            Some("start" | "pause" | "resume" | "stop" | "ack") => true,
            Some("monitoring" | "service") => {
                matches!(
                    args.get(3).map(String::as_str),
                    Some("activate" | "deactivate" | "install")
                )
            }
            _ => false,
        },
        Some("external-events") => matches!(
            args.get(1).map(String::as_str),
            Some("ingest" | "reconcile")
        ),
        Some("review") => !matches!(args.get(1).map(String::as_str), Some("show")),
        Some("checkpoint") => args.get(1).map(String::as_str) == Some("apply"),
        // The detached artifact worker writes one phase-timing line per run,
        // so its removal slices leave timing evidence.
        // The trash catch-up lane process and the operator's `gc trash
        // drain` record their lane (`checkout_trash_catchup`) and drains.
        Some("gc") => match args.get(1).map(String::as_str) {
            Some(
                "apply"
                | "sweep"
                | "__continue-artifacts"
                | "__check-due"
                | "__trash-catchup"
                | "__retire-lane",
            ) => true,
            Some("trash") => args.get(2).map(String::as_str) == Some("drain"),
            _ => false,
        },
        // A reclaim plan is an observation and writes no outcome event; it
        // records its timing line by attaching phase details once it has run,
        // so a refused selector still leaves no telemetry behind. An apply
        // removes directories, so like `gc apply` it writes an outcome event
        // and a `reclaim.apply` row on every run, refusals included; once it
        // has scanned, the row carries its phase timings and counts.
        Some("reclaim") => args.get(1).map(String::as_str) == Some("apply"),
        Some("storage") => match args.get(1).map(String::as_str) {
            Some("apply") => true,
            Some("attribute") => args.iter().any(|arg| arg == "--apply"),
            Some("identity") => args.get(2).map(String::as_str) == Some("apply"),
            _ => false,
        },
        Some("representation") => args.get(1).map(String::as_str) == Some("record"),
        Some("operations") => args.get(1).map(String::as_str) == Some("reconcile"),
        Some("merge-chain") => !args.iter().any(|arg| arg == "--dry-run"),
        Some("git" | "gh") => {
            let command = args
                .iter()
                .position(|arg| arg == "--")
                .map(|index| &args[index + 1..])
                .unwrap_or(&[]);
            let effect = if args.first().map(String::as_str) == Some("git") {
                crate::classify_git(command)
            } else {
                crate::classify_gh(command)
            };
            effect != Some(crate::OperationEffect::Read)
        }
        Some("hooks") => !matches!(args.get(1).map(String::as_str), Some("status" | "snippet")),
        Some("leases") => !matches!(
            args.get(1).map(String::as_str),
            Some("plan" | "export" | "explain")
        ),
        Some("ownership") => matches!(args.get(1).map(String::as_str), Some("claim" | "release")),
        Some("console") => args.get(1).map(String::as_str) == Some("run"),
        Some("resources") => !matches!(
            args.get(1).map(String::as_str),
            Some("plan" | "explain" | "list")
        ),
        Some("events") => args.get(1).map(String::as_str) == Some("prune"),
        Some("gates") => match args.get(1).map(String::as_str) {
            Some("affected") => true,
            Some("validate" | "manifest" | "scope" | "semantic") => false,
            Some("doctor") => args.iter().any(|arg| arg == "--probe"),
            _ => true,
        },
        Some("doctor") => {
            args.get(1).map(String::as_str) == Some("apply")
                || args.iter().any(|arg| arg == "--fix-version")
        }
        Some("trust") => args.get(1).map(String::as_str) != Some("status"),
        Some("blockers") => false,
        // Listing the outbox is a read; claims, dispatches and completions
        // change it.
        Some("deliveries") => args.get(1).map(String::as_str) != Some("list"),
        // A push plan reads the remote and changes nothing.
        Some("push") => !args.iter().any(|arg| arg == "--plan"),
        _ => true,
    }
}

/// Decide whether this invocation writes a timing line. A GC plan is a
/// special case: its candidate set may rewrite this same metrics file, so
/// recording the plan afterward would invalidate the digest it just produced.
pub(in super::super) fn command_metric_enabled(
    args: &[String],
    opted_in: bool,
    has_details: bool,
) -> bool {
    // Explicit output measurement cannot make this temporary smoke command
    // write telemetry into the unrelated repository that invoked it.
    if args.first().map(String::as_str) == Some("quick-test") {
        return false;
    }
    if matches!(
        (
            args.first().map(String::as_str),
            args.get(1).map(String::as_str)
        ),
        (Some("gc"), Some("plan"))
    ) {
        return false;
    }
    // Every `status` call appends its row, routine compact status included:
    // identifying who polls status, and in which form, is what the row is
    // for. It is a log append, so routine status still writes no broker
    // state and no outcome event (`command_records_outcome` stays false).
    command_records_metric(args)
        || opted_in
        || has_details
        || args.first().map(String::as_str) == Some("status")
}
