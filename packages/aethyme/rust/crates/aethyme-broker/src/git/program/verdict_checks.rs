//! Reporting a refused verdict and comparing a cached one with a fresh one.

use super::*;

/// For loops that delete on Git evidence and report per-run failures: `true`
/// when the verdict is confirmed, else the refusal is recorded and nothing in
/// the loop may run.
pub(crate) fn fresh_git_verdict_or_report(failures: &mut Vec<String>) -> bool {
    match ensure_fresh_git_verdict() {
        Ok(()) => true,
        Err(error) => {
            failures.push(format!("nothing removed: {error}"));
            false
        }
    }
}

/// `Ok` when a fresh resolution accepts the same program the cached one did.
pub(in super::super) fn confirm_cached_verdict(
    cached: &GitProgram,
    fresh: &GitProgram,
) -> Result<(), String> {
    match (&cached.trust, &fresh.trust) {
        (
            GitOutputTrust::Undecorated { resolved: was, .. },
            GitOutputTrust::Undecorated { resolved: now, .. },
        ) if was == now => Ok(()),
        (
            GitOutputTrust::Undecorated { resolved: was, .. },
            GitOutputTrust::Undecorated { resolved: now, .. },
        ) => Err(format!(
            "this process trusted {} from the git probe cache, but a fresh probe now selects {}; \
             refusing to discard work on the cached verdict, rerun the command",
            was.display(),
            now.display()
        )),
        (
            GitOutputTrust::Undecorated { resolved: was, .. },
            GitOutputTrust::Decorated { detail },
        )
        | (
            GitOutputTrust::Undecorated { resolved: was, .. },
            GitOutputTrust::Indeterminate { detail },
        ) => Err(format!(
            "this process trusted {} from the git probe cache, but a fresh probe no longer \
             accepts it ({detail}); refusing to discard work on the cached verdict",
            was.display()
        )),
        // A cached verdict is only ever an acceptance.
        _ => Ok(()),
    }
}

/// What `aethyme certify` reports about git output, from the same probe the
/// dirtiness predicates consult -- so the diagnostic and the refusal can
/// never disagree about the same machine.
pub fn git_output_trust() -> &'static GitOutputTrust {
    &git_program().trust
}
