//! The command outcome event.

use super::*;

/// Longest failure message kept with a `broker.command.failed` event. Enough
/// for an error and its first cause; the full text went to stderr.
pub(in super::super) const FAILURE_MESSAGE_MAX_CHARS: usize = 500;

/// `error` is the text the command printed as `Error: …`, when it printed
/// one. It is stored redacted and capped so a failure can be explained after
/// the terminal that showed it is gone.
pub(in super::super) fn record_command_outcome(args: &[String], exit: u8, error: Option<&str>) {
    let wrapped_command_failure = take_wrapped_command_failure();
    if !command_records_outcome(args) {
        return;
    }
    let Some(surface) = safe_command_surface(args) else {
        return;
    };
    let Ok(cwd) =
        METRIC_REPOSITORY.with(|path| path.borrow().clone().map_or_else(std::env::current_dir, Ok))
    else {
        return;
    };
    let Ok(repo) = crate::GitRepo::discover(&cwd) else {
        return;
    };
    let Ok(main_root) = repo.main_root() else {
        return;
    };
    // `open_current_in_repo`, not `open_in_repo`: this is a metric, and a
    // metric may not create a repository's broker state or migrate it. The
    // repository here came from the process working directory, which for a
    // spawned test binary is a checkout nobody asked this command to touch
    // (#163).
    let Ok(Some(mut store)) = crate::BrokerStore::open_current_in_repo(&main_root) else {
        return;
    };
    let session_id = metric_session().or_else(|| session_for_metric(args, &store, &repo));
    if let Some(id) = session_id {
        set_metric_session(id);
    }
    let command_surface = format!("broker.{surface}");
    let failure_class = (exit != 0).then_some(match args.first().map(String::as_str) {
        _ if wrapped_command_failure => crate::scoreboard::WRAPPED_COMMAND_FAILED,
        Some("submit") => "submission_failed",
        Some("repair") => "recovery_failed",
        Some("git" | "gh") => "coordinated_operation_failed",
        _ => "command_failed",
    });
    let message = (exit != 0)
        .then_some(error)
        .flatten()
        .and_then(|error| crate::text_redaction::failure_message(error, FAILURE_MESSAGE_MAX_CHARS));
    let payload = crate::events::broker_command_outcome_payload(
        &command_surface,
        exit,
        failure_class,
        None,
        None,
        message.as_deref(),
    );
    let kind = if exit == 0 {
        crate::events::BROKER_COMMAND_SUCCEEDED
    } else {
        crate::events::BROKER_COMMAND_FAILED
    };
    crate::warn_unrecorded(
        "record the command outcome event",
        store.append_event(kind, session_id, Some(&payload)),
    );
}
