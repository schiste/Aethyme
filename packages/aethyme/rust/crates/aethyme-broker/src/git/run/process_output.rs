//! Waiting for a child under its deadline.

use super::*;

pub(super) fn run_git_command_output(
    command: Command,
    args: &[&str],
    budget: Duration,
) -> Result<std::process::Output, GitError> {
    let output = run_git_process_output(command, args, budget)?;
    if !output.status.success() {
        return Err(GitError::Git {
            args: args.join(" "),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
        });
    }
    Ok(output)
}

/// Run Git within its ordinary timeout, or the remaining part of the
/// enclosing interactive inspection deadline. Unlike
/// [`run_git_command_output`], this preserves non-zero exit status for
/// commands where it is an expected answer (such as `merge-base --is-ancestor`).
pub(in super::super) fn run_git_process_output(
    mut command: Command,
    args: &[&str],
    budget: Duration,
) -> Result<std::process::Output, GitError> {
    prepare_git_child_io(&mut command);
    let per_call = budget;
    let budget = match active_git_deadline() {
        Some(deadline) => {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                note_git_timeout();
                return Err(GitError::timed_out_before_start(
                    args.join(" "),
                    command.get_current_dir(),
                    Duration::ZERO,
                ));
            }
            budget.min(remaining)
        }
        None => budget,
    };
    let started = Instant::now();
    // A transfer leaves children that keep writing after Git itself is
    // killed (`index-pack` for a fetch, `pack-objects` and the remote helper
    // for a push): at the deadline its whole process group is stopped.
    let output = if git_subcommand_transfers(args) {
        crate::bounded_output::output_within_own_group(&mut command, budget)
    } else {
        crate::bounded_output::output_within(&mut command, budget)
    }
    .map_err(|source| GitError::Spawn {
        args: args.join(" "),
        source,
    })?;
    let Some(output) = output else {
        note_git_timeout();
        return Err(GitError::timed_out_running(
            args.join(" "),
            command.get_current_dir(),
            started,
            outer_deadline_bounds(started, per_call),
            budget,
        ));
    };
    Ok(output)
}

#[cfg(unix)]
pub(in super::super) fn run_git_process_output_in_owned_group(
    mut command: Command,
    args: &[&str],
    budget: Duration,
    writers_quiescent: &mut bool,
) -> Result<std::process::Output, GitError> {
    prepare_git_child_io(&mut command);
    let per_call = budget;
    let budget = match active_git_deadline() {
        Some(deadline) => {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                note_git_timeout();
                return Err(GitError::timed_out_before_start(
                    args.join(" "),
                    command.get_current_dir(),
                    Duration::ZERO,
                ));
            }
            budget.min(remaining)
        }
        None => budget,
    };
    let deadline = Instant::now()
        .checked_add(budget)
        .ok_or_else(|| GitError::Spawn {
            args: args.join(" "),
            source: std::io::Error::other("git process-group deadline overflow"),
        })?;
    *writers_quiescent = false;
    let started = Instant::now();
    let output = crate::bounded_output::output_limited_in_owned_group(
        &mut command,
        budget,
        MAX_WORKING_TREE_HASH_OUTPUT_BYTES,
    )
    .map_err(|source| GitError::Spawn {
        args: args.join(" "),
        source,
    })?;
    // Every LimitedOutput variant from this runner has verified owned-group
    // cleanup, including deadline and output-cap failures. An I/O or cleanup
    // error returned above leaves the proof false.
    *writers_quiescent = true;
    match output {
        crate::bounded_output::LimitedOutput::Completed(output) if Instant::now() < deadline => {
            Ok(output)
        }
        crate::bounded_output::LimitedOutput::Completed(_)
        | crate::bounded_output::LimitedOutput::Deadline => {
            note_git_timeout();
            Err(GitError::timed_out_running(
                args.join(" "),
                command.get_current_dir(),
                started,
                outer_deadline_bounds(started, per_call),
                budget,
            ))
        }
        crate::bounded_output::LimitedOutput::OutputLimit => Err(GitError::UntrustedOutput {
            detail: format!(
                "git {} exceeded the private-index hash output cap of {} bytes per stream",
                args.join(" "),
                MAX_WORKING_TREE_HASH_OUTPUT_BYTES
            ),
        }),
    }
}
