//! The command, limits and budget of a proof Git call.

use super::*;

pub(super) fn proof_git_command(dir: &Path, args: &[&str]) -> std::process::Command {
    #[cfg(test)]
    if let Some(script) = PROOF_GIT_PROGRAM_FOR_TEST.with(|cell| cell.borrow().clone()) {
        let mut command = std::process::Command::new("/bin/sh");
        command.arg(script).args(args).current_dir(dir);
        return command;
    }
    crate::git::readonly_listing_command(dir, args)
}

pub(super) fn proof_git_output_limit() -> usize {
    #[cfg(test)]
    if let Some(limit) = PROOF_GIT_OUTPUT_LIMIT_FOR_TEST.with(std::cell::Cell::get) {
        return limit;
    }
    PROOF_GIT_OUTPUT_LIMIT
}

/// How long a proof-3 listing may run: until the thread's active Git
/// deadline, never longer than the general Git limit
/// (`AETHYME_GIT_TIMEOUT_SECS`, ten minutes by default); zero once the
/// deadline has passed.
pub(super) fn proof_git_budget() -> Duration {
    match crate::git::active_git_deadline() {
        Some(deadline) if deadline <= Instant::now() => Duration::ZERO,
        _ => crate::git::git_timeout(),
    }
}

/// What one proof-3 listing printed.
pub(super) enum ProofListing {
    /// The whole listing.
    Complete(String),
    /// The listing up to the record the caller was looking for; the process
    /// group was stopped there.
    Matched(String),
}
