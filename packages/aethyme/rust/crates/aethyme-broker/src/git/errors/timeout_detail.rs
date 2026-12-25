//! Which bound stopped a Git child, and how that reads.

use super::*;

/// Which limit ended a Git command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitTimeoutSource {
    /// The per-call limit (`AETHYME_GIT_TIMEOUT_SECS` or a caller cap) fired.
    PerCall,
    /// The enclosing command's wall-clock deadline fired first.
    OuterDeadline,
    /// The deadline had already passed, so Git was never started.
    NotStarted,
}

impl GitTimeoutSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::PerCall => "per_call",
            Self::OuterDeadline => "outer_deadline",
            Self::NotStarted => "not_started",
        }
    }

    pub(in super::super) fn counter(self) -> &'static str {
        match self {
            Self::PerCall => "git_timeout_per_call",
            Self::OuterDeadline => "git_timeout_outer_deadline",
            Self::NotStarted => "git_timeout_not_started",
        }
    }
}

/// The facts behind a [`GitError::TimedOut`]. `directory` is shortened to its
/// last two path components (or `~` for a home directory), so a message never
/// carries an absolute path or a user name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitTimeoutDetail {
    pub source: GitTimeoutSource,
    pub started: bool,
    pub subcommand: String,
    pub directory: Option<String>,
    /// The limit that applied; for a command that never started, the time
    /// the deadline had left.
    pub limit_ms: u64,
    pub elapsed_ms: u64,
}

impl GitTimeoutDetail {
    pub(super) fn seconds(ms: u64) -> String {
        format!("{:.1} s", ms as f64 / 1000.0)
    }
}
