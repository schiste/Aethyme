//! The repository key of a managed cache.

use super::*;

/// Where a repository coordination key came from.
///
/// Both variants are stable across the worktrees of one repository. They
/// differ in what *else* they are stable across: an `origin` key names the
/// same repository from any clone on any machine, while the fallback names
/// one checkout on one machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RepositoryKeySource {
    Origin,
    MainCheckoutPath,
}

/// The coordination key for `repo`'s repository, and where it came from.
///
/// #170: resolved from the **main** checkout, never from the calling
/// worktree. Reading it from the caller gave every session its own
/// "repository", which silently turned a gate's `ExclusiveKey` pool into a
/// per-worktree no-op and made every worktree populate its own managed cache
/// from cold. Two configurations took that path:
///
/// - No `origin` at all, which #170 reports.
/// - A *relative* local-path `origin` such as `../upstream`, which
///   `parse_local_path` joins onto the resolving checkout's root. Linked
///   worktrees share the config but not the root, so they disagree for the
///   same reason. An absolute or network `origin` was always worktree-
///   independent and is unaffected.
pub(crate) fn repository_key(repo: &GitRepo) -> (String, RepositoryKeySource) {
    // Degrades to the calling checkout rather than failing: a key an
    // operator can still coordinate under beats a gate that cannot run. The
    // repository has to have become unreadable between discovery and here
    // for this to bind.
    let anchor = repo
        .main_root()
        .ok()
        .and_then(|root| GitRepo::discover(&root).ok());
    let anchor = anchor.as_ref().unwrap_or(repo);
    match anchor.resolve_remote_target("origin", None) {
        Ok(target) => (
            sha256_text(&target.coordination_key),
            RepositoryKeySource::Origin,
        ),
        // The main root's absolute path, not the bare directory name it used
        // to be: two unrelated origin-less repositories both called `app`
        // would otherwise share one key, one managed gate cache and one
        // exclusive pool -- and every non-UTF-8 name collided on the literal
        // `"repository"`. Host resources and managed caches are per-user
        // machine state, so a local path is exactly as durable as the things
        // it keys.
        Err(_) => (
            sha256_text(&anchor.root().to_string_lossy()),
            RepositoryKeySource::MainCheckoutPath,
        ),
    }
}

pub(crate) fn git_origin_fingerprint(repo: &GitRepo) -> String {
    repository_key(repo).0
}
