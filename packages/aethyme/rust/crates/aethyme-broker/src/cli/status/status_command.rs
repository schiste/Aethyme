//! `broker status`.

use super::*;

mod compact;
mod documents;
mod preflight;
mod session;

/// What every view needs about how this command was opened.
struct StatusClock {
    form: StatusForm,
    gc_service_may_repair: bool,
    opened: std::time::Instant,
    open_ms: u64,
}

/// `broker status`.
pub(in super::super) fn run_status(parsed: Parsed) -> Result<(), UsageError> {
    let preflight = crate::phase_telemetry::span("status_preflight_validation");
    // Status reports and never decides, so it may reuse changed-path answers.
    crate::worktree_watch::allow_reuse_for_this_command();
    preflight::check_status_flags(&parsed)?;
    let form = StatusForm::of(&parsed);
    drop(preflight);
    let opened = std::time::Instant::now();
    // Compact is the default for text and JSON alike; only `--full` and
    // `--refresh` build the full `StatusView`.
    let routine = form != StatusForm::Full;
    // Routine status opens a read-only snapshot by design (it must not touch
    // broker storage or mark advisories delivered), and it is the form agents
    // run, so it still checks the scheduled GC service and may start its one
    // background rebind. That child writes the service's own receipt, its
    // command outcome event (through an open that never migrates) and a
    // metrics line; `gc service` surfaces no session advisories and renews
    // or downgrades no task lease. A read-only snapshot that is not merely
    // routine (a compatibility read-only open, when the broker database is
    // newer than this binary) keeps the check strictly read-only: classify,
    // count and advise.
    let gc_service_may_repair = crate::cli::gc_service_may_repair(&parsed);
    let broker_open = crate::phase_telemetry::span("status_broker_open");
    let mut broker = if routine {
        let cwd = std::env::current_dir()
            .map_err(|error| UsageError::Message(format!("cannot resolve cwd: {error}")))?;
        Broker::open_status_snapshot(&cwd)?
    } else {
        open_broker(parsed.read_only_snapshot)?
    };
    drop(broker_open);
    let open_ms = opened.elapsed().as_millis() as u64;
    let session_id = if form == StatusForm::Compact && parsed.session.is_none() {
        let _span = crate::phase_telemetry::span("status_session_lookup");
        let cwd = std::env::current_dir()
            .map_err(|error| UsageError::Message(format!("cannot resolve cwd: {error}")))?;
        let checkout = crate::GitRepo::discover(&cwd)
            .map_err(|error| UsageError::Message(format!("cannot resolve checkout: {error}")))?;
        broker
            .store_ref()
            .session_for_worktree(checkout.root().to_string_lossy().as_ref())?
            .map(|session| session.id)
    } else {
        parsed.session
    };
    let clock = StatusClock {
        form,
        gc_service_may_repair,
        opened,
        open_ms,
    };
    if let Some(session_id) = session_id {
        return session::run_session_view(&parsed, &mut broker, session_id, &clock);
    }
    if form == StatusForm::Compact {
        return compact::run_compact(&parsed, broker, &clock);
    }
    // The mandated first step of every session, so its cost is a tax
    // on every agent. `--summary` skips the per-session diff that
    // dominates it and prints only what that step is read for (#182).
    if form == StatusForm::Summary {
        return documents::run_summary(&parsed, &mut broker, &clock);
    }
    documents::run_full(&parsed, &mut broker, &clock)
}
