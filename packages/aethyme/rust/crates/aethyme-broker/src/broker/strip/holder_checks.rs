//! Whether a holder or a reused path keeps a closed checkout.

use super::*;

impl Broker {
    /// What a closed or cleaned session's recorded holder says about
    /// removing anything from its checkout: `None` when it does not keep it.
    /// Gone or never bound does not keep it; an unknown listing keeps it
    /// (`holder_unknown`); a live holder (same pid and start time) keeps it
    /// (`holder_alive`) unless it has since been bound to a newer session
    /// after this one's last activity and close: one long-lived agent
    /// process routinely starts many sessions in turn, and on the busiest
    /// repository 202 of the 207 closed or cleaned sessions whose holder
    /// was still running had that holder bound to a newer session. The same
    /// moved-on rule the stale lane applies (`holder_moved_on`). A process
    /// still in the checkout (working directory or open file) keeps it by
    /// the separate open-file check, which this never replaces.
    pub(crate) fn closed_checkout_holder_keep(
        &self,
        session: &Session,
        holders: &mut crate::session_holder::RecordedHolderProcessTable,
    ) -> Option<&'static str> {
        use crate::session_holder::RecordedHolderLiveness;
        let assessment = crate::session_holder::recorded_holder_liveness(
            self.store_ref(),
            session.id,
            holders,
            true,
        );
        match assessment.liveness {
            RecordedHolderLiveness::Unbound | RecordedHolderLiveness::Gone => None,
            RecordedHolderLiveness::Unknown => Some("holder_unknown"),
            RecordedHolderLiveness::Alive => {
                let activity = session
                    .last_activity_at
                    .max(session.closed_at.unwrap_or(0))
                    .max(session.cleanup_completed_at.unwrap_or(0));
                let moved_on = match self.store_ref().latest_session_holder_event(session.id) {
                    Ok(Some(event)) if Some(event.id) == assessment.binding_event_id => self
                        .holder_moved_on(session.id, &event, activity)
                        .ok()
                        .flatten(),
                    _ => None,
                };
                if moved_on.is_some() {
                    crate::phase_telemetry::add("checkout_holder_moved_on", Duration::ZERO);
                    None
                } else {
                    Some("holder_alive")
                }
            }
        }
    }

    /// Whether `session` is not the row that judges its path's folder
    /// ([`path_superseded_by`] over every row recorded for the path).
    pub(crate) fn path_superseded(&self, session: &Session) -> Result<bool, BrokerError> {
        let rows = self
            .store_ref()
            .sessions_at_worktree_path(&session.worktree_path)?;
        Ok(path_superseded_by(session, &rows))
    }

    /// What keeps `session`'s checkout `worktree`, checked under the
    /// lifecycle claim right before anything is moved out of it, because a
    /// `start --reuse` or a new session may have reopened or recreated the
    /// path since the checkout was judged: another open session at the
    /// path, another row that judges the folder ([`path_superseded_by`]), a
    /// live or unknown holder (when `check_holder`), a folder created after
    /// the last close recorded at the path, or a start holding the folder's
    /// reservation. `None` lets the move go on.
    pub(crate) fn reused_path_keep(
        &self,
        session: &Session,
        worktree: &Path,
        check_holder: bool,
    ) -> Option<&'static str> {
        self.reused_path_keep_proven(session, worktree, check_holder, false)
    }

    /// [`Self::reused_path_keep`], where `identity_proven` says the caller
    /// proved under its own claim that the folder is the session's checkout
    /// (a registered worktree on the session branch at the judged commit).
    /// That answers only a creation time the guard cannot decide: an open
    /// session has no recorded close to compare with, and a filesystem may
    /// report no creation time. A creation time that is known and later
    /// than the reference, another open or superseding row, a live holder
    /// and a start's reservation still keep the folder.
    pub(crate) fn reused_path_keep_proven(
        &self,
        session: &Session,
        worktree: &Path,
        check_holder: bool,
        identity_proven: bool,
    ) -> Option<&'static str> {
        let _span = crate::phase_telemetry::span("checkout_reused_path_check");
        match self
            .store_ref()
            .other_open_session_at_path(session.id, &session.worktree_path)
        {
            Ok(false) => {}
            Ok(true) => return Some("open_session"),
            Err(_) => return Some("open_session_unknown"),
        }
        let rows = match self
            .store_ref()
            .sessions_at_worktree_path(&session.worktree_path)
        {
            Ok(rows) => rows,
            Err(_) => return Some("open_session_unknown"),
        };
        if path_superseded_by(session, &rows) {
            return Some("leftover_superseded");
        }
        if check_holder {
            let mut holders = crate::session_holder::RecordedHolderProcessTable::default();
            if let Some(code) = self.closed_checkout_holder_keep(session, &mut holders) {
                return Some(code);
            }
        }
        let Some(closed_at) = session.closed_at.or(session.cleanup_completed_at) else {
            if identity_proven {
                return crate::start_reservation::path_is_reserved(self.main_root(), worktree)
                    .then_some("start_reserved");
            }
            return Some("creation_time_unknown");
        };
        // Every row at the path is closed or cleaned (an open one kept the
        // folder above), and the folder is judged through one of them: it
        // may have been created for any, so the last close recorded there
        // is the bound.
        let closed_at = rows
            .iter()
            .filter_map(|row| row.closed_at.or(row.cleanup_completed_at))
            .fold(closed_at, i64::max);
        // A folder born after the close is not the one the session left.
        // The reference never precedes a minute after the session's own
        // creation: Git creates the folder around the time the session row
        // is written, and a record whose close predates its creation (a
        // clock step, a rewritten row) must not read as a recreated folder.
        let reference = closed_at.max(session.created_at.saturating_add(CREATION_SLACK_MS));
        match checkout_created_ms(worktree) {
            Some(created) if created > reference => return Some("created_after_close"),
            Some(_) => {}
            None if identity_proven => {}
            None => return Some("creation_time_unknown"),
        }
        // The one definition of a start's reservation, shared with start and
        // every removal primitive.
        crate::start_reservation::path_is_reserved(self.main_root(), worktree)
            .then_some("start_reserved")
    }
}
