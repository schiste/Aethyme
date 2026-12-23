//! One rule's walk over its table, a window of row ids at a time.

use std::time::{Duration, Instant};

use rusqlite::{Connection, params};

use super::rules::{DAY_MS, Rule};

/// A transaction that held the write lock longer halves the next batch.
const LONG_HOLD: Duration = Duration::from_millis(250);
/// One shorter than this doubles it, up to the limit.
const SHORT_HOLD: Duration = Duration::from_millis(50);
/// The longest pause after a batch.
const MAX_PAUSE: Duration = Duration::from_millis(500);

/// How far a rule's walk got.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub(super) struct Position {
    #[serde(default)]
    pub(super) cursor: i64,
    #[serde(default)]
    started_ms: i64,
    /// Every row old enough was looked at; younger ones follow the cursor.
    #[serde(default)]
    caught_up: bool,
}

#[derive(Clone, Copy)]
pub(super) struct Bounds {
    pub(super) limits: super::Limits,
    pub(super) now: i64,
    pub(super) cutoff: i64,
    pub(super) deadline: Instant,
}

/// What one walk did.
#[derive(Debug, Clone, Default, serde::Serialize)]
pub(super) struct Walked {
    pub(super) deleted: u64,
    batches: u64,
    /// The longest time one batch held the write lock.
    max_hold_ms: u64,
    /// Every row old enough was looked at.
    pub(super) finished: bool,
    pub(super) failed: bool,
}

pub(super) fn walk(
    conn: &mut Connection,
    rule: &Rule,
    position: &mut Position,
    bounds: Bounds,
) -> Walked {
    let elapsed = bounds.now.saturating_sub(position.started_ms);
    if position.started_ms == 0
        || (position.caught_up && !(0..rule.again_after_days * DAY_MS).contains(&elapsed))
    {
        *position = Position {
            started_ms: bounds.now,
            ..Position::default()
        };
    }
    position.caught_up = false;
    let mut walked = Walked::default();
    if let Err(error) = steps(conn, rule, position, bounds, &mut walked) {
        // A busy database or a failed read ends the walk; the cursor stays
        // before the window it was in.
        walked.failed = true;
        crate::phase_telemetry::add("record_retention_failed", Duration::ZERO);
        crate::warn_unrecorded("expire old broker records", Err::<(), _>(error));
    }
    position.caught_up = walked.finished;
    walked
}

fn steps(
    conn: &mut Connection,
    rule: &Rule,
    position: &mut Position,
    bounds: Bounds,
    walked: &mut Walked,
) -> rusqlite::Result<()> {
    let (table, expired) = (rule.table, rule.expired);
    let mut batch = bounds.limits.batch;
    loop {
        let from = position.cursor;
        let (to, reached_young, ids) = {
            let _span = crate::phase_telemetry::span("record_retention_select");
            let last: Option<i64> = conn.query_row(
                &format!(
                    "SELECT MAX(id) FROM (SELECT rowid AS id FROM {table}
                     WHERE rowid > ?1 ORDER BY rowid LIMIT ?2)"
                ),
                params![from, bounds.limits.window],
                |row| row.get(0),
            )?;
            let Some(last) = last else {
                walked.finished = true;
                return Ok(());
            };
            // A time in the future (a clock that was wrong) is not young: it
            // would stop the walk there for good.
            let young: Option<i64> = match rule.time_column {
                Some(time) => conn.query_row(
                    &format!(
                        "SELECT MIN(rowid) FROM {table} WHERE rowid > ?1 AND rowid <= ?2
                         AND {time} >= ?3 AND {time} <= ?4"
                    ),
                    params![from, last, bounds.cutoff, bounds.now],
                    |row| row.get(0),
                )?,
                None => None,
            };
            let to = young.map_or(last, |id| id - 1);
            let mut statement = conn.prepare(&format!(
                "SELECT r.rowid FROM {table} AS r WHERE r.rowid > ?2 AND r.rowid <= ?3
                 AND ?1 IS NOT NULL AND {expired}"
            ))?;
            let ids = statement
                .query_map(params![bounds.cutoff, from, to], |row| row.get::<_, i64>(0))?
                .collect::<rusqlite::Result<Vec<i64>>>()?;
            (to, young.is_some(), ids)
        };
        let mut rest = ids.as_slice();
        while !rest.is_empty() {
            // At least one batch per run, however long the look took.
            if walked.batches > 0
                && (Instant::now() >= bounds.deadline
                    || walked.deleted >= bounds.limits.rows_per_rule)
            {
                return Ok(());
            }
            let (now, later) = rest.split_at(batch.min(rest.len()));
            let held = delete(conn, rule, now, bounds.cutoff, walked)?;
            rest = later;
            batch = if held > LONG_HOLD {
                (batch / 2).max(1)
            } else if held < SHORT_HOLD {
                (batch * 2).min(bounds.limits.batch)
            } else {
                batch
            };
            // Whoever waited for the lock gets as long as the batch took.
            let _span = crate::phase_telemetry::span("record_retention_pause");
            std::thread::sleep(held.min(MAX_PAUSE));
        }
        position.cursor = to.max(from);
        if reached_young {
            walked.finished = true;
            return Ok(());
        }
        if Instant::now() >= bounds.deadline {
            return Ok(());
        }
    }
}

/// Delete `ids` in one transaction, each only if it is still expired. How
/// long the transaction held the write lock.
fn delete(
    conn: &mut Connection,
    rule: &Rule,
    ids: &[i64],
    cutoff: i64,
    walked: &mut Walked,
) -> rusqlite::Result<Duration> {
    let _span = crate::phase_telemetry::span("record_retention_delete");
    let ids = ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
    let sql = format!(
        "DELETE FROM {} AS r WHERE r.rowid IN ({ids}) AND ?1 IS NOT NULL AND {}",
        rule.table, rule.expired
    );
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let started = Instant::now();
    let deleted = tx.execute(&sql, [cutoff])?;
    tx.commit()?;
    let held = started.elapsed();
    walked.deleted += deleted as u64;
    walked.batches += 1;
    walked.max_hold_ms = walked
        .max_hold_ms
        .max(u64::try_from(held.as_millis()).unwrap_or(u64::MAX));
    Ok(held)
}
