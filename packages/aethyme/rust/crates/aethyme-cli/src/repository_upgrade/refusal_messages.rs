//! What a compatibility decision says.

use super::*;

impl CompatibilityDecision {
    pub fn refusal_message(&self) -> Option<String> {
        if self.allowed {
            return None;
        }
        let refusal = format!("{}: {}", self.surface.refusal_prefix(), self.reason);
        Some(match &self.remediation {
            Some(remediation) => format!("{refusal}; {remediation}"),
            None => refusal,
        })
    }

    /// What a broker command running as a read-only snapshot quotes when it
    /// refuses a writing flag: the repository's compatibility state relative
    /// to this binary, and the action that restores normal operation.
    pub fn read_only_compatibility(&self) -> aethyme_broker::cli::ReadOnlyCompatibility {
        let state = match self.repository {
            RepositoryCompatibility::Current => "current",
            RepositoryCompatibility::UpgradeRequired => "upgrade required",
            RepositoryCompatibility::UpgradeInProgress => "upgrade in progress",
            RepositoryCompatibility::NewerThanBinary => "newer than this binary",
            RepositoryCompatibility::Invalid => "invalid",
        };
        let schemas = match self.repository_schema {
            Some(schema) => format!("repository deployment schema {schema}, "),
            None => String::new(),
        };
        aethyme_broker::cli::ReadOnlyCompatibility {
            cause: format!(
                "{} ({state}: {schemas}aethyme {} uses schema {REPOSITORY_SCHEMA_VERSION})",
                self.reason,
                env!("CARGO_PKG_VERSION"),
            ),
            remediation: self.remediation.clone(),
        }
    }

    /// The managed pre-commit hook is the last guard before Git writes a
    /// commit. Its refusal must make clear that compatibility—not the staged
    /// changes—caused the stop, and that the worktree was left untouched.
    pub fn managed_pre_commit_refusal_message(&self) -> Option<String> {
        if self.allowed || self.capability != CommandCapability::ManagedPreCommit {
            return None;
        }
        let repository_schema = self.repository_schema?;
        (repository_schema < REPOSITORY_SCHEMA_VERSION).then(|| {
            format!(
                "git commit refused by Aethyme pre-commit:\n\
                 repository deployment schema {repository_schema} must be upgraded to schema \
                 {REPOSITORY_SCHEMA_VERSION}.\n\
                 Your changes remain in the worktree."
            )
        })
    }
}
