//! Pull request activity and milestone writes.

use super::*;

pub(super) fn upsert_pull_request_activity(
    tx: &Transaction<'_>,
    watch_id: i64,
    activity: &PullRequestActivityMetadata,
    now: i64,
) -> Result<(i64, bool), BrokerError> {
    let inserted = tx.execute(
        "INSERT OR IGNORE INTO pull_request_activities (
             watch_id, kind, provider_id, author, state, url,
             provider_updated_at, first_seen_at, last_seen_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)",
        params![
            watch_id,
            activity.kind.as_str(),
            activity.provider_id,
            activity.author,
            activity.state,
            activity.url,
            activity.updated_at,
            now,
        ],
    )? == 1;
    tx.execute(
        "UPDATE pull_request_activities
         SET author = ?4, state = ?5, url = ?6,
             provider_updated_at = ?7, last_seen_at = ?8
         WHERE watch_id = ?1 AND kind = ?2 AND provider_id = ?3",
        params![
            watch_id,
            activity.kind.as_str(),
            activity.provider_id,
            activity.author,
            activity.state,
            activity.url,
            activity.updated_at,
            now,
        ],
    )?;
    let id = tx.query_row(
        "SELECT id FROM pull_request_activities
         WHERE watch_id = ?1 AND kind = ?2 AND provider_id = ?3",
        params![watch_id, activity.kind.as_str(), activity.provider_id],
        |row| row.get(0),
    )?;
    Ok((id, inserted))
}

/// Record a pull request's own open and merge instants.
///
/// `MIN(COALESCE(existing, new), new)` rather than an unconditional overwrite:
/// the provider reports the same instant on every poll, but a watch that
/// started late can still recover the original `createdAt`, so a later poll must
/// never be able to make a milestone *later* than one already recorded. An
/// absent column is filled from the first poll that supplies it and then left
/// alone.
pub(super) fn upsert_pull_request_milestone_in_tx(
    tx: &Transaction<'_>,
    repository: &str,
    pr_number: i64,
    session_id: Option<i64>,
    opened_at: Option<i64>,
    merged_at: Option<i64>,
    now: i64,
) -> Result<(), BrokerError> {
    let first_seen_at = match (opened_at, merged_at) {
        (Some(opened), Some(merged)) => opened.min(merged),
        (Some(opened), None) => opened,
        (None, Some(merged)) => merged,
        (None, None) => now,
    };
    // `opened_at` and `merged_at` are updated only when this observation
    // supplies one. A merge poll carries `mergedAt` but not `createdAt`, and
    // SQLite's `MIN(a, NULL)` is NULL — so a single combined upsert would erase
    // the opening that an earlier poll recorded, which is exactly the field the
    // insights report needs in order to have a lifetime at all. Two guarded
    // updates keep each column first-seen-wins and never cleared.
    tx.execute(
        "INSERT INTO pull_request_milestones (
             repository, pr_number, session_id, opened_at, merged_at,
             first_seen_at, updated_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT (repository, pr_number) DO UPDATE SET
             session_id = COALESCE(session_id, ?3),
             first_seen_at = MIN(first_seen_at, ?6),
             updated_at = ?7",
        params![
            repository,
            pr_number,
            session_id,
            opened_at,
            merged_at,
            first_seen_at,
            now
        ],
    )?;
    if opened_at.is_some() {
        tx.execute(
            "UPDATE pull_request_milestones
             SET opened_at = MIN(COALESCE(opened_at, ?3), ?3)
             WHERE repository = ?1 AND pr_number = ?2",
            params![repository, pr_number, opened_at],
        )?;
    }
    if merged_at.is_some() {
        tx.execute(
            "UPDATE pull_request_milestones
             SET merged_at = MIN(COALESCE(merged_at, ?3), ?3)
             WHERE repository = ?1 AND pr_number = ?2",
            params![repository, pr_number, merged_at],
        )?;
    }
    if let Some(session_id) = session_id {
        tx.execute(
            "INSERT INTO pull_request_session_links
                 (repository, pr_number, session_id, linked_at, link_source)
             VALUES (?1, ?2, ?3, ?4, 'watch')
             ON CONFLICT DO NOTHING",
            params![repository, pr_number, session_id, now],
        )?;
    }
    Ok(())
}

/// `(repository, pr_number, opened_at, merged_at)` for one pull request, as
/// [`BrokerStore::pull_request_milestones`] returns it.
pub type PullRequestMilestoneRow = (String, i64, Option<i64>, Option<i64>);

/// End a session's open period of attention, if it has one.
///
/// Called from every path that closes a session, inside that path's
/// transaction, so a close and the end of its activity interval commit together.
///
/// A close within [`crate::insights::IDLE_GAP_MS`] of the last signal is the
/// agent finishing its own work, so the period runs to the close. A later close
/// is housekeeping — cleanup, the sweep, abandonment, often a day on — and the
/// period ends at its last signal, by the same rule that splits a period on a
/// long silence. A last signal after the close (a clock that disagreed) also
/// ends the period at that signal, never with a negative duration.
pub(super) fn close_open_activity_in_tx(
    conn: &Connection,
    session_id: i64,
    at_ms: i64,
) -> Result<usize, BrokerError> {
    Ok(conn.execute(
        "UPDATE session_activity
         SET ended_at = CASE
                 WHEN ?2 >= last_signal_at AND ?2 - last_signal_at <= ?3 THEN ?2
                 ELSE last_signal_at
             END,
             source = 'close'
         WHERE session_id = ?1 AND ended_at IS NULL",
        params![session_id, at_ms, crate::insights::IDLE_GAP_MS],
    )?)
}
