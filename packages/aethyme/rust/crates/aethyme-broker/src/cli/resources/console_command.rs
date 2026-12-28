//! `broker console`.

use super::*;

mod plan;
mod run;
mod run_marker;
mod run_outcome;
mod status;
mod status_text;

use plan::console_plan;
use run::ConsoleRunRecords;
use run::console_run;
use run_marker::print_console_run_event;
use run_marker::publish_console_marker;
use run_outcome::console_run_failure;
use run_outcome::finish_console_run;
use status::console_status;
use status_text::print_running_consoles;
use status_text::print_status_header;

/// What every console action reads before it dispatches.
struct ConsoleCheckout {
    config: crate::ConsoleConfig,
    repository: String,
    repo: crate::GitRepo,
    main_root: PathBuf,
    worktree_root: PathBuf,
    revision: crate::ConsoleRevision,
    identity: crate::ConsoleIdentity,
}

pub(in super::super) fn run_console(parsed: Parsed) -> Result<(), UsageError> {
    let action = parsed
        .positional
        .first()
        .map(String::as_str)
        .unwrap_or("status");
    let (config, repository, repo, main_root, worktree_root) = console_context()?;
    let revision = crate::console_revision(&repo)?;
    let identity = crate::console_identity(&config, &repository, &main_root, &worktree_root)
        .with_revision(&revision);
    let checkout = ConsoleCheckout {
        config,
        repository,
        repo,
        main_root,
        worktree_root,
        revision,
        identity,
    };
    match action {
        "status" | "list" => console_status(&checkout, parsed.json),
        "plan" => console_plan(&checkout, &parsed),
        "run" => console_run(&checkout, &parsed),
        "stop" => stop_console(&parsed, &checkout.repository),
        other => Err(UsageError::Message(format!(
            "unknown console action {other:?}; expected status, list, plan, run, or stop"
        ))),
    }
}
