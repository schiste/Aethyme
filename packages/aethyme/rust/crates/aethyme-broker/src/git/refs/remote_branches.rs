//! The remote-tracking branches.

use super::*;

impl GitRepo {
    /// Remote-tracking refs from which `commit` is reachable.
    ///
    /// Reachability from a pushed ref is what makes a worktree disposable: the
    /// commits survive somewhere that is not this directory. It holds whatever
    /// the merge strategy did, which ancestry against the default branch does
    /// not once a squash has rewritten the SHA (#222).
    pub fn remote_refs_containing(&self, commit: &str) -> Vec<String> {
        run_git(
            &self.root,
            &[
                "for-each-ref",
                "--contains",
                commit,
                "--format=%(refname)",
                "refs/remotes/",
            ],
        )
        .map(|output| {
            output
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
    }

    /// What the remote says a branch points at right now, within a bounded wait.
    ///
    /// `None` means "do not know" -- offline, slow, unreadable -- never "absent".
    /// This is consulted on a path that authorizes deletion, so every caller
    /// must treat not-knowing as unproven. Bounding the wait matters for the
    /// same reason it did in the admission lane: `Command::output` has no
    /// deadline, and a wedged remote would hang a local cleanup (#219).
    pub fn remote_branch_head(
        &self,
        remote: &str,
        branch: &str,
        budget: std::time::Duration,
    ) -> Option<String> {
        #[cfg(test)]
        TEST_REMOTE_QUERIES.with(|queries| queries.set(queries.get() + 1));
        let mut command = git_command();
        command.arg("-C").arg(&self.root).args([
            "ls-remote",
            "--heads",
            remote,
            &format!("refs/heads/{branch}"),
        ]);
        // Its own group: a timeout also stops the remote helper or `ssh`.
        let output =
            crate::bounded_output::output_within_own_group(&mut command, budget).ok()??;
        if !output.status.success() {
            return None;
        }
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().next())
            .map(str::to_string)
    }

    /// Every branch `remote` lists right now, by branch name, within a
    /// bounded wait. `None` means "do not know", as for
    /// [`Self::remote_branch_head`]; a branch missing from a listing that
    /// was read is absent on the remote.
    pub fn remote_branch_heads(
        &self,
        remote: &str,
        budget: std::time::Duration,
    ) -> Option<BTreeMap<String, String>> {
        #[cfg(test)]
        TEST_REMOTE_QUERIES.with(|queries| queries.set(queries.get() + 1));
        let mut command = git_command();
        command
            .arg("-C")
            .arg(&self.root)
            .args(["ls-remote", "--heads", remote]);
        // Its own group: a timeout also stops the remote helper or `ssh`.
        let output =
            crate::bounded_output::output_within_own_group(&mut command, budget).ok()??;
        if !output.status.success() {
            return None;
        }
        Some(
            String::from_utf8_lossy(&output.stdout)
                .lines()
                .filter_map(|line| {
                    let (oid, name) = line.split_once('\t')?;
                    Some((
                        name.strip_prefix("refs/heads/")?.to_string(),
                        oid.to_string(),
                    ))
                })
                .collect(),
        )
    }
}
