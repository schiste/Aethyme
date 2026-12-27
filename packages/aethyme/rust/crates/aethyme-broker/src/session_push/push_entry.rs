//! The entry points of a session push.

use super::*;

impl Broker {
    /// Publish a live session's own branch, and optionally open a pull request
    /// in the trusted repository-configured mode. See module docs for authorization.
    ///
    /// The push is decided against the tip the remote branch is believed to
    /// hold and re-checked against the tip read under the push lock. When the
    /// two differ, nothing is pushed and the push is decided once more against
    /// the tip actually read; a second difference refuses.
    pub fn push_session(
        &mut self,
        session_id: i64,
        open_pr: bool,
    ) -> Result<SessionPushReport, BrokerOpError> {
        self.push_session_with(session_id, open_pr, true)
    }

    /// [`Self::push_session`]; `freshen: false` never rewrites the branch
    /// first (a read-only snapshot open).
    pub fn push_session_with(
        &mut self,
        session_id: i64,
        open_pr: bool,
        freshen: bool,
    ) -> Result<SessionPushReport, BrokerOpError> {
        use crate::session_freshen::{FreshenReport, FreshenStage};
        let push_started = std::time::Instant::now();
        // One catch-up at a time per session, held through the push. Freshen
        // only a branch this push would be allowed to publish: an unauthorized
        // push or a non-session branch is refused untouched.
        let freshen_lock = if freshen {
            self.session_freshen_lock(session_id)
        } else {
            None
        };
        let admitted = freshen && self.push_admission_allows_freshen(session_id);
        let freshened = match freshen_not_run_reason(freshen, admitted, freshen_lock.is_some()) {
            None => {
                let outcome = self.freshen_session_branch(session_id, FreshenStage::Push);
                if let Some(reason) = outcome.refusal {
                    let error = refused(reason);
                    if open_pr {
                        self.record_failed_session_pr_push(
                            session_id,
                            push_started.elapsed(),
                            &error,
                        );
                    }
                    return Err(error);
                }
                outcome.report
            }
            Some(reason) => {
                crate::session_freshen::forget_freshening_fetch();
                FreshenReport::not_run(FreshenStage::Push, reason)
            }
        };
        let result = (|| {
            let tip = match self.push_session_attempt(session_id, open_pr, None)? {
                PushAttempt::Pushed(report) => return Ok(*report),
                PushAttempt::RemoteTipMoved { tip, .. } => tip,
            };
            crate::phase_telemetry::add("push_remote_tip_redecided", std::time::Duration::ZERO);
            match self.push_session_attempt(session_id, open_pr, Some(tip))? {
                PushAttempt::Pushed(report) => Ok(*report),
                PushAttempt::RemoteTipMoved { remote, tip } => {
                    let branch = self.store().session(session_id)?.branch;
                    let next = match tip.as_deref() {
                        Some(tip) => remote_tip_next_steps(session_id, &branch, &remote, tip),
                        None => format!(
                            "It was deleted; re-run `aethyme broker push --session {session_id}`"
                        ),
                    };
                    Err(refused(format!(
                        "remote branch {remote}/{branch} moved again while broker push waited for \
                         the push lock (it is now at {}); nothing was pushed. {next}",
                        tip.as_deref().unwrap_or("nothing"),
                    )))
                }
            }
        })();
        if open_pr && let Err(error) = &result {
            self.record_failed_session_pr_push(session_id, push_started.elapsed(), error);
        }
        result.map(|mut report| {
            report.freshened = Some(freshened);
            report
        })
    }

    /// Whether `broker push` would pass its own branch and authorization
    /// checks, so freshening never rewrites a branch the push then refuses.
    fn push_admission_allows_freshen(&mut self, session_id: i64) -> bool {
        let Ok(session) = self.store().session(session_id) else {
            return false;
        };
        if session.status.is_closed() || !Path::new(&session.worktree_path).is_dir() {
            return false;
        }
        let repo = self.repo_handle();
        let Some(default) = tracked_default(repo) else {
            return false;
        };
        if branch_refusal(&session.branch, &default.branch).is_some() {
            return false;
        }
        matches!(
            policy_text(repo, &default).and_then(|text| push_authorized_by(text.as_deref())),
            Ok(true)
        )
    }

    fn record_failed_session_pr_push(
        &mut self,
        session_id: i64,
        duration: std::time::Duration,
        error: &BrokerOpError,
    ) {
        let repository_root = self.main_root().to_path_buf();
        let session = self.store_ref().session(session_id).ok();
        let default = tracked_default(self.repo_handle());
        let mut event = crate::audit::NewBrokerEvent::new(
            crate::audit::BrokerStage::PrPush,
            crate::audit::BrokerOutcome::Error,
            i64::try_from(duration.as_millis()).unwrap_or(i64::MAX),
        );
        event.session_id = session.as_ref().map(|session| session.id);
        event.base_target_sha = default.map(|default| default.commit);
        if let Some(session) = session {
            event.head_commit_sha = self
                .repo_handle()
                .resolve_ref(&format!("refs/heads/{}", session.branch));
        }
        event.metadata = serde_json::json!({
            "pr_mode": "session",
            "requested_session_id": session_id,
            "failure_phase": "session_push",
            "error": error.to_string(),
        });
        crate::warn_unrecorded(
            "record failed pull request push telemetry",
            self.store().record_broker_event(&repository_root, event),
        );
    }
}
