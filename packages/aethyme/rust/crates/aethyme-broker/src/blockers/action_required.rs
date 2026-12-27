//! Blockers from action-required notices.

use super::*;

impl Broker {
    pub(crate) fn session_action_required_blocker(
        &self,
        session_id: i64,
    ) -> Result<Option<Blocker>, BrokerOpError> {
        Ok(self.action_required_blocker(&self.store_ref().session(session_id)?))
    }

    // `blockers_action_required` cost about a second per full status on the
    // busiest repository with nothing under it, so each step has a span: the
    // session read, then per live session the notice probe in its checkout,
    // the idle strip marker comparison and any satisfied notice removal.
    pub(super) fn action_required_blockers(&self) -> Result<Vec<Blocker>, BrokerOpError> {
        let sessions = {
            let _span = crate::phase_telemetry::span("blockers_action_required_sessions");
            self.store_ref().live_sessions()?
        };
        Ok(sessions
            .iter()
            .filter_map(|session| self.action_required_blocker(session))
            .collect())
    }

    fn action_required_blocker(&self, session: &crate::Session) -> Option<Blocker> {
        if session.status.is_closed() {
            return None;
        }
        let notice = Path::new(&session.worktree_path).join(crate::merge::ACTION_REQUIRED_RELPATH);
        let step = crate::phase_telemetry::span("blockers_action_required_notice_probe");
        let notice_present = notice.is_file();
        let idle_notice = notice_present && crate::preparation::is_idle_strip_notice(&notice);
        drop(step);
        if notice_present && !idle_notice {
            return Some(Self::conflict_notice_blocker(session, &notice));
        }
        // The idle strip removed dependencies: the work is untouched and one
        // command rebuilds them. This holds whether or not the notice could
        // be written in the checkout (another notice, a tracked or unignored
        // path), and clears itself once the session is prepared again.
        let step = crate::phase_telemetry::span("blockers_action_required_strip_marker");
        let stripped = crate::preparation::stripped_since_prepared(self.main_root(), session.id);
        drop(step);
        if stripped {
            return Some(idle_strip_blocker(
                session.id,
                idle_notice.then_some(notice.as_path()),
            ));
        }
        if idle_notice {
            let _span = crate::phase_telemetry::span("blockers_action_required_notice_clear");
            crate::warn_unrecorded(
                "clear a satisfied idle strip notice",
                std::fs::remove_file(&notice),
            );
        }
        None
    }

    fn conflict_notice_blocker(session: &crate::Session, notice: &Path) -> Blocker {
        Blocker {
            id: format!("action:{}", session.id),
            kind: BlockerKind::ActionRequired,
            scope: BlockerScope::Repo,
            cause: format!(
                "session {}'s submission conflicted; {} names the files, the blocking \
                 session, and the rebase steps",
                session.id,
                notice.display()
            ),
            session_id: Some(session.id),
            clear: format!("aethyme broker submit --session {}", session.id),
            safe_to_clear_automatically: false,
            inspect: None,
        }
    }
}
