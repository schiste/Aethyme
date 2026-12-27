//! Finding the repository that contains a path.

use super::*;

impl GitRepo {
    /// Discover the repository containing `path`.
    pub fn discover(path: &Path) -> Result<Self, GitError> {
        if let Some(root) = repository_identity_cache::root_for(path) {
            return Ok(Self { root });
        }
        if let Some(found) = crate::git_checkout_identity::from_files(path) {
            repository_identity_cache::remember_root(path, &found.root);
            repository_identity_cache::remember_common_dir(&found.root, &found.common_dir);
            return Ok(Self { root: found.root });
        }
        let root =
            run_git(path, &["rev-parse", "--show-toplevel"]).map_err(|error| match error {
                GitError::Git { args, stderr }
                    if args == "rev-parse --show-toplevel"
                        && stderr.to_ascii_lowercase().contains("not a git repository") =>
                {
                    GitError::NotARepository {
                        path: path.to_path_buf(),
                    }
                }
                // A timeout, spawn failure, or unrelated Git error says nothing
                // about whether the path belongs to a repository. Preserve the
                // original invocation and failure instead of disguising it as an
                // invalid checkout.
                other => other,
            })?;
        let root = PathBuf::from(root);
        repository_identity_cache::remember_root(path, &root);
        Ok(Self { root })
    }

    /// Gates cannot infer all tracked inputs from a command, so refuse to
    /// certify a checkout whose index omits any tracked paths.
    pub(crate) fn require_complete_gate_checkout(&self) -> Result<(), GitError> {
        let output = run_git_bytes(&self.root, &["ls-files", "-t", "-z"])?;
        for entry in nul_terminated_paths(&output, "ls-files -t")? {
            if entry.len() < 3 || entry[1] != b' ' {
                return Err(GitError::UntrustedOutput {
                    detail: "git ls-files -t returned a malformed index entry".into(),
                });
            }
            if entry[0] == b'S' {
                return Err(GitError::UntrustedOutput {
                    detail: format!(
                        "gates cannot verify a sparse checkout with omitted tracked paths (for example {:?}); use a complete checkout for verification",
                        String::from_utf8_lossy(&entry[2..])
                    ),
                });
            }
        }
        Ok(())
    }

    pub fn root(&self) -> &Path {
        &self.root
    }
}

impl GitRepo {
    /// A handle on a checkout whose top level is already known, such as a
    /// session worktree the broker created. Skips the `rev-parse` that
    /// [`GitRepo::discover`] spends, which matters on the agent hook's
    /// per-edit path; a wrong root only makes later Git calls fail.
    pub(crate) fn at_known_root(root: &Path) -> Self {
        Self {
            root: root.to_path_buf(),
        }
    }
}
