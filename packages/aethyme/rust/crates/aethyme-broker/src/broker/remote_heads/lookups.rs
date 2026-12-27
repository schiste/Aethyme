//! Looking a branch up in the listed remote heads.

use super::*;

impl Broker {
    /// What `remote` says `branch` points at, from the open pass. The outer
    /// `None` is "no pass": the caller asks the remote itself.
    pub(in super::super) fn remote_branch_head_in_pass(
        &self,
        remote: &str,
        branch: &str,
    ) -> Option<Option<String>> {
        let heads = self.remote_heads_in_pass(remote)?;
        Some(heads.and_then(|heads| heads.get(branch).cloned()))
    }

    /// The remote-tracking ref names of every branch some remote lists at
    /// exactly `commit`, from the open pass; empty outside one.
    ///
    /// These are candidates only. A listing is not proof by itself: a remote
    /// whose URL is this repository lists its local branches, so the caller
    /// must still find the tracking ref a push or fetch left at that commit.
    pub(in super::super) fn remote_refs_listed_at_in_pass(&self, commit: &str) -> Vec<String> {
        self.remote_refs_listed_at(commit).unwrap_or_default()
    }

    fn remote_refs_listed_at(&self, commit: &str) -> Option<Vec<String>> {
        let remotes = {
            let mut slot = self.remote_heads.borrow_mut();
            let snapshot = slot.as_mut()?;
            if snapshot.remote_names.is_none() {
                snapshot.remote_names = self.repo.remotes().ok();
            }
            snapshot.remote_names.clone()?
        };
        let mut refs = Vec::new();
        for remote in &remotes {
            let Some(Some(heads)) = self.remote_heads_in_pass(remote) else {
                continue;
            };
            refs.extend(
                heads
                    .iter()
                    .filter(|(_, head)| head.as_str() == commit)
                    .map(|(branch, _)| format!("refs/remotes/{remote}/{branch}")),
            );
        }
        Some(refs)
    }
}
