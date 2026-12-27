//! Resolving names to commits.

use super::*;

impl GitRepo {
    pub(in super::super) fn resolve_commit_checked(
        &self,
        reference: &str,
    ) -> Result<String, GitError> {
        let revision = format!("{reference}^{{commit}}");
        let value = run_git(&self.root, &["rev-parse", "--verify", "--quiet", &revision])?;
        if value.is_empty() {
            return Err(GitError::UntrustedOutput {
                detail: format!("Git resolved {reference:?} to an empty commit"),
            });
        }
        Ok(value)
    }

    pub fn head_commit(&self) -> Result<String, GitError> {
        let program = ProgramRead { root: &self.root };
        crate::git_read::answer(
            &self.root,
            ReadKind::HeadCommit,
            |git| git.head_commit(),
            || program.head_commit(),
        )
    }

    /// Whether one repository-relative path exists in a local commit/ref.
    /// This never fetches and is suitable for read-only certification.
    pub fn path_exists_at(&self, revision: &str, path: &str) -> Result<bool, GitError> {
        let program = ProgramRead { root: &self.root };
        crate::git_read::answer(
            &self.root,
            ReadKind::PathExistsAt,
            |git| git.path_exists_at(revision, path),
            || program.path_exists_at(revision, path),
        )
    }

    pub fn commit_tree_id(&self, commit: &str) -> Result<String, GitError> {
        let program = ProgramRead { root: &self.root };
        crate::git_read::answer(
            &self.root,
            ReadKind::CommitTree,
            |git| git.commit_tree(commit),
            || program.commit_tree(commit),
        )
    }
}
