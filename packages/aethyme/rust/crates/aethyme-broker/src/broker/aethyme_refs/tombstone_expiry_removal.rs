//! Removing expired tombstones.

use super::*;

impl crate::Broker {
    /// Remove the tombstones of cleaned sessions that have expired, a page of
    /// sessions per pass from the cursor.
    pub(super) fn expire_tombstones(
        &self,
        snapshot_sessions: &BTreeSet<i64>,
        cursor: &mut Cursor,
        limits: Limits,
        now: i64,
        deadline: Instant,
        report: &mut AethymeRefsReport,
    ) {
        let _span = crate::phase_telemetry::span("ref_backlog_aethyme_tombstones");
        let Ok(page) = self
            .store_ref()
            .cleaned_spawned_sessions_after(cursor.tombstones_after, limits.tombstone_sessions)
        else {
            report.rule.skip("tombstone_sessions_unreadable");
            return;
        };
        let full_page = page.len() >= limits.tombstone_sessions;
        let mut last = cursor.tombstones_after;
        let mut interrupted = false;
        for session in &page {
            if Instant::now() >= deadline {
                interrupted = true;
                break;
            }
            last = session.id;
            let path = Path::new(&session.worktree_path);
            let note = match tombstone::read_checkout_tombstone(path) {
                Ok(Some(note)) => note,
                Ok(None) => continue,
                Err(_) => {
                    report.examine(Kind::Tombstone);
                    report.keep(Kind::Tombstone, "unreadable");
                    continue;
                }
            };
            report.examine(Kind::Tombstone);
            let aged = cleaned_or_closed_at(session).is_some_and(|at| expired(at, now));
            let archive_is_gone =
                tombstone::note_archive(&note).is_none_or(|archive| archive_gone(&archive));
            let snapshot_is_gone = !snapshot_sessions.contains(&session.id);
            // Nothing left to name is not enough on its own right after the
            // retirement: a snapshot that failed or is not written yet looks
            // the same. The retirement deadline's three days must have passed.
            let settled = cleaned_or_closed_at(session)
                .is_some_and(|at| now.saturating_sub(at) >= SETTLED_MS);
            if !(aged || (archive_is_gone && snapshot_is_gone && settled)) {
                let reason = if !archive_is_gone {
                    "archive_present"
                } else if !snapshot_is_gone {
                    "snapshot_present"
                } else {
                    "young"
                };
                report.keep(Kind::Tombstone, reason);
                continue;
            }
            if tombstone::remove_checkout_tombstone_holding(path, &note) {
                report.removed(Kind::Tombstone, 1);
            } else {
                report.keep(Kind::Tombstone, "remove_failed");
            }
        }
        cursor.tombstones_after = if full_page || interrupted { last } else { 0 };
    }
}
