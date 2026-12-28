//! Looking answers up and storing them.

use super::*;

/// The cached answer under `key`, if it may be served to this reader now.
/// The key already commits to the reader class and epoch; the checks here
/// are a second line: a row from another reader or epoch, past its refetch
/// bound, not a valid record, or naming a contribution this reader can no
/// longer see is never served.
pub(super) fn lookup(
    connection: &rusqlite::Connection,
    key: &str,
    visibility: &dyn Visibility,
    now: i64,
) -> Result<Option<CachedContext>, ContextError> {
    type Row = (String, i64, Vec<u8>, String, String, Option<i64>, i64, i64);
    let row: Option<Row> = connection
        .query_row(
            "SELECT visibility, epoch, record, record_id, contributions, refetch_after_ms,
                    computed_ms, generation
             FROM context_cache WHERE cache_key = ?1",
            [key],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                    row.get(7)?,
                ))
            },
        )
        .optional()?;
    let Some((reader, epoch, record, record_id, contributions, refetch, computed_ms, generation)) =
        row
    else {
        return Ok(None);
    };
    if reader != visibility.name() || Some(epoch) != epoch_of(visibility) {
        return Ok(None);
    }
    if refetch.is_some_and(|at| now >= at) {
        return Ok(None);
    }
    let Ok(decoded) = Record::decode(&record, &[&CONTEXT_SCHEMA]) else {
        return Ok(None);
    };
    if decoded.id().as_str() != record_id {
        return Ok(None);
    }
    let contributions: Vec<String> = contributions
        .split('\n')
        .filter(|id| !id.is_empty())
        .map(str::to_string)
        .collect();
    if contributions.iter().any(|id| !visibility.visible(id)) {
        return Ok(None);
    }
    Ok(Some(CachedContext {
        id: decoded.id(),
        record,
        cache_key: key.to_string(),
        contributions,
        served: Served::Cache {
            computed_ms,
            generation,
        },
    }))
}

/// Mark a served entry as used, at most once a minute.
pub(super) fn touch(
    store: &mut CollaborationStore,
    key: &str,
    now: i64,
) -> Result<(), ContextError> {
    store.connection().execute(
        "UPDATE context_cache SET last_used_ms = ?2 WHERE cache_key = ?1 AND last_used_ms < ?2 - 60000",
        rusqlite::params![key, now],
    )?;
    Ok(())
}

/// Store a fresh, cacheable answer under its key, then bound the cache:
/// entries of this reader class from another epoch go, and so do the least
/// recently used beyond [`MAX_CACHE_ENTRIES`].
///
/// Storing is a separate transaction from the read, so what the answer
/// carries is checked again under the write lock: every returned
/// contribution must still be indexed with the brief the answer used and be
/// live, and the reader class must not have been revoked since the answer
/// was computed. Otherwise nothing is stored (`false`), so a forget, a
/// re-brief or a revocation that lands in between can never bring a purged
/// answer back. A change to anything else in between only leaves a row no
/// later key reaches. `computed_ms` and `generation` are the answer's.
pub(super) fn store_answer(
    store: &mut CollaborationStore,
    context: &ContributionContext,
    members: &[(String, Option<String>)],
    visibility: &dyn Visibility,
    computed_ms: i64,
    generation: i64,
    computed_revocation: &ReaderRevocation,
) -> Result<bool, ContextError> {
    let now = computed_ms;
    let Some(epoch) = epoch_of(visibility) else {
        return Ok(false);
    };
    let cut_dependencies = context.selection.truncated_by.contains("candidates")
        || context.selection.truncated_by.contains("related_paths");
    let refetch = cut_dependencies.then_some(now + REFETCH_AFTER_MS);
    let transaction = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    if reader_revocation(&transaction, visibility.name())? != *computed_revocation {
        return Ok(false);
    }
    let live_now = crate::clock::epoch_ms();
    let mut still = transaction.prepare(&format!(
        "SELECT 1 FROM context_indexed i
         WHERE i.lineage_record_id = ?1 AND i.brief_record_id IS ?3 AND {}",
        LIVE
    ))?;
    for (member, brief) in members {
        if !still.exists(rusqlite::params![member, live_now, brief])? {
            return Ok(false);
        }
    }
    drop(still);
    let current = generation;
    transaction.execute(
        "DELETE FROM context_cache_members WHERE cache_key = ?1",
        [&context.cache_key],
    )?;
    transaction.execute(
        "DELETE FROM context_cache WHERE cache_key = ?1",
        [&context.cache_key],
    )?;
    transaction.execute(
        "INSERT INTO context_cache (cache_key, visibility, epoch, record, record_id, contributions,
                                    refetch_after_ms, computed_ms, generation, last_used_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?8)",
        rusqlite::params![
            context.cache_key,
            visibility.name(),
            epoch,
            context.record,
            context.id.as_str(),
            context.contributions.join("\n"),
            refetch,
            now,
            current,
        ],
    )?;
    for contribution in &context.contributions {
        transaction.execute(
            "INSERT OR IGNORE INTO context_cache_members (cache_key, lineage_record_id)
             VALUES (?1, ?2)",
            (&context.cache_key, contribution),
        )?;
    }
    transaction.execute(
        "DELETE FROM context_cache WHERE visibility = ?1 AND epoch <> ?2",
        rusqlite::params![visibility.name(), epoch],
    )?;
    transaction.execute(
        "DELETE FROM context_cache WHERE cache_key IN (
             SELECT cache_key FROM context_cache ORDER BY last_used_ms, cache_key
             LIMIT max(0, (SELECT count(*) FROM context_cache) - ?1))",
        [cache_limit()],
    )?;
    drop_orphan_members(&transaction)?;
    transaction.commit()?;
    Ok(true)
}

/// Where another process's release or re-brief can land during a query:
/// after the index refresh read contributions outside its write
/// transaction, and after the refresh, before the read transaction. Tests
/// act there; [`retrieve`] does nothing.
pub(super) struct Hooks<'a> {
    pub(super) after_load: &'a mut dyn FnMut(&mut CollaborationStore),
    pub(super) after_refresh: &'a mut dyn FnMut(&mut CollaborationStore),
    /// After the read, before a fresh answer is stored in the cache.
    pub(super) before_store: &'a mut dyn FnMut(&mut CollaborationStore),
}

/// A fresh answer, or one served from the cache.
pub(super) enum Answer {
    /// `stored`: whether the answer was written to the cache.
    Fresh {
        context: ContributionContext,
        stored: bool,
    },
    Cached(CachedContext),
}

/// What the read transaction found: a valid cached answer, or the material
/// for a fresh one.
pub(super) enum Read {
    Hit(CachedContext),
    Fresh {
        details: Vec<Detail>,
        stale_index: Vec<String>,
        candidates_truncated: bool,
        cache_key: String,
        dependencies: usize,
        broad_risk: usize,
        generation: i64,
        revocation: ReaderRevocation,
    },
}

/// One candidate read in detail: ID, changed paths, provenance and its
/// brief's record and archive digest.
pub(super) type Detail = (String, Vec<Vec<u8>>, Provenance, Option<(String, String)>);
