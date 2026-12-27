//! Remotes and their addresses.

use super::*;

impl GitRepo {
    /// Configured URL for `remote`.
    pub fn remote_url(&self, remote: &str) -> Result<String, GitError> {
        run_git(&self.root, &["remote", "get-url", remote])
    }

    /// Configured push URL for `remote`, after Git's URL rewrite rules.
    pub fn remote_push_url(&self, remote: &str) -> Result<String, GitError> {
        run_git(&self.root, &["remote", "get-url", "--push", remote])
    }

    /// Every configured push URL for `remote`, after Git's URL rewrite rules.
    ///
    /// A remote may have several `pushurl` entries. Callers coordinating a
    /// publication must inspect the complete set rather than inheriting Git's
    /// multi-destination behavior accidentally.
    pub fn remote_push_urls(&self, remote: &str) -> Result<Vec<String>, GitError> {
        Ok(run_git(
            &self.root,
            &["remote", "get-url", "--push", "--all", remote],
        )?
        .lines()
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect())
    }

    /// Configured remote names in Git's deterministic display order.
    pub fn remotes(&self) -> Result<Vec<String>, GitError> {
        Ok(run_git(&self.root, &["remote"])?
            .lines()
            .filter(|line| !line.is_empty())
            .map(str::to_string)
            .collect())
    }
}
