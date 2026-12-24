//! Cached retrieval.

use super::*;

/// Where an answer came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Served {
    /// Computed now. `stored` is false when it raced a concurrent change and
    /// was not cached.
    Fresh { stored: bool },
    /// From the cache: computed at `computed_ms`, when the store's capture
    /// generation was `generation`. Its key still matches every input now.
    Cache { computed_ms: i64, generation: i64 },
}

/// An answer from [`retrieve_cached`].
#[derive(Debug, Clone)]
pub struct CachedContext {
    pub record: Vec<u8>,
    pub id: RecordId,
    pub cache_key: String,
    /// Contribution IDs in rank order.
    pub contributions: Vec<String>,
    pub served: Served,
}

impl CachedContext {
    /// As for a fresh answer: complete within profile, exact and not cut.
    /// A cached answer says no more than it did when it was computed, and
    /// cache absence is never evidence of anything.
    pub fn absence_is_evidence(&self) -> bool {
        let Ok(Value::Object(record)) = canonical_json::parse(&self.record) else {
            return false;
        };
        let is = |name: &str, expected: &str| matches!(record.get(name), Some(Value::String(value)) if value == expected);
        is("coverage", "complete_within_profile")
            && is("freshness", "exact")
            && is("limits", "within_limits")
    }
}

/// Retrieve a bounded context for `query`, from the cache when its key
/// still holds.
///
/// The key commits to the query, the version of every posting the answer
/// depends on (including postings that are empty, so a new match under them
/// changes it), the broad-risk bucket, the visible unreadable contributions,
/// and the reader's visibility class and epoch. An unrelated change moves no
/// version the key covers, so the answer stays cached; anything that could
/// change the answer moves one and the next query computes it again.
pub fn retrieve_cached(
    store: &mut CollaborationStore,
    query: &ContextQuery,
    visibility: &dyn Visibility,
) -> Result<CachedContext, ContextError> {
    let answer = retrieve_with(
        store,
        query,
        visibility,
        Hooks {
            after_load: &mut |_| {},
            after_refresh: &mut |_| {},
            before_store: &mut |_| {},
        },
        true,
    )?;
    Ok(match answer {
        Answer::Cached(hit) => hit,
        Answer::Fresh { context, stored } => CachedContext {
            served: Served::Fresh { stored },
            record: context.record,
            id: context.id,
            cache_key: context.cache_key,
            contributions: context.contributions,
        },
    })
}

/// [`MAX_CACHE_ENTRIES`], small under test so eviction is exercised.
pub(super) fn cache_limit() -> i64 {
    if cfg!(test) { 16 } else { MAX_CACHE_ENTRIES }
}
