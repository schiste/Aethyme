//! The remote default branch and what it makes durable.

use super::*;

impl Broker {
    /// A remote-tracking ref that still holds this commit, verified against the
    /// remote right now.
    ///
    /// Reachability from a pushed ref is the durability property cleanup
    /// actually needs: it holds whatever the merge strategy did, where ancestry
    /// against the default branch stops holding the moment a squash rewrites
    /// the SHA.
    ///
    /// The freshness guard is what makes it safe to act on. A remote-tracking
    /// ref left behind by a branch someone deleted would otherwise prove
    /// durability for commits the remote no longer has -- on the one path that
    /// authorizes removing a directory. So the ref must still match what the
    /// remote reports, and not knowing -- offline, slow, unreadable -- is
    /// unproven rather than absent. Offline, this evidence simply never fires
    /// and behaviour is exactly what it was.
    ///
    /// Inside a bulk cleanup pass "right now" is one listing of the remote's
    /// branches, re-read as it ages (see `remote_heads`).
    pub(in super::super) fn remote_durability_evidence(
        &self,
        session_head: &str,
    ) -> Option<(String, String)> {
        let _span = crate::phase_telemetry::span("remote_durability");
        const FRESHNESS_BUDGET: std::time::Duration = std::time::Duration::from_secs(5);
        let repo = self.repo_handle();
        // A branch the remote lists at this very commit, whose tracking ref
        // agrees, needs no search of every tracking ref for one containing
        // it. The tracking ref is still required: it is what a push or fetch
        // left behind, and a remote that is this repository itself lists
        // local branches that were never pushed anywhere.
        for remote_ref in self.remote_refs_listed_at_in_pass(session_head) {
            if repo.resolve_ref(&remote_ref).as_deref() == Some(session_head) {
                return Some((remote_ref, session_head.to_string()));
            }
        }
        for remote_ref in repo.remote_refs_containing(session_head) {
            let Some(rest) = remote_ref.strip_prefix("refs/remotes/") else {
                continue;
            };
            let Some((remote, branch)) = rest.split_once('/') else {
                continue;
            };
            // `origin/HEAD` is a symbolic alias, not a branch the remote lists.
            if branch == "HEAD" {
                continue;
            }
            // A branch the pass's listing lacks is settled without reading
            // its tracking ref: most containing refs are ones the remote has
            // since deleted.
            let listed = self.remote_branch_head_in_pass(remote, branch);
            if listed == Some(None) {
                continue;
            }
            let Some(tracked) = repo.resolve_ref(&remote_ref) else {
                continue;
            };
            let live =
                listed.unwrap_or_else(|| repo.remote_branch_head(remote, branch, FRESHNESS_BUDGET));
            let Some(live) = live else {
                continue;
            };
            if live == tracked {
                return Some((remote_ref, tracked));
            }
        }
        None
    }

    /// The remote-tracking default branch, when it is strictly ahead of the
    /// local one.
    ///
    /// Returns `None` when the ref is missing, unreadable, or not a descendant
    /// of the local tip. "Not a descendant" is the case that matters: a local
    /// branch carrying commits the remote has not seen is not a superset, and
    /// silently searching the remote instead would drop them from the search
    /// space rather than add to it.
    pub(in super::super) fn remote_tracking_default_branch(
        &self,
        branch: &str,
        local_tip: &str,
    ) -> Option<(String, String)> {
        let remote_ref = format!("refs/remotes/origin/{branch}");
        let remote_tip = self.repo_handle().resolve_ref(&remote_ref)?;
        if remote_tip == local_tip {
            return None;
        }
        self.repo_handle()
            .is_ancestor(local_tip, &remote_tip)
            .then_some((remote_ref, remote_tip))
    }

    /// The fetched remote default branch, as `(ref, tip)`: what auto-cleanup
    /// proves containment against (#588). Local branches and integration do
    /// not count -- work only there is not on the remote.
    pub(crate) fn remote_default_ref_and_tip(&self) -> Option<(String, String)> {
        let head_ref = self.repo.symbolic_ref("refs/remotes/origin/HEAD")?;
        let branch = head_ref.strip_prefix("refs/remotes/origin/")?;
        if branch.is_empty() || branch == "HEAD" {
            return None;
        }
        let tip = self.repo.resolve_ref(&head_ref)?;
        Some((head_ref, tip))
    }

    pub(crate) fn remote_tracking_default_tip(&self) -> Option<String> {
        let head_ref = self.repo.symbolic_ref("refs/remotes/origin/HEAD")?;
        let branch = head_ref.strip_prefix("refs/remotes/origin/")?;
        if branch.is_empty() || branch == "HEAD" {
            return None;
        }
        self.repo.resolve_ref(&head_ref)
    }
}
