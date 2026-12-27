//! The most recent refusal of a review.

use super::*;

/// How the most recent attempt at one dimension ended, when it ended in a
/// classified refusal.
///
/// Deliberately only the *most recent* row. A quota refusal from last week says
/// nothing about the provider's budget today, and a routing edge that read it
/// would pin the dimension to the expensive backend for good. Once any later
/// attempt exists -- requested, running, or completed -- the refusal is history
/// and this returns `None`, so the edge un-takes itself the moment the provider
/// answers again (#175).
///
/// An `unknown` refusal returns `Some(RefusalClass::Unknown)` rather than
/// `None`: it genuinely refused, and whether that is worth an escape is the
/// policy's decision to make, not this function's.
pub fn last_refusal(rows: &[ReviewRequest], review_type: &str) -> Option<RefusalClass> {
    let latest = rows
        .iter()
        .filter(|row| row.review_type == review_type)
        .max_by_key(|row| {
            (
                row.requested_at
                    .or(row.completed_at)
                    .unwrap_or(row.updated_at),
                row.id,
            )
        })?;
    if latest.state != ReviewRequestState::Abandoned {
        return None;
    }
    ReviewRefusal::parse(latest.detail.as_deref()?).map(|refusal| refusal.class)
}
