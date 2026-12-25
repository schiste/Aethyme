//! The error type of this module.

use super::*;

/// A directory Git is certain to find no checkout in, and why
/// (see [`GitRepo::checkout_discovery_certainly_fails`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CheckoutDiscoveryFailure {
    /// No `.git` or `HEAD` in the directory or any ancestor.
    NoGitEntry,
    /// A `.git` file naming a Git directory that does not exist.
    DanglingPointer,
}

impl CheckoutDiscoveryFailure {
    /// The counter recorded each time this answer saves a Git probe.
    pub(crate) fn counter(self) -> &'static str {
        match self {
            Self::NoGitEntry => "worktree_common_dir_no_git_entry",
            Self::DanglingPointer => "worktree_common_dir_dangling_pointer",
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum GitError {
    #[error("failed to run git {args}: {source}")]
    Spawn {
        args: String,
        source: std::io::Error,
    },

    #[error("git {args} failed: {stderr}")]
    Git { args: String, stderr: String },

    #[error("{path} is not inside a git repository")]
    NotARepository { path: PathBuf },

    /// No `git` on PATH emits unmodified porcelain, so a dirtiness question
    /// has no honest answer. Carried separately from `Git` because nothing
    /// failed: the command would have succeeded and lied.
    #[error("refusing to judge this checkout: {detail}")]
    UntrustedOutput { detail: String },

    /// git ran past its deadline and was killed, or was never started because
    /// the deadline had already passed (#219). Nothing about the repository
    /// is known from it; the host, a remote or a lock is wedged. `detail`
    /// says which limit fired, whether Git started, where and for how long.
    #[error("{}", display_git_timeout(.args, .detail))]
    TimedOut {
        args: String,
        seconds: u64,
        detail: Box<GitTimeoutDetail>,
    },

    #[error("could not parse git worktree list --porcelain -z: {reason}")]
    WorktreeListParse { reason: String },

    /// A committed `.aethyme` configuration file is ambiguous or invalid.
    /// Boxed so the error enum stays small.
    #[error("{0}")]
    Config(Box<aethyme_config::ConfigSourceError>),
}

impl From<aethyme_config::ConfigSourceError> for GitError {
    fn from(error: aethyme_config::ConfigSourceError) -> Self {
        Self::Config(Box::new(error))
    }
}
