//! The context a session is registered with, and its normalisation.

use super::*;

mod short_names;

pub use short_names::derive_session_short_name;
use short_names::normalize_context_value;
pub use short_names::validate_session_short_name;

/// Input for registering a session. Attach-first: only the worktree and
/// branch are identity; everything else is optional metadata.
#[derive(Debug, Clone)]
pub struct NewSession {
    pub worktree_path: String,
    pub branch: String,
    pub origin: SessionOrigin,
    pub task: Option<String>,
    /// Merge base the session diffs against (commit hash).
    pub diff_base: Option<String>,
    /// Immutable original adoption boundary. When omitted, storage seeds it
    /// from `diff_base`; later reuse may refresh only `diff_base`.
    pub adoption_base: Option<String>,
    /// Immutable checkout HEAD observed when this session identity was created.
    /// When omitted, storage conservatively seeds it from `adoption_base`, then
    /// `diff_base`, for callers using the older registration contract.
    pub adopted_head: Option<String>,
    /// Repository deployment contract accepted for this session.
    pub repository_contract: Option<crate::RepositoryContract>,
    /// Spawned sessions only.
    pub pid: Option<i64>,
    pub command: Option<String>,
    pub log_path: Option<String>,
    /// RFC-822-style `Name <email>` for the agent driving this session,
    /// used as a `Co-Authored-By` trailer on the promote commit. `None`
    /// when the agent did not identify itself.
    pub agent_identity: Option<String>,
}

/// Optional identity supplied by a host integration such as Chau7.
///
/// These values are deliberately separate from the session's Git identity:
/// they help a human find the process that owns a lease, but never decide
/// ownership or routing on their own.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionContext {
    pub repository_name: Option<String>,
    pub tab_name: Option<String>,
    pub ai_provider: Option<String>,
    pub short_name: Option<String>,
}

/// Maximum number of Unicode scalar values in a broker session short name.
pub const MAX_SESSION_SHORT_NAME_CHARS: usize = 48;

impl SessionContext {
    pub fn new(
        repository_name: Option<String>,
        tab_name: Option<String>,
        ai_provider: Option<String>,
    ) -> Self {
        Self {
            repository_name: normalize_context_value(repository_name),
            tab_name: normalize_context_value(tab_name),
            ai_provider: normalize_context_value(ai_provider),
            short_name: None,
        }
    }

    pub fn with_short_name(mut self, short_name: Option<String>) -> Self {
        self.short_name = normalize_context_value(short_name);
        self
    }

    pub fn is_empty(&self) -> bool {
        self.repository_name.is_none()
            && self.tab_name.is_none()
            && self.ai_provider.is_none()
            && self.short_name.is_none()
    }
}
