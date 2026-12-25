//! Fetching into the repository.

use super::*;

impl GitRepo {
    /// Fetch exactly `refs/heads/<branch>` of `remote` into
    /// `refs/remotes/<remote>/<branch>` for the background main-checkout
    /// sync, and nothing else: an explicit non-forcing refspec, no tags, no
    /// pruning, no submodules, no automatic gc, no hooks and no interactive
    /// credential prompt. Refuses names that could be read as options or
    /// refspec syntax.
    pub(crate) fn fetch_default_branch_for_sync(
        &self,
        remote: &str,
        branch: &str,
        budget: Duration,
    ) -> Result<(), GitError> {
        let unsafe_name = |name: &str| {
            name.is_empty()
                || name.starts_with('-')
                || name.starts_with('+')
                || name
                    .chars()
                    .any(|c| c == ':' || c == '*' || c.is_whitespace() || c.is_control())
        };
        if unsafe_name(remote) || unsafe_name(branch) {
            return Err(GitError::Git {
                args: "fetch".into(),
                stderr: format!("refusing to fetch remote {remote:?} branch {branch:?}"),
            });
        }
        let _span = crate::phase_telemetry::span("git_fetch");
        let hooks_off = format!("core.hooksPath={NO_HOOKS_PATH}");
        let refspec = format!("refs/heads/{branch}:refs/remotes/{remote}/{branch}");
        let args = [
            "-c",
            hooks_off.as_str(),
            "-c",
            "credential.interactive=never",
            "fetch",
            "--no-tags",
            "--no-prune",
            "--no-recurse-submodules",
            "--no-auto-gc",
            "--no-write-commit-graph",
            "--quiet",
            remote,
            refspec.as_str(),
        ];
        let mut command = git_command();
        command
            .args(args)
            .current_dir(&self.root)
            .env("GIT_TERMINAL_PROMPT", "0");
        run_git_command(command, &args, budget)?;
        Ok(())
    }

    /// Fetch a local commit object into this worktree's repository. Used
    /// by broker repair to apply the same no-network path written into
    /// `.aethyme/broker-action-required.md`.
    pub fn fetch_local_commit(&self, commit: &str) -> Result<(), GitError> {
        run_git(
            &self.root,
            &["fetch", "--no-write-commit-graph", ".", commit],
        )?;
        Ok(())
    }

    /// Fetch exactly `refs/heads/<branch>` from `remote` into
    /// `refs/remotes/<remote>/<branch>`, within `budget`. A read that moves
    /// one remote-tracking ref; no tags, no other refs.
    pub fn fetch_branch_into_tracking_ref(
        &self,
        remote: &str,
        branch: &str,
        budget: Duration,
    ) -> Result<(), GitError> {
        let _span = crate::phase_telemetry::span("git_fetch");
        let refspec = format!("refs/heads/{branch}:refs/remotes/{remote}/{branch}");
        let args = [
            "fetch",
            "--no-tags",
            "--no-write-commit-graph",
            "--quiet",
            remote,
            refspec.as_str(),
        ];
        let mut command = git_command();
        command.args(args).current_dir(&self.root);
        run_git_command(command, &args, budget)?;
        Ok(())
    }
}
