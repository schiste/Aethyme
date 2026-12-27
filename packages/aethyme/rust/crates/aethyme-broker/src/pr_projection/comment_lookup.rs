//! Finding the owned comment among a pull request's comments.

use super::*;

/// Find the comment Aethyme owns among a pull request's comments.
///
/// Takes `(id, body)` pairs so the caller keeps its own `gh` JSON shape. The
/// *first* match wins: if a duplicate was ever created, editing the older one
/// consistently is better than alternating between them.
pub fn find_owned_comment<'a>(
    comments: impl IntoIterator<Item = (i64, &'a str)>,
) -> Option<OwnedComment> {
    comments
        .into_iter()
        .find(|(_, body)| body.contains(COMMENT_MARKER))
        .map(|(id, body)| OwnedComment {
            id,
            body: body.to_string(),
        })
}

/// The REST comment id, recovered from a comment's `url`.
///
/// `gh pr view --json comments` reports `id` as a GraphQL node id
/// (`IC_kwDOQ07FcM8AAAABUHRMPQ`) and never as a number, while the endpoint that
/// edits a comment -- `repos/<owner>/<name>/issues/comments/<id>` -- takes the
/// REST integer. That integer appears nowhere in the payload except the
/// `#issuecomment-<id>` fragment of the comment's own URL, so this is where it
/// has to come from.
///
/// Reading the node id as a number instead is not a parse that fails loudly: it
/// yields "no comments at all", which is indistinguishable from a pull request
/// Aethyme has never commented on -- and the projection answers that by writing
/// a fresh comment, every sweep, forever.
pub fn rest_comment_id(url: &str) -> Option<i64> {
    url.rsplit_once("#issuecomment-")
        .and_then(|(_, id)| id.parse().ok())
}
