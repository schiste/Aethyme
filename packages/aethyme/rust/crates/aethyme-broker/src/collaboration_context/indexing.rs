//! Keeping the context index current.

use super::*;

fn live_contributions(
    connection: &rusqlite::Connection,
    now: i64,
) -> rusqlite::Result<BTreeSet<String>> {
    connection
        .prepare(&format!(
            "SELECT c.lineage_record_id FROM retained_contributions c WHERE {}",
            LIVE.replace("?1", "c.lineage_record_id")
                .replace("?2", "?1")
        ))?
        .query_map([now], |row| row.get(0))?
        .collect()
}

/// Bring the derived index up to date: post every live contribution not yet
/// indexed, and drop contributions that are no longer live. A contribution
/// that cannot be read is recorded with the current generation and not
/// read again until a later capture. Returns the live unreadable ones.
pub(super) fn refresh_index(
    store: &mut CollaborationStore,
    now: i64,
    hooks: &mut Hooks<'_>,
) -> Result<Vec<String>, ContextError> {
    rebuild_if_format_changed(store)?;
    let (live, settled, current) = {
        let connection = store.read_connection();
        let live = live_contributions(connection, now)?;
        let current = generation(connection)?;
        let mut settled: BTreeSet<String> = connection
            .prepare("SELECT lineage_record_id FROM context_indexed")?
            .query_map([], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        let waiting: BTreeSet<String> = connection
            .prepare("SELECT lineage_record_id FROM context_unreadable WHERE generation >= ?1")?
            .query_map([current], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        settled.extend(waiting);
        (live, settled, current)
    };
    let mut loaded = Vec::new();
    for contribution in live.difference(&settled) {
        loaded.push((contribution.clone(), load(store, contribution)?));
    }
    (hooks.after_load)(store);
    let transaction = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let indexed: BTreeSet<String> = transaction
        .prepare("SELECT lineage_record_id FROM context_indexed UNION SELECT lineage_record_id FROM context_unreadable")?
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    let live_now = live_contributions(&transaction, now)?;
    for gone in indexed.difference(&live_now) {
        forget(&transaction, gone)?;
    }
    for (contribution, loaded) in loaded {
        // The brief or the retention may have changed since it was read
        // outside this transaction; such a contribution waits for the next
        // query rather than being indexed with a stale brief.
        let brief_now: Option<String> = transaction
            .query_row(
                "SELECT brief_record_id FROM contribution_briefs WHERE lineage_record_id = ?1",
                [contribution.as_str()],
                |row| row.get(0),
            )
            .optional()?;
        if !live_now.contains(&contribution) {
            continue;
        }
        forget(&transaction, &contribution)?;
        let Some(loaded) = loaded else {
            transaction.execute(
                "INSERT INTO context_unreadable (lineage_record_id, generation) VALUES (?1, ?2)",
                (contribution.as_str(), current),
            )?;
            continue;
        };
        if brief_now != loaded.brief.as_ref().map(|(id, _)| id.clone()) {
            continue;
        }
        let mut keys = BTreeSet::new();
        for path in &loaded.changed {
            keys.insert(posting(TAG_PATH, path));
            let directory = parent(path);
            if !directory.is_empty() {
                keys.insert(posting(TAG_DIRECTORY, directory));
            }
        }
        if let Some((_, brief)) = &loaded.brief {
            for decision in &brief.decisions {
                keys.insert(posting(TAG_REF, decision.scope_ref.as_bytes()));
            }
        }
        if is_broad_risk(&loaded.changed) {
            keys.insert(vec![TAG_BROAD]);
        }
        for key in keys {
            transaction.execute(
                "INSERT OR IGNORE INTO context_postings (key, lineage_record_id) VALUES (?1, ?2)",
                (key, contribution.as_str()),
            )?;
        }
        transaction.execute(
            "INSERT INTO context_indexed (lineage_record_id, brief_record_id) VALUES (?1, ?2)",
            (contribution.as_str(), brief_now),
        )?;
    }
    let unreadable = transaction
        .prepare("SELECT lineage_record_id FROM context_unreadable ORDER BY lineage_record_id")?
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .filter(|id| live_now.contains(id))
        .collect();
    transaction.commit()?;
    Ok(unreadable)
}

/// The derived index and the cache are built by one [`CACHE_FORMAT`]. A
/// store whose index carries another (or none: built before the stamp, or
/// by an older binary) is rebuilt from the archive, and its cached answers
/// dropped, so a change to the dependency-key or broad-risk rules reaches
/// contributions indexed before it.
fn rebuild_if_format_changed(store: &mut CollaborationStore) -> Result<(), ContextError> {
    let stamped = |connection: &rusqlite::Connection| -> rusqlite::Result<bool> {
        Ok(connection
            .query_row(
                "SELECT value FROM meta WHERE key = ?1",
                [INDEX_FORMAT_KEY],
                |row| row.get::<_, String>(0),
            )
            .optional()?
            .as_deref()
            == Some(CACHE_FORMAT))
    };
    if stamped(store.read_connection())? {
        return Ok(());
    }
    let transaction = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    if !stamped(&transaction)? {
        transaction.execute_batch(
            "DELETE FROM context_postings;
             DELETE FROM context_indexed;
             DELETE FROM context_unreadable;
             DELETE FROM context_cache_members;
             DELETE FROM context_cache;",
        )?;
        transaction.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            (INDEX_FORMAT_KEY, CACHE_FORMAT),
        )?;
    }
    transaction.commit()?;
    Ok(())
}

pub(super) fn validate_scope_path(path: &[u8]) -> Result<(), ContextError> {
    let bad = path.is_empty()
        || path[0] == b'/'
        || path.contains(&0)
        || path
            .split(|b| *b == b'/')
            .any(|part| part.is_empty() || part == b"." || part == b"..");
    if bad {
        Err(ContextError::InvalidScopePath {
            path: String::from_utf8_lossy(path).into_owned(),
        })
    } else {
        Ok(())
    }
}
