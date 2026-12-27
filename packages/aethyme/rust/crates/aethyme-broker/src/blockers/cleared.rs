//! Recording what was cleared.

use super::*;

impl Broker {
    pub(super) fn record_cleared(
        &mut self,
        request: &UnblockRequest,
        kind: BlockerKind,
        detail: serde_json::Value,
    ) -> Result<(), BrokerOpError> {
        let payload = serde_json::json!({
            "id": request.id,
            "kind": kind.as_str(),
            "reason": request.reason,
            "detail": detail,
        });
        self.store()
            .append_event(BLOCKER_CLEARED, None, Some(&payload.to_string()))?;
        Ok(())
    }

    pub(super) fn action_required_path(
        &mut self,
        session_id: i64,
    ) -> Result<PathBuf, BrokerOpError> {
        let session = self.store().session(session_id)?;
        Ok(Path::new(&session.worktree_path).join(crate::merge::ACTION_REQUIRED_RELPATH))
    }

    /// Every identity under which this repository's remote writes are
    /// journaled on the host ledger.
    pub(super) fn repository_coordination_keys(&self) -> Vec<String> {
        let mut keys = vec![format!("local:{}", self.main_root().display())];
        if let Ok(repo) = GitRepo::discover(self.main_root())
            && let Ok(target) = repo.resolve_remote_target("origin", None)
        {
            keys.push(target.coordination_key);
        }
        if let Ok(pending) = self.store_ref().pending_coordinated_operations() {
            keys.extend(pending.into_iter().map(|operation| operation.repository));
        }
        keys.sort();
        keys.dedup();
        keys
    }

    pub(super) fn origin_fingerprint(&self) -> String {
        GitRepo::discover(self.main_root())
            .map(|repo| crate::gates::git_origin_fingerprint(&repo))
            .unwrap_or_default()
    }
}
