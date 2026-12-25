//! Running Git for a removal proof.

use super::*;

#[cfg(unix)]
fn capture_proof_git(
    command: &mut std::process::Command,
    budget: Duration,
    limit: usize,
    matched: &mut dyn FnMut(&[u8]) -> bool,
) -> std::io::Result<crate::bounded_output::OwnedGroupEnd> {
    crate::bounded_output::output_limited_in_owned_group_until_matched(
        command, budget, limit, matched,
    )
}

#[cfg(not(unix))]
fn capture_proof_git(
    command: &mut std::process::Command,
    budget: Duration,
    limit: usize,
    _matched: &mut dyn FnMut(&[u8]) -> bool,
) -> std::io::Result<crate::bounded_output::OwnedGroupEnd> {
    crate::bounded_output::output_limited(command, budget, limit)
        .map(crate::bounded_output::OwnedGroupEnd::Output)
}

/// One proof-3 Git listing (`status`, `rev-parse`, `stash list`,
/// `ls-files`). It runs in a process group of its own, stops at the
/// thread's active Git deadline ([`crate::git::limit_git_until`]; the
/// spawn-lock wait counts against it), is timed as `subprocess_git`, and
/// fails rather than answers when stopped: every caller treats a failed
/// listing as keep. A stopped listing takes its whole group with it, so a
/// submodule `git status` it started is not left running. `matched` may end
/// it early, once the stdout printed so far holds what the caller needs.
pub(super) fn run_proof_git(
    dir: &Path,
    args: &[&str],
    matched: &mut dyn FnMut(&[u8]) -> bool,
) -> Result<ProofListing, String> {
    use crate::bounded_output::{LimitedOutput, OwnedGroupEnd};
    let budget = proof_git_budget();
    if budget.is_zero() {
        crate::phase_telemetry::add("proof_git_deadline_before_start", Duration::ZERO);
        return Err(format!(
            "git {}: the time budget ran out before it started",
            args.join(" ")
        ));
    }
    let limit = proof_git_output_limit();
    let mut command = proof_git_command(dir, args);
    crate::git::prepare_git_child_io(&mut command);
    match capture_proof_git(&mut command, budget, limit, matched) {
        Ok(OwnedGroupEnd::Output(LimitedOutput::Completed(output))) => {
            if output.status.success() {
                Ok(ProofListing::Complete(
                    String::from_utf8_lossy(&output.stdout).into_owned(),
                ))
            } else {
                Err(format!(
                    "git {} failed: {}",
                    args.join(" "),
                    String::from_utf8_lossy(&output.stderr).trim()
                ))
            }
        }
        Ok(OwnedGroupEnd::Matched(stdout)) => {
            crate::phase_telemetry::add("proof_git_stopped_at_first_record", Duration::ZERO);
            Ok(ProofListing::Matched(
                String::from_utf8_lossy(&stdout).into_owned(),
            ))
        }
        Ok(OwnedGroupEnd::Output(LimitedOutput::Deadline) | OwnedGroupEnd::Stopped) => {
            crate::phase_telemetry::value("proof_git_stopped_at_deadline", budget);
            Err(format!(
                "git {}: stopped at its time budget",
                args.join(" ")
            ))
        }
        Ok(OwnedGroupEnd::Output(LimitedOutput::OutputLimit)) => {
            crate::phase_telemetry::add("proof_git_output_limit", Duration::ZERO);
            Err(format!(
                "git {}: output exceeded {limit} bytes",
                args.join(" ")
            ))
        }
        Err(error) => Err(format!("git {}: {error}", args.join(" "))),
    }
}

/// [`run_proof_git`] for the whole listing.
pub(super) fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    match run_proof_git(dir, args, &mut |_: &[u8]| false)? {
        ProofListing::Complete(listing) | ProofListing::Matched(listing) => Ok(listing),
    }
}
