//! The upstream and remote default of a branch.

use super::*;

impl GitRepo {
    /// Configured tracking ref and its currently fetched commit. This is
    /// read-only: status and reconciliation never perform an implicit fetch.
    pub fn tracking_upstream(&self) -> Option<(String, String)> {
        let upstream = run_git(
            &self.root,
            &[
                "rev-parse",
                "--abbrev-ref",
                "--symbolic-full-name",
                "@{upstream}",
            ],
        )
        .ok()?;
        let commit = self.resolve_ref(&upstream)?;
        Some((upstream, commit))
    }

    /// Whether remote-default configuration exists even when its fetched ref
    /// is missing. Unlike `tracking_upstream`, this needs no upstream object.
    pub(crate) fn has_configured_remote_default(&self) -> Result<bool, GitError> {
        if self.symbolic_ref("refs/remotes/origin/HEAD").is_some() {
            return Ok(true);
        }
        let branch = self.current_branch()?;
        let reference = format!("refs/heads/{branch}");
        let upstream = run_git(
            &self.root,
            &[
                "for-each-ref",
                "--count=1",
                "--format=%(upstream)",
                &reference,
            ],
        )?;
        Ok(upstream.starts_with("refs/remotes/"))
    }

    /// The fetched default branch, as `(<remote>/<branch>, commit)`.
    ///
    /// Prefers `refs/remotes/origin/HEAD`, which names the remote's default
    /// branch whatever the main checkout has checked out. `@{upstream}` alone
    /// answers for the *current* branch, so a main checkout left on a feature
    /// branch measured every start base against that feature branch. Falls
    /// back to `@{upstream}` when `origin/HEAD` is not set. Read-only: this is
    /// as fresh as the last fetch, and never fetches.
    pub fn upstream_default(&self) -> Option<(String, String)> {
        if let Some(target) = self.symbolic_ref("refs/remotes/origin/HEAD")
            && let Some(commit) = self.resolve_ref(&target)
        {
            let short = target
                .strip_prefix("refs/remotes/")
                .unwrap_or(&target)
                .to_string();
            return Some((short, commit));
        }
        self.tracking_upstream()
    }

    /// The fetched default branch for policy reads, distinguishing a proven
    /// absent ref from Git errors. A configured but unresolvable default or
    /// upstream is not treated as permission to fall back to working-copy
    /// policy.
    pub(crate) fn upstream_default_checked(&self) -> Result<Option<(String, String)>, GitError> {
        if let Some(found) = self.origin_head_default_checked()? {
            return Ok(Some(found));
        }

        let Some(branch_ref) = self.symbolic_ref_checked("HEAD")? else {
            return Ok(None);
        };
        let Some(branch) = branch_ref.strip_prefix("refs/heads/") else {
            return Err(GitError::UntrustedOutput {
                detail: "the checked-out branch ref is not under refs/heads".into(),
            });
        };
        let branch_ref = format!("refs/heads/{branch}");
        let upstream_ref = run_git(
            &self.root,
            &[
                "for-each-ref",
                "--count=1",
                "--format=%(upstream)",
                &branch_ref,
            ],
        )?;
        if upstream_ref.is_empty() {
            return Ok(None);
        }
        let upstream_name = run_git(
            &self.root,
            &[
                "rev-parse",
                "--abbrev-ref",
                "--symbolic-full-name",
                "@{upstream}",
            ],
        )?;
        if upstream_name.is_empty() {
            return Err(GitError::UntrustedOutput {
                detail: "Git reported a configured upstream without its name".into(),
            });
        }
        let commit = self.resolve_commit_checked(&upstream_ref)?;
        Ok(Some((upstream_name, commit)))
    }
}
