//! The rules applied to a session.

use super::*;

impl crate::Broker {
    /// `[review.file_rules]` for a session's committed branch under the
    /// policy the default branch holds, against [`Self::file_rules_base`].
    /// `Ok(None)` when there is no trusted default branch or both rules are
    /// off. A change that cannot be measured is an unmeasured report, never
    /// an error: only a measured violation refuses.
    pub fn session_file_rules(&self, session_id: i64) -> Result<Option<FileRuleReport>, String> {
        let session = self
            .store_ref()
            .session(session_id)
            .map_err(|error| error.to_string())?;
        let repo = self.repo_handle();
        let Some(default) = crate::session_push::tracked_default(repo) else {
            return Ok(None);
        };
        let text =
            crate::session_push::policy_text(repo, &default).map_err(|error| error.to_string())?;
        let (head, _) = self
            .session_push_tips(&session, Some(&default))
            .map_err(|error| error.to_string())?;
        let base = self.file_rules_base(session_id, &default);
        Ok(check(self.main_root(), &base, &head, text.as_deref()))
    }

    /// The ref a session's change is measured from: its stacked parent's
    /// remote branch when it is stacked on a published parent, else the
    /// default branch's tracking ref -- the base `[review.boundaries]` uses,
    /// so a parent's files are never charged to the child.
    pub(crate) fn file_rules_base(
        &self,
        session_id: i64,
        default: &crate::session_push::TrackedDefault,
    ) -> String {
        stacked_compare_ref(
            self.store_ref()
                .session_stack(session_id)
                .ok()
                .flatten()
                .map(|stack| stack.base_branch),
            default,
            |name| self.repo_handle().resolve_ref(name).is_some(),
        )
    }
}

/// [`crate::Broker::file_rules_base`] without the broker: `base_branch` is
/// the stacked parent's branch, if any.
pub(super) fn stacked_compare_ref(
    base_branch: Option<String>,
    default: &crate::session_push::TrackedDefault,
    resolves: impl Fn(&str) -> bool,
) -> String {
    base_branch
        .filter(|branch| *branch != default.branch)
        .map(|branch| format!("refs/remotes/{}/{branch}", default.remote))
        .filter(|compare| resolves(compare))
        .unwrap_or_else(|| default.tracking_ref.clone())
}
