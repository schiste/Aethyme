//! CLI failures and the next action each suggests.

use super::*;

/// A refused or failed command: what to print and how to exit.
#[derive(Debug)]
pub(crate) struct Failure {
    pub(super) code: String,
    pub(super) message: String,
    pub(super) next_action: Option<String>,
    pub(super) exit: u8,
}

impl Failure {
    pub(super) fn usage(message: impl Into<String>) -> Self {
        Self {
            code: "usage".into(),
            message: message.into(),
            next_action: Some("run `aethyme collab --help`".into()),
            exit: exit_status::USAGE,
        }
    }

    pub(super) fn refused(code: &str, message: impl Into<String>, next: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            next_action: Some(next.into()),
            exit: exit_status::REFUSED,
        }
    }

    /// A domain error: I/O and database failures are failures; everything
    /// else is a refusal, with the safe next action for its code.
    pub(super) fn domain(code: &str, message: String) -> Self {
        let exit = if matches!(
            code,
            "io" | "sqlite"
                | "git"
                | "state"
                | "archive"
                | "failed"
                | "injected"
                | "corrupt_receipt"
                | "corrupt_object"
                | "corrupt_state"
                | "archive_lock"
                | "missing_object"
        ) {
            exit_status::FAILED
        } else {
            exit_status::REFUSED
        };
        Self {
            code: code.into(),
            message,
            next_action: next_action_for(code).map(str::to_string),
            exit,
        }
    }
}

/// The safe next action for a refusal code.
pub(super) fn next_action_for(code: &str) -> Option<&'static str> {
    Some(match code {
        "overlaps_cleanup_root" => {
            "move the worktree container or host cache away from the host state directory, \
             as the message says, then run `aethyme collab status`"
        }
        "inside_git_worktree" | "ephemeral_repository" | "unavailable" => {
            "set AETHYME_HOST_STATE_DIR to a private directory outside every repository"
        }
        "insecure_permissions" => "chmod 700 the directory named, then run the command again",
        "foreign_root" => {
            "move the files named out of the collaboration root, or choose another \
             AETHYME_HOST_STATE_DIR"
        }
        "schema_too_new" => "upgrade Aethyme (`aethyme self-update`)",
        "project_mismatch" | "not_a_collaboration_database" => {
            "check [collaboration] project in .aethyme/config.toml; never rename or copy \
             project directories"
        }
        "archive_in_use" => {
            "wait for the capture, recovery or reader to finish, then run \
             `aethyme collab gc apply` again"
        }
        "blocked" => "resolve the blockers listed (often `aethyme collab capture recover`)",
        "unknown_plan" | "stale_plan" => {
            "run `aethyme collab gc plan` and confirm the digest it prints"
        }
        "unknown_operation" => "run `aethyme collab status` to list operations",
        "already_committed" => {
            "a committed capture is released by reclamation (`aethyme collab gc plan`), not \
             by abort"
        }
        "insufficient_space" => {
            "free disk space, or run `aethyme collab capture recover` and `aethyme collab gc \
             plan` to release reservations and reclaim expired data"
        }
        "invalid_grace" | "symlinked_path" => "inspect the collaboration root by hand",
        "budget_out_of_range" | "request_too_large" | "budget_too_small" => {
            "change the budget flags; `aethyme collab --help` lists their ranges"
        }
        "invalid_brief" => "fix the brief file; the message lists every problem",
        "not_retained" => "check the record ID with `aethyme collab capture receipt`",
        "not_initialized" => {
            "nothing is retained yet: an advisory or required `aethyme broker submit` \
             creates collaboration state"
        }
        "resolution_wave_refused" => {
            "inspect the latest target and wave, then use their exact request and version"
        }
        "file_too_large" => "pass a smaller file; the message gives the limit",
        _ => return None,
    })
}
