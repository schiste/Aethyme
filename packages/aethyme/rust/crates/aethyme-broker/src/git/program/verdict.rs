//! The process-wide verdict and its fresh confirmation.

use super::*;

pub(in super::super) fn git_program() -> &'static GitProgram {
    GIT_PROGRAM.get_or_init(resolve_git_program)
}

/// Make this process resolve its Git program with a probe of its own rather
/// than the per-user cache. For commands that can delete or discard work
/// (`finish`, `close`, `cleanup`, `gc`, `reclaim`, `storage`, `worktrees` and
/// the detached GC worker), called before their first Git command. If Git was already
/// resolved from the cache, the next [`ensure_fresh_git_verdict`] re-proves
/// it, so calling this late is never weaker, only slower.
pub fn require_fresh_git_probe() {
    FRESH_GIT_PROBE_REQUIRED.store(true, Ordering::SeqCst);
}

/// Refuse unless the Git program this process uses was accepted by a probe
/// this process ran.
///
/// Every deletion primitive calls this -- the pinned tree removal
/// (`gc::tree_removal`), `removal::remove_tree`, `git worktree remove` and
/// branch-ref deletion -- as does `paths_equal` (the evidence for discarding a
/// superseded promotion), so a new deleter cannot forget it. It is a
/// no-op when the verdict was probed fresh (always, for the commands that call
/// [`require_fresh_git_probe`]); after a cache hit it re-runs the whole
/// resolution once per process, refreshes or drops the cache entry, and
/// refuses if the program in use is no longer the one an honest probe picks.
/// This is the line that keeps a wrapper whose behaviour changed without its
/// file changing from ever authorising a deletion through a cached verdict.
pub(crate) fn ensure_fresh_git_verdict() -> Result<(), GitError> {
    #[cfg(test)]
    if let Some(result) = test_cached_verdict::confirm() {
        return result.map_err(|detail| GitError::UntrustedOutput { detail });
    }
    let program = git_program();
    if !program.verdict_from_cache {
        return Ok(());
    }
    FRESH_GIT_CONFIRMATION
        .get_or_init(|| {
            crate::phase_telemetry::add("git_probe_fresh_forced", Duration::ZERO);
            let fresh = resolve_git_program_with(
                &path_candidates("git"),
                std::env::var_os("PATH").as_deref(),
                &crate::git_probe_cache::CacheLocation::for_process(),
                true,
                porcelain_probe,
            );
            confirm_cached_verdict(program, &fresh)
        })
        .clone()
        .map_err(|detail| GitError::UntrustedOutput { detail })
}

/// [`ensure_fresh_git_verdict`] for deletion primitives that speak `io`.
pub(crate) fn ensure_fresh_git_verdict_io() -> std::io::Result<()> {
    ensure_fresh_git_verdict().map_err(std::io::Error::other)
}
