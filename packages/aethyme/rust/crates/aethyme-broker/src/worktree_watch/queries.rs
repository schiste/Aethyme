//! The changed files of a checkout, reused when nothing moved.

use super::*;

/// `checkout.changed_files(base)`, reusing the previous answer when the
/// watcher shows the worktree unchanged and this command allowed reuse.
pub(crate) fn changed_files(checkout: &GitRepo, base: &str) -> Result<Vec<String>, GitError> {
    changed_files_with(checkout, base, REUSE_ALLOWED.load(Ordering::Relaxed))
}

/// [`changed_files`] for another session than the one a deciding command
/// acts for: its changed paths only feed overlap reports, which never
/// refuse anything, so its answer may be reused (within the watcher's
/// publication window) even when this command decides. The acting
/// session's own scan always asks Git.
pub(crate) fn changed_files_for_peer(
    checkout: &GitRepo,
    base: &str,
) -> Result<Vec<String>, GitError> {
    if !REUSE_ALLOWED.load(Ordering::Relaxed) {
        count("changed_files_peer_reuse");
    }
    changed_files_with(checkout, base, true)
}

fn changed_files_with(
    checkout: &GitRepo,
    base: &str,
    reuse_allowed: bool,
) -> Result<Vec<String>, GitError> {
    let switched_off = std::env::var_os(SWITCH_ENV).is_some_and(|value| value == "off");
    if switched_off {
        count("changed_files_reuse_switched_off");
        return checkout.changed_files(base);
    }
    if !reuse_allowed {
        count("changed_files_reuse_not_allowed");
        return checkout.changed_files(base);
    }
    let Some(directory) = directory() else {
        count("changed_files_reuse_no_host_state");
        return checkout.changed_files(base);
    };
    let (files, source) = changed_files_in(&directory, checkout, base)?;
    if source == Source::Git && !crate::host_state::host_state_dir_is_explicit() {
        imp::request_supervisor();
    }
    Ok(files)
}

/// [`changed_files`] against an explicit watch directory.
pub(crate) fn changed_files_in(
    directory: &Path,
    checkout: &GitRepo,
    base: &str,
) -> Result<(Vec<String>, Source), GitError> {
    let before = imp::observe(directory, checkout.root(), base);
    let reused = before
        .as_ref()
        .map_err(|miss| *miss)
        .and_then(|observed| imp::read_answer(directory, observed));
    match reused {
        Ok(files) => {
            count("changed_files_reused");
            return Ok((files, Source::Reused));
        }
        Err(miss) => count(miss.counter()),
    }
    let before = before.ok();
    // The claim must land before Git runs: the watcher moves the counter on
    // a later change only if it finds the claim, and a change it saw before
    // the claim landed is one Git sees too. No claim, no stored answer.
    let claimed = before
        .as_ref()
        .is_some_and(|observed| imp::claim(directory, observed));
    if before.is_some() && !claimed {
        count("changed_files_claim_failed");
    }
    let files = {
        let _span = crate::phase_telemetry::span("changed_files_asked_git");
        checkout.changed_files(base)?
    };
    if let Some(observed) = before
        && claimed
    {
        imp::write_answer(directory, &observed, &files);
    }
    Ok((files, Source::Git))
}
