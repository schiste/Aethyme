//! Advice before merging a pull request.

use super::*;

impl Broker {
    /// Graph integrity is advice on the pull-request lane too (#280, #292):
    /// check the head tree the merge lands, record the verdict, and print
    /// its advice. Nothing here can refuse or delay the merge beyond the check
    /// itself; the head is already bound by `--match-head-commit`.
    pub(super) fn advise_pr_merge_graph_integrity(
        &mut self,
        session_id: i64,
        cwd: &Path,
        number: &str,
        head_oid: &str,
    ) {
        let Ok(checkout) = crate::GitRepo::discover(cwd) else {
            return;
        };
        let main_root = self.main_root_path();
        if crate::GraphIntegrityPolicy::load(checkout.root())
            .is_ok_and(|policy| !policy.enforces_committed_fragments())
        {
            return;
        }
        let Ok(worktree_root_plan) = self.worktree_root_plan() else {
            return;
        };
        let Some(outcome) =
            crate::graph_integrity::verify_commit_for_advice_with_worktree_root_plan(
                &main_root,
                &checkout,
                head_oid,
                &worktree_root_plan,
            )
        else {
            return;
        };
        let recorded = self.store().append_event(
            crate::events::GRAPH_INTEGRITY_CHECKED,
            Some(session_id),
            Some(&crate::events::graph_integrity_checked_payload(&outcome)),
        );
        if let Err(error) = recorded {
            eprintln!("[graph-integrity] could not record the verdict: {error}");
        }
        match outcome.advice() {
            Some(advice) => eprintln!("[graph-integrity] pull request #{number}: {advice}"),
            None => eprintln!(
                "[graph-integrity] pull request #{number}: committed graph is fresh for head {}",
                head_oid.get(..12).unwrap_or(head_oid)
            ),
        }
    }

    /// Branches no session can own and no broker operation may delete or
    /// rewrite: the integration branch, and the default branch as
    /// `origin/HEAD` (or the main checkout's upstream) names it. Exact names
    /// only, resolved from the repository, never from a session record.
    pub(super) fn shared_branches(&self) -> Vec<String> {
        let mut shared = vec![crate::merge::PromoteConfig::load(&self.main_root_path()).branch];
        match self
            .repo_handle()
            .upstream_default()
            .and_then(|(upstream, _)| {
                upstream
                    .split_once('/')
                    .map(|(_, branch)| branch.to_string())
            }) {
            Some(branch) => shared.push(branch),
            // Unknown default branch: protect both conventional names rather
            // than none. This only ever refuses more; it lets nothing through.
            None => shared.extend(["main".to_string(), "master".to_string()]),
        }
        shared
    }
}
