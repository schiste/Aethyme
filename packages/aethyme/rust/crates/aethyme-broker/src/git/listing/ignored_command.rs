//! The command of a bounded ignored-path listing.

use super::*;

/// The shape of one entry in a complete Git ignored-path listing.
///
/// `DirectoryRoot` only proves that Git returned a collapsed, real directory
/// root outside broker-owned paths. It is a discovery result, not an
/// authorization to remove the directory; liveness, ownership, and fresh
/// resource checks remain separate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GitIgnoredPathKind {
    DirectoryRoot,
    Protected,
    Other,
}

/// One path from `ls-files --others --ignored --directory -z`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GitIgnoredPathEntry {
    /// Relative path without Git's trailing slash marker.
    pub(crate) relative: String,
    /// Whether Git marked the record as a collapsed directory.
    pub(crate) directory_marker: bool,
    /// A conservative path shape classification for a future in-place
    /// artifact lane; whole-checkout cleanup intentionally keeps its existing
    /// classifier. This is never a deletion verdict.
    #[allow(dead_code)]
    pub(crate) kind: GitIgnoredPathKind,
}

/// Preserve the checkout's normal exclude configuration while preventing
/// inherited Git directory/index selectors from redirecting this read.
pub(in super::super) fn ignored_paths_git_command(root: &Path, args: &[&str]) -> Command {
    let mut command = git_command();
    for (key, _) in std::env::vars_os() {
        if unsafe_graph_git_environment_key(&key) {
            command.env_remove(key);
        }
    }
    command
        .args(args)
        .current_dir(root)
        .env("GIT_OPTIONAL_LOCKS", "0");
    command
}

/// A read-only cleanliness listing run in `root` with the resolved Git
/// program, the inherited variables that redirect repository discovery
/// removed and optional locks off: the command the ignored-path listing
/// uses, for the cleanup proof's own listings.
pub(crate) fn readonly_listing_command(root: &Path, args: &[&str]) -> Command {
    ignored_paths_git_command(root, args)
}

/// Whether ignored paths may be read from a Git listing at all: no
/// inherited routing override and a Git whose porcelain is not decorated.
pub(crate) fn ignored_listing_preflight() -> Result<(), String> {
    if std::env::vars_os().any(|(key, _)| unsafe_graph_git_environment_key(&key)) {
        return Err("inherited Git routing overrides make ignored paths unknown".into());
    }
    require_trustworthy_porcelain().map_err(|error| error.to_string())
}

pub(in super::super) fn ensure_bounded_git_listing_before(
    deadline: Instant,
    args: &[&str],
) -> Result<(), GitError> {
    if Instant::now() >= deadline {
        note_git_timeout();
        Err(GitError::timed_out_before_start(
            args.join(" "),
            None,
            Duration::ZERO,
        ))
    } else {
        Ok(())
    }
}
