//! Names of integration relations and console modes.

use super::*;

impl ConsoleIntegrationRelation {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Current => "current",
            Self::Behind => "behind",
            Self::Ahead => "ahead",
            Self::Diverged => "diverged",
            Self::Unavailable => "unavailable",
        }
    }
}

impl ConsoleIdentity {
    pub fn with_revision(mut self, revision: &ConsoleRevision) -> Self {
        self.branch = Some(revision.branch.clone());
        self.commit = Some(revision.commit.clone());
        self.dirty = Some(revision.dirty);
        self.integration_branch = Some(revision.integration_branch.clone());
        self.integration_head = revision.integration_head.clone();
        self.integration_relation = Some(revision.integration_relation);
        self.ahead_commits = Some(revision.ahead_commits);
        self.behind_commits = Some(revision.behind_commits);
        self
    }
}

impl ConsoleMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Singular => "singular",
            Self::PerWorktree => "per_worktree",
            Self::Unmanaged => "unmanaged",
        }
    }

    /// `per-worktree` is accepted alongside `per_worktree`: the CLI spells
    /// multi-word names with hyphens and TOML keys with underscores, and an
    /// operator copying between them should not have to notice.
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "singular" => Some(Self::Singular),
            "per_worktree" | "per-worktree" => Some(Self::PerWorktree),
            "unmanaged" => Some(Self::Unmanaged),
            _ => None,
        }
    }
}
