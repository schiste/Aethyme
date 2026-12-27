//! Waiting for a child whose output is bounded.

use super::*;

/// Run a prepared Git command with an absolute deadline and per-stream output
/// cap. Nonzero status and stderr are returned to the caller; deadline or cap
/// failures never expose partial stdout.
pub(crate) fn run_git_process_output_limited(
    command: &mut Command,
    args: &[&str],
    deadline: Instant,
    max_output_bytes: usize,
) -> Result<std::process::Output, GitError> {
    prepare_git_child_io(command);
    let effective_deadline = active_git_deadline().map_or(deadline, |active| active.min(deadline));
    let remaining = effective_deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        note_git_timeout();
        return Err(GitError::timed_out_before_start(
            args.join(" "),
            command.get_current_dir(),
            remaining,
        ));
    }
    let budget = remaining.min(git_timeout());
    let started = Instant::now();
    match crate::bounded_output::output_limited(command, budget, max_output_bytes).map_err(
        |source| GitError::Spawn {
            args: args.join(" "),
            source,
        },
    )? {
        crate::bounded_output::LimitedOutput::Completed(output) => {
            if Instant::now() >= effective_deadline {
                note_git_timeout();
                Err(GitError::timed_out_running(
                    args.join(" "),
                    command.get_current_dir(),
                    started,
                    deadline_is_outer(effective_deadline),
                    budget,
                ))
            } else {
                Ok(output)
            }
        }
        crate::bounded_output::LimitedOutput::Deadline => {
            note_git_timeout();
            Err(GitError::timed_out_running(
                args.join(" "),
                command.get_current_dir(),
                started,
                deadline_is_outer(effective_deadline),
                budget,
            ))
        }
        crate::bounded_output::LimitedOutput::OutputLimit => Err(GitError::UntrustedOutput {
            detail: format!(
                "git {} exceeded the {max_output_bytes}-byte per-stream output limit",
                args.join(" "),
            ),
        }),
    }
}
