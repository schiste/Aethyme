//! Assembling one answer.

use super::*;

mod budgeted;
mod details;
mod finishing;
mod matching;
mod material;
mod request;

use budgeted::{ItemSources, encode_within_budget};
use details::read_details;
use finishing::{Fitted, Stamp, finish_fresh};
use matching::{ReadInputs, read_index};
use material::{candidates_for, load_briefs};
use request::{Analysed, analyse, checked_scope, query_value};

pub(super) fn retrieve_with(
    store: &mut CollaborationStore,
    query: &ContextQuery,
    visibility: &dyn Visibility,
    mut hooks: Hooks<'_>,
    use_cache: bool,
) -> Result<Answer, ContextError> {
    let _archive = archive_read(store)?;
    let _response = crate::collaboration_sensitive::response_use(store)
        .map_err(crate::collaboration_archive::ArchiveError::from)?;
    let scope = checked_scope(query)?;
    ensure_revocation_triggers(store.read_connection())?;
    let now = crate::clock::epoch_ms();
    let unreadable: Vec<String> = refresh_index(store, now, &mut hooks)?
        .into_iter()
        .filter(|id| visibility.visible(id))
        .collect();
    let Analysed {
        summaries: analysis,
        scoped,
        producer_statuses,
        related_truncated,
    } = analyse(store, query, &scope)?;
    let related: Vec<(Vec<u8>, String)> = analysis
        .iter()
        .flat_map(|summary| summary.related.iter().cloned())
        .collect();
    let keys = dependency_keys(&scope, &related);
    (hooks.after_refresh)(store);
    let query_value = query_value(query, &scope, producer_statuses);

    // One read transaction: postings, versions, candidates and provenance
    // all come from the same index state.
    let connection = store.read_connection();
    connection.execute_batch("BEGIN DEFERRED")?;
    let read = read_index(
        connection,
        &ReadInputs {
            scope: &scope,
            keys: &keys,
            query_value: &query_value,
            scoped: &scoped,
            unreadable: &unreadable,
            visibility,
            now,
            use_cache,
        },
    );
    connection.execute_batch("COMMIT")?;
    let (
        details,
        stale_index,
        candidates_truncated,
        cache_key,
        dependencies,
        broad_risk,
        computed_generation,
        computed_revocation,
    ) = match read? {
        Read::Hit(hit) => {
            touch(store, &hit.cache_key, now)?;
            return Ok(Answer::Cached(hit));
        }
        Read::Fresh {
            details,
            stale_index,
            candidates_truncated,
            cache_key,
            dependencies,
            broad_risk,
            generation,
            revocation,
        } => (
            details,
            stale_index,
            candidates_truncated,
            cache_key,
            dependencies,
            broad_risk,
            generation,
            revocation,
        ),
    };
    let raced = !stale_index.is_empty();

    let material = load_briefs(store, details, &unreadable, stale_index)?;
    let candidates = candidates_for(&material);
    let selection = select(
        &SelectionQuery {
            scope: scope.clone(),
            has_source: query.source.is_some(),
            analysis,
            budget: query.budget,
            unreadable: material.unreadable.clone(),
            related_truncated,
            candidates_truncated,
        },
        &candidates,
    );

    // The dependency list itself stays out of the record: it can be long,
    // and the key already commits to it.
    let cache = object(vec![
        ("key", text(&cache_key)),
        ("visibility_epoch", text(&visibility.epoch().to_string())),
        ("dependencies", integer(dependencies)),
        ("broad_risk", integer(broad_risk)),
    ]);

    let sources = ItemSources {
        details: &material.details,
        briefs: &material.briefs,
        source: query.source.as_ref(),
    };
    let (bytes, selection) = encode_within_budget(
        &sources,
        &query_value,
        &cache,
        visibility.name(),
        query.budget.max_bytes,
        selection,
    )?;
    finish_fresh(
        store,
        Fitted {
            bytes,
            selection,
            cache_key,
            cacheable: !raced && !material.brief_lost,
            details: &material.details,
        },
        Stamp {
            visibility,
            computed_ms: now,
            generation: computed_generation,
            revocation: computed_revocation,
        },
        &mut hooks,
        use_cache,
    )
}
