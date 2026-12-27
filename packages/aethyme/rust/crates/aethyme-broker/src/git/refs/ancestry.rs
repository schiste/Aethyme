//! How two commits are related.

use super::*;

impl GitRepo {
    /// Resolve a ref (branch name, tag, ...) to a commit, `None` when it
    /// does not exist.
    /// Common ancestor of `a` and `b`. Re-added 2026-07-17: removed as
    /// dead code the same day #41 made it live (session_change_base
    /// derives lease baselines from merge-base(HEAD, integration)).
    pub fn merge_base(&self, a: &str, b: &str) -> Result<String, GitError> {
        Ok(run_git(&self.root, &["merge-base", a, b])?
            .trim()
            .to_string())
    }

    /// Whether this repository is a shallow clone. History before the
    /// shallow boundary is missing locally, so `merge_base` fails without a
    /// message for any commit older than it.
    pub fn is_shallow(&self) -> bool {
        run_git(&self.root, &["rev-parse", "--is-shallow-repository"])
            .is_ok_and(|output| output.trim() == "true")
    }

    /// The exact owned-DAG path must not derive ancestry from shallow
    /// boundaries, replacement refs or grafts. Errors inspecting these
    /// controls propagate rather than proving an absent history override.
    pub(crate) fn has_complete_unmodified_history(&self) -> Result<bool, GitError> {
        if ["GIT_REPLACE_REF_BASE", "GIT_GRAFT_FILE", "GIT_SHALLOW_FILE"]
            .iter()
            .any(|name| std::env::var_os(name).is_some())
        {
            return Ok(false);
        }
        if run_git(&self.root, &["rev-parse", "--is-shallow-repository"])? != "false"
            || !run_git(
                &self.root,
                &["for-each-ref", "--format=%(refname)", "refs/replace/"],
            )?
            .is_empty()
        {
            return Ok(false);
        }
        let grafts = self.git_common_dir()?.join("info/grafts");
        match std::fs::symlink_metadata(&grafts) {
            Ok(_) => Ok(false),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(true),
            Err(source) => Err(GitError::Spawn {
                args: format!("inspect history grafts {}", grafts.display()),
                source,
            }),
        }
    }

    /// True when `ancestor` is reachable from `descendant`
    /// (`git merge-base --is-ancestor`).
    pub fn is_ancestor(&self, ancestor: &str, descendant: &str) -> bool {
        self.is_ancestor_checked(ancestor, descendant)
            .unwrap_or(false)
    }
}
