//! Measuring how far a session is behind the default branch.

use super::*;

impl Broker {
    /// Fetch exactly the default branch, then compare `head` with it.
    ///
    /// The result is cached so `status` can show it without the network. A
    /// failed fetch falls back to the last fetched copy and says so.
    pub(crate) fn fetch_and_measure_default_branch(
        &mut self,
        session_id: i64,
        branch: &str,
        default: &TrackedDefault,
        target: Option<&crate::ResolvedRemoteTarget>,
        head: &str,
        main_root: &Path,
    ) -> (
        Option<crate::DefaultBranchDrift>,
        Option<String>,
        DefaultBranchRefreshEvidence,
    ) {
        let fetch_error = self
            .fetch_default_branch(session_id, default, target, main_root)
            .err();
        self.measure_default_branch(session_id, branch, default, head, fetch_error)
    }

    /// Compare `head` with the default branch's tracking ref as it stands,
    /// and cache the result for `status`. `fetch_error` says why that ref may
    /// be stale; `None` means it was just fetched, or `push` reused a fetch
    /// recent enough to stand for one.
    pub(super) fn measure_default_branch(
        &mut self,
        session_id: i64,
        branch: &str,
        default: &TrackedDefault,
        head: &str,
        fetch_error: Option<String>,
    ) -> (
        Option<crate::DefaultBranchDrift>,
        Option<String>,
        DefaultBranchRefreshEvidence,
    ) {
        let mut note = fetch_error.clone();
        let repo = self.repo_handle();
        let Some(commit) = repo.resolve_ref(&default.tracking_ref) else {
            return (
                None,
                Some(format!("{} is not fetched", default.tracking_ref)),
                DefaultBranchRefreshEvidence {
                    tracking_ref: default.tracking_ref.clone(),
                    display_ref: format!("{}/{}", default.remote, default.branch),
                    commit: None,
                    fetched: false,
                },
            );
        };
        let reference = format!("{}/{}", default.remote, default.branch);
        let catch_up = self.session_catch_up(session_id, &default.remote, branch);
        let drift = match crate::main_drift::measure(repo, &reference, &commit, head, catch_up) {
            Ok(mut drift) => {
                if fetch_error.is_none()
                    && let Ok(session) = self.store_ref().session(session_id)
                {
                    crate::main_drift::assess_sync_impact(
                        repo,
                        Path::new(&session.worktree_path),
                        &mut drift,
                    );
                }
                if let Ok(raw) = serde_json::to_string(&drift) {
                    crate::warn_unrecorded(
                        "cache the default-branch comparison",
                        self.store()
                            .meta_set(&crate::main_drift::cache_key(session_id), &raw),
                    );
                }
                Some(drift)
            }
            Err(error) => {
                let comparison_note =
                    format!("could not compare the session with {reference}: {error}");
                note = Some(match note {
                    Some(fetch_note) => format!("{fetch_note}; {comparison_note}"),
                    None => comparison_note,
                });
                None
            }
        };
        (
            drift,
            note,
            DefaultBranchRefreshEvidence {
                tracking_ref: default.tracking_ref.clone(),
                display_ref: reference,
                commit: Some(commit),
                fetched: fetch_error.is_none(),
            },
        )
    }
}
