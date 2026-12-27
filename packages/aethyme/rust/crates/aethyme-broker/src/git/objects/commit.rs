//! Writing a commit object for a tree.

use super::*;

impl GitRepo {
    /// Create a commit object for `tree` with `parents` (no checkout,
    /// no ref update). Used to materialize simulated merges.
    ///
    /// `attribution` fills the author and committer slots; the caller is
    /// responsible for appending any `Co-Authored-By` trailers to
    /// `message` (see [`crate::attribution::Attribution::trailer_block`]).
    pub fn commit_tree(
        &self,
        tree: &str,
        parents: &[&str],
        message: &str,
        attribution: &crate::attribution::Attribution,
    ) -> Result<String, GitError> {
        self.commit_tree_with_date(tree, parents, message, attribution, None)
    }

    pub(crate) fn commit_tree_with_date(
        &self,
        tree: &str,
        parents: &[&str],
        message: &str,
        attribution: &crate::attribution::Attribution,
        fixed_date: Option<&str>,
    ) -> Result<String, GitError> {
        let mut args: Vec<String> = vec!["commit-tree".into(), tree.into()];
        if fixed_date.is_some() {
            // Candidate construction must be repeatable and cannot prompt for
            // a signing key. A publishing workflow applies its own policy.
            args.push("--no-gpg-sign".into());
        }
        for parent in parents {
            args.push("-p".into());
            args.push((*parent).into());
        }
        args.push("-m".into());
        args.push(message.into());
        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let mut command = git_command();
        command
            .args(&arg_refs)
            .current_dir(&self.root)
            .env("GIT_AUTHOR_NAME", &attribution.author.name)
            .env("GIT_AUTHOR_EMAIL", &attribution.author.email)
            .env("GIT_COMMITTER_NAME", &attribution.committer.name)
            .env("GIT_COMMITTER_EMAIL", &attribution.committer.email);
        if let Some(date) = fixed_date {
            command
                .env("GIT_AUTHOR_DATE", date)
                .env("GIT_COMMITTER_DATE", date);
        }
        let output = command.output().map_err(|source| GitError::Spawn {
            args: "commit-tree".into(),
            source,
        })?;
        if !output.status.success() {
            return Err(GitError::Git {
                args: "commit-tree".into(),
                stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
            });
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    }
}
