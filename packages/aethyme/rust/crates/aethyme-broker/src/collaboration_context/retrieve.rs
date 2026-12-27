//! Retrieving context for a query.

use super::*;

pub(super) fn key_value(key: &[u8]) -> Value {
    let kind = match key[0] {
        TAG_PATH => "path",
        TAG_DIRECTORY => "directory",
        TAG_BROAD => return object(vec![("kind", text("broad_risk"))]),
        _ => "scope_ref",
    };
    object(vec![("kind", text(kind)), ("key", path_value(&key[1..]))])
}

/// What retrieval reads about one candidate besides its postings.
pub(super) struct Provenance {
    pub(super) seq: i64,
    pub(super) base: String,
    pub(super) result: String,
    pub(super) receipt: String,
    pub(super) durability: String,
    pub(super) until_ms: Option<i64>,
}

/// One live, visible contribution under a posting: its brief and retention
/// are part of the posting's version, so a re-brief or retention change
/// invalidates exactly the keys it is posted under.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Posted {
    pub(super) id: String,
    pub(super) brief: Option<String>,
    /// `None`: until released.
    pub(super) until_ms: Option<i64>,
}

/// Retrieve a bounded context for `query`.
pub fn retrieve(
    store: &mut CollaborationStore,
    query: &ContextQuery,
    visibility: &dyn Visibility,
) -> Result<ContributionContext, ContextError> {
    match retrieve_with(
        store,
        query,
        visibility,
        Hooks {
            after_load: &mut |_| {},
            after_refresh: &mut |_| {},
            before_store: &mut |_| {},
        },
        false,
    )? {
        Answer::Fresh { context, .. } => Ok(context),
        Answer::Cached(_) => unreachable!("the cache is not consulted"),
    }
}
