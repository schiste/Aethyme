//! Whether one ref may be deleted.

use super::*;

impl crate::Broker {
    /// The rule for one ref.
    pub(super) fn judge_ref(
        &self,
        entry: &RefEntry,
        archive_sessions: Option<&BTreeSet<i64>>,
        now: i64,
        sessions: &mut Sessions<'_>,
    ) -> Verdict {
        use crate::SessionCleanupState as State;
        let prefix = match entry.kind {
            Kind::Snapshot => SNAPSHOT_PREFIX,
            Kind::Retired => RETIRED_PREFIX,
            _ => PREREQUISITE_PREFIX,
        };
        let Some(id) = session_of(&entry.name, prefix) else {
            return Verdict::Keep("unparseable_name");
        };
        match entry.kind {
            Kind::Snapshot => {
                let Some(session) = sessions.get(id) else {
                    return Verdict::Keep("session_unknown");
                };
                if session.cleanup_state == State::Open {
                    return Verdict::Keep("session_open");
                }
                if checkout_folder_exists(session) {
                    return Verdict::Keep("checkout_exists");
                }
                // Aged from the snapshot's own creation, and from the time
                // its checkout went (a cleaned session's time), never from
                // the close alone: a session closed 100 days ago is
                // snapshotted when it is retired, and that snapshot may be
                // the only copy of its work. Unreadable: kept.
                let Some(created) = entry.created_ms else {
                    return Verdict::Keep("created_time_unknown");
                };
                let Some(closed) = session.closed_at.or(session.cleanup_completed_at) else {
                    return Verdict::Keep("close_time_unknown");
                };
                let anchor = created
                    .max(closed)
                    .max(session.cleanup_completed_at.unwrap_or(i64::MIN));
                if expired(anchor, now) {
                    Verdict::Remove
                } else {
                    Verdict::Keep("young")
                }
            }
            Kind::Retired => {
                let Some(session) = sessions.get(id) else {
                    return Verdict::Keep("session_unknown");
                };
                if session.cleanup_state != State::Cleaned {
                    return Verdict::Keep("session_not_cleaned");
                }
                match cleaned_or_closed_at(session) {
                    Some(at) if expired(at, now) => Verdict::Remove,
                    _ => Verdict::Keep("young"),
                }
            }
            _ => {
                let Some(archive_sessions) = archive_sessions else {
                    return Verdict::Keep("archive_listing_incomplete");
                };
                if archive_sessions.contains(&id) {
                    return Verdict::Keep("archive_present");
                }
                let Some(session) = sessions.get(id) else {
                    return Verdict::Keep("session_unknown");
                };
                if session.cleanup_state == State::Open {
                    return Verdict::Keep("session_open");
                }
                match cleaned_or_closed_at(session) {
                    Some(at) if expired(at, now) => Verdict::Remove,
                    Some(_) => Verdict::Keep("young"),
                    // No time to judge by: never removed.
                    None => Verdict::Keep("age_unknown"),
                }
            }
        }
    }
}
