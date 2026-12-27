//! Refusing other sessions' branches.

use super::*;

impl Broker {
    /// Refuse a destructive operation on a branch that belongs to another
    /// live session, unless `cross_session` names exactly that session.
    /// Returns the session the caller was allowed to cross into.
    pub(super) fn refuse_foreign_session_branches(
        &mut self,
        request: &CoordinatedCommand,
        effect: OperationEffect,
        gh_targets: GhRefTargets,
    ) -> Result<Option<i64>, BrokerOpError> {
        let parsed_push = if request.provider == OperationProvider::Git {
            match git_push_branch_targets(&request.args) {
                Ok(parsed) => parsed,
                Err(why) => {
                    return Err(BrokerOpError::InvalidCoordinatedOperation {
                        reason: format!(
                            "cannot safely classify this git push's ref targets ({why}); it may \
                             rewrite a shared or session-owned branch. Nothing was run."
                        ),
                    });
                }
            }
        } else {
            None
        };
        let has_git_branch_targets = parsed_push
            .as_ref()
            .is_some_and(|targets| !targets.all().is_empty());
        if effect != OperationEffect::Destructive
            && gh_targets.is_empty()
            && !has_git_branch_targets
        {
            return match request.cross_session {
                Some(_) => Err(BrokerOpError::InvalidCoordinatedOperation {
                    reason: "--cross-session applies only to a destructive operation".into(),
                }),
                None => Ok(None),
            };
        }
        // Branches this command deletes or rewrites, and branches it only
        // advances (a merge's base).
        // Git: every destination is attributed, but only a deleted or forced
        // one is a rewrite; a plain fast-forward push to main is an advance.
        let git_targets = match request.provider {
            OperationProvider::Git => parsed_push.as_ref().map_or_else(
                || destructive_branch_targets(request.provider, &request.args),
                GitPushBranchTargets::all,
            ),
            OperationProvider::Github => Vec::new(),
        };
        let mut rewrites = match request.provider {
            OperationProvider::Git => parsed_push.as_ref().map_or_else(
                || git_rewritten_branches(&request.args),
                |targets| targets.rewrite.clone(),
            ),
            OperationProvider::Github => Vec::new(),
        };
        let mut advances: Vec<String> = git_targets
            .into_iter()
            .filter(|target| !rewrites.contains(target))
            .collect();
        rewrites.extend(gh_targets.rewrite);
        advances.extend(gh_targets.advance);
        // The default and integration branches are shared: never a session's
        // own, and never deleted or rewritten through the broker. Matching is
        // by exact branch name against the repository's own resolution, never
        // against a session record. Unresolvable means no exemption.
        let shared = self.shared_branches();
        if let Some(protected) = rewrites.iter().find(|target| shared.contains(*target)) {
            return Err(BrokerOpError::InvalidCoordinatedOperation {
                reason: format!(
                    "refusing to delete or rewrite {protected}: it is the repository's shared \
                     default or integration branch, which no broker operation may delete, \
                     force-update or rebase. Nothing was run."
                ),
            });
        }
        // Advancing a shared branch (merging into main) is ordinary; it is
        // only never attributed to a session that happens to record it.
        let targets: Vec<String> = rewrites
            .into_iter()
            .chain(
                advances
                    .into_iter()
                    .filter(|target| !shared.contains(target)),
            )
            .collect();
        let owners: Vec<crate::Session> = if targets.is_empty() {
            Vec::new()
        } else {
            self.store()
                .live_sessions()?
                .into_iter()
                .filter(|session| {
                    session.id != request.session_id
                        && !session.status.is_closed()
                        && targets.contains(&session.branch)
                })
                .collect()
        };
        match (owners.as_slice(), request.cross_session) {
            ([], None) => Ok(None),
            ([], Some(id)) => Err(BrokerOpError::InvalidCoordinatedOperation {
                reason: format!(
                    "--cross-session {id} names no live session whose branch this command deletes or rewrites"
                ),
            }),
            ([owner], Some(id)) if owner.id == id => Ok(Some(id)),
            (owners, _) => {
                let owner = owners
                    .iter()
                    .find(|owner| Some(owner.id) != request.cross_session)
                    .unwrap_or(&owners[0]);
                Err(BrokerOpError::InvalidCoordinatedOperation {
                    reason: format!(
                        "refusing a destructive operation from session {}: branch {} belongs to live session {} ({:?}). \
                         Run it from session {}, or, with the operator's confirmation, add --cross-session {}",
                        request.session_id, owner.branch, owner.id, owner.task, owner.id, owner.id
                    ),
                })
            }
        }
    }
}
