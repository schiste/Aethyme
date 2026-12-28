//! Naming a fresh answer and storing it.

use super::*;

/// An answer encoded within its budget.
pub(super) struct Fitted<'a> {
    pub(super) bytes: Vec<u8>,
    pub(super) selection: Selection,
    pub(super) cache_key: String,
    /// False when the answer raced a change, so its key does not describe it.
    pub(super) cacheable: bool,
    pub(super) details: &'a [Detail],
}

/// The state the answer was computed at, checked again before it is stored.
pub(super) struct Stamp<'a> {
    pub(super) visibility: &'a dyn Visibility,
    pub(super) computed_ms: i64,
    pub(super) generation: i64,
    pub(super) revocation: ReaderRevocation,
}

pub(super) fn finish_fresh(
    store: &mut CollaborationStore,
    fitted: Fitted<'_>,
    stamp: Stamp<'_>,
    hooks: &mut Hooks<'_>,
    use_cache: bool,
) -> Result<Answer, ContextError> {
    let Fitted {
        bytes,
        selection,
        cache_key,
        cacheable,
        details,
    } = fitted;
    let id = Record::decode(&bytes, &[&CONTEXT_SCHEMA])
        .expect("a context result encodes to a valid record")
        .id();
    let contributions = selection
        .items
        .iter()
        .map(|selected| details[selected.candidate].0.clone())
        .collect();
    // Each returned contribution with the brief this answer used: a
    // row is stored only if they are all still so when it is written.
    let members: Vec<(String, Option<String>)> = selection
        .items
        .iter()
        .map(|selected| {
            let (id, _, _, brief) = &details[selected.candidate];
            (id.clone(), brief.as_ref().map(|(brief, _)| brief.clone()))
        })
        .collect();
    let context = ContributionContext {
        record: bytes,
        id,
        cache_key,
        selection,
        contributions,
        cacheable,
    };
    if use_cache && cacheable {
        (hooks.before_store)(store);
    }
    let stored = use_cache
        && cacheable
        && store_answer(
            store,
            &context,
            &members,
            stamp.visibility,
            stamp.computed_ms,
            stamp.generation,
            &stamp.revocation,
        )?;
    Ok(Answer::Fresh { context, stored })
}
