//! Proving a reuse base contains the default branch.

use super::*;

impl Broker {
    pub(super) fn require_fresh_default(
        &self,
        prefetched: &ReusePrefetchedDefaultBranch,
        expected_display_ref: &str,
    ) -> Result<String, BrokerOpError> {
        let refresh = prefetched.refresh.as_ref().ok_or_else(|| {
            reuse_freshness_refusal(format!(
                "could not confirm {expected_display_ref} during this handoff; retry after the default-branch refresh succeeds"
            ))
        })?;
        if !refresh.fetched || refresh.display_ref != expected_display_ref {
            let detail = prefetched
                .note
                .as_deref()
                .map(|note| format!(" ({note})"))
                .unwrap_or_default();
            return Err(reuse_freshness_refusal(format!(
                "the selected default branch {expected_display_ref} was not freshly confirmed{detail}; retry the task handoff after fetch succeeds"
            )));
        }
        let current = crate::session_push::tracked_default(&self.repo).ok_or_else(|| {
            reuse_freshness_refusal(format!(
                "the recorded default branch {expected_display_ref} no longer resolves"
            ))
        })?;
        if current.tracking_ref != refresh.tracking_ref
            || format!("{}/{}", current.remote, current.branch) != expected_display_ref
        {
            return Err(reuse_freshness_refusal(
                "the repository's selected default branch changed during this handoff; retry the task boundary",
            ));
        }
        let observed = refresh.commit.as_deref().ok_or_else(|| {
            reuse_freshness_refusal(format!(
                "the fetched default branch {expected_display_ref} has no readable commit"
            ))
        })?;
        if current.commit != observed
            || self.repo.resolve_ref(&refresh.tracking_ref).as_deref() != Some(observed)
        {
            return Err(reuse_freshness_refusal(
                "the fetched default ref changed after measurement; retry the task boundary",
            ));
        }
        Ok(observed.to_string())
    }

    pub(super) fn require_base_contains_default(
        &self,
        base: &str,
        confirmed_default: Option<&str>,
    ) -> Result<(), BrokerOpError> {
        let Some(default) = confirmed_default else {
            return Ok(());
        };
        if !self
            .repo
            .has_complete_unmodified_history()
            .map_err(|error| {
                reuse_freshness_refusal(format!("could not verify selected base history: {error}"))
            })?
            || !self
                .repo
                .is_ancestor_checked(default, base)
                .map_err(|error| {
                    reuse_freshness_refusal(format!(
                        "could not verify selected base ancestry: {error}"
                    ))
                })?
        {
            return Err(reuse_freshness_refusal(
                "the selected base does not provably contain the freshly fetched default branch; reconcile integration or create a new session from the default branch. No checkout movement was authorized",
            ));
        }
        Ok(())
    }

    pub(super) fn default_branch_after_reuse(
        &self,
        checkout: &GitRepo,
        session: &Session,
        prefetched: &ReusePrefetchedDefaultBranch,
        freshness: &ReuseFreshnessDecision,
    ) -> (Option<crate::DefaultBranchDrift>, Option<String>) {
        if freshness.refresh_diff_base.is_none() {
            return (prefetched.drift.clone(), prefetched.note.clone());
        }
        let Some(refresh) = prefetched.refresh.as_ref() else {
            return (prefetched.drift.clone(), prefetched.note.clone());
        };
        let Some(commit) = refresh.commit.as_deref() else {
            return (prefetched.drift.clone(), prefetched.note.clone());
        };
        let Some((remote, _)) = refresh.display_ref.split_once('/') else {
            return (prefetched.drift.clone(), prefetched.note.clone());
        };
        let head = match checkout.head_commit() {
            Ok(head) => head,
            Err(error) => {
                return (
                    prefetched.drift.clone(),
                    Some(format!(
                        "base reuse succeeded, but the refreshed drift report could not read HEAD: {error}"
                    )),
                );
            }
        };
        let catch_up = self.session_catch_up(session.id, remote, &session.branch);
        match crate::main_drift::measure(checkout, &refresh.display_ref, commit, &head, catch_up) {
            Ok(drift) => (Some(drift), prefetched.note.clone()),
            Err(error) => {
                let note = format!(
                    "base reuse succeeded, but the refreshed default-branch comparison failed: {error}"
                );
                (prefetched.drift.clone(), Some(note))
            }
        }
    }
}
