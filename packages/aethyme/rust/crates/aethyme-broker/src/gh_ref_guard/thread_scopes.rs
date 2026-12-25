//! Scope and fields of a review-thread mutation.

use super::*;

/// Safe scope and the two non-secret GraphQL field values retained in the
/// durable journal so a crashed operation's scope can be recomputed. Reply
/// bodies are still redacted.
pub(crate) fn review_thread_mutation_fields(args: &[String]) -> Option<(String, [usize; 2])> {
    let parsed = parsed_review_thread_request(args)?;
    if parsed.kind == ReviewThreadRequestKind::Lookup {
        return None;
    }
    Some((
        parsed.thread_id.to_string(),
        [
            parsed.query_value_index + 1,
            parsed.thread_id_value_index + 1,
        ],
    ))
}

pub(crate) fn review_thread_resource_scope(args: &[String]) -> Option<String> {
    let (thread_id, _) = review_thread_mutation_fields(args)?;
    let digest = format!("{:x}", Sha256::digest(thread_id.as_bytes()));
    Some(format!("pull/review-thread/{digest}"))
}
