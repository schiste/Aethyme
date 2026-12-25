//! The recorded state of a session branch push.

use super::*;

impl Broker {
    /// Where a session's branch stands against its remote-tracking ref.
    /// See [`SessionPushState`]; this never fetches or writes.
    pub fn session_push_state(&self, session_id: i64) -> Result<SessionPushState, BrokerOpError> {
        let session = self.store_ref().session(session_id)?;
        let repo = self.repo_handle();
        let default = tracked_default(repo);
        let (head, remote_oid) = self.session_push_tips(&session, default.as_ref())?;
        let unpushed = repo.commits_not_on_remotes(&head)?;
        Ok(SessionPushState {
            branch: session.branch,
            head_oid: head,
            remote_oid,
            unpushed_commits: u32::try_from(unpushed.len()).unwrap_or(u32::MAX),
            oldest_unpushed_at_ms: unpushed.last().map(|commit| commit.committed_at_ms),
        })
    }

    /// Read the local and fetched session-branch tips for a status decision.
    pub(crate) fn session_push_tips(
        &self,
        session: &Session,
        default: Option<&TrackedDefault>,
    ) -> Result<(String, Option<String>), BrokerOpError> {
        let repo = self.repo_handle();
        let remote = default.map_or("origin", |default| default.remote.as_str());
        let (head, remote_oid) = repo.resolve_commit_ref_pair(
            &format!("refs/heads/{}", session.branch),
            &format!("refs/remotes/{remote}/{}", session.branch),
        );
        let head = head.ok_or_else(|| BrokerOpError::SessionBranchMissing {
            session_id: session.id,
            branch: session.branch.clone(),
        })?;
        Ok((head, remote_oid))
    }

    /// Decide how to push `head` to the session branch when the remote
    /// branch is at `tip` (`None`: absent). A tip `head` contains is a plain
    /// push. Otherwise the branch was rewritten, and the lease may expect
    /// `tip` only when it is this session's own: the oid the last
    /// `broker push` recorded, or the proposed oid of a succeeded journaled
    /// push of this session to this branch on this remote. Anything else
    /// refuses before Git runs.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn push_path(
        &mut self,
        session_id: i64,
        branch: &str,
        remote: &str,
        coordination_key: &str,
        head: &str,
        recorded: Option<&str>,
        tip: Option<&str>,
    ) -> Result<PushPath, BrokerOpError> {
        let Some(tip) = tip else {
            return Ok(PushPath::FastForward);
        };
        if tip == head || self.repo_handle().is_ancestor(tip, head) {
            return Ok(PushPath::FastForward);
        }
        if recorded == Some(tip) {
            return Ok(PushPath::LeaseRecorded(tip.to_string()));
        }
        let branch_ref = format!("refs/heads/{branch}");
        let journaled = self
            .store()
            .session_git_write_details_mentioning(session_id, coordination_key, tip)?
            .iter()
            .any(|details| journal_records_push(details, &branch_ref, tip));
        if journaled {
            return Ok(PushPath::LeaseJournalProven(tip.to_string()));
        }
        Err(foreign_remote_tip_refusal(session_id, branch, remote, tip))
    }

    /// Keep the oid `broker push` leases against current when a session
    /// pushes its own branch through `broker advanced git`: record what that
    /// succeeded push sent, when it went to the remote `broker push` uses.
    /// Best-effort; `broker push` also proves such a push from the journal.
    pub(crate) fn note_session_branch_push(
        &mut self,
        session: &crate::Session,
        report: &CoordinatedOperationReport,
    ) {
        let branch_ref = format!("refs/heads/{}", session.branch);
        let Some(pushed) = report
            .pushed_refs
            .iter()
            .find(|pushed| pushed.destination_ref == branch_ref)
        else {
            return;
        };
        let Some(target) = report.resolved_target.as_ref() else {
            return;
        };
        let repo = self.repo_handle();
        let same_remote = tracked_default(repo).is_some_and(|default| {
            repo.resolve_remote_target(&default.remote, None)
                .is_ok_and(|resolved| resolved.coordination_key == target.coordination_key)
        });
        if same_remote {
            crate::warn_unrecorded(
                "record the session branch push for broker push",
                self.store()
                    .meta_set(&pushed_oid_key(session.id), &pushed.proposed_sha),
            );
        }
    }
}
