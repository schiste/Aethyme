//! Choosing between editing and creating the proof lane's pull request
//! comment, and the coordinated `gh` call that does it. Pure: the caller
//! lists the comments and performs the call.

use serde_json::Value;

use super::comment::COMMENT_MARKER;
use crate::PrProjectionAction;

/// What to do with the comment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Upsert {
    Create,
    /// The existing comment already says exactly this.
    Unchanged(i64),
    Update(i64),
}

/// Decide from `gh pr view --json comments`' `comments` array. The first
/// comment carrying the marker is ours. Its REST id comes from its `url`
/// (`gh` reports GraphQL node ids); a marked comment without a readable id
/// is an error, since creating beside it would repeat the comment on every
/// run.
pub fn choose(comments: &[Value], body: &str) -> Result<Upsert, String> {
    for comment in comments {
        let existing = comment["body"].as_str().unwrap_or_default();
        if !existing.contains(COMMENT_MARKER) {
            continue;
        }
        let url = comment["url"].as_str().unwrap_or("<no url>");
        let id = crate::rest_comment_id(url).ok_or_else(|| {
            format!("the proof comment's REST id cannot be read from its url ({url})")
        })?;
        return Ok(if existing.trim_end() == body.trim_end() {
            Upsert::Unchanged(id)
        } else {
            Upsert::Update(id)
        });
    }
    Ok(Upsert::Create)
}

/// The `gh` arguments and `--reason` for a create or update.
pub fn gh_call(
    upsert: &Upsert,
    body: String,
    pr: i64,
    repository: &str,
) -> Option<(Vec<String>, String)> {
    let action = match upsert {
        Upsert::Unchanged(_) => return None,
        Upsert::Create => PrProjectionAction::CreateComment { body },
        Upsert::Update(comment_id) => PrProjectionAction::UpdateComment {
            comment_id: *comment_id,
            body,
        },
    };
    Some((
        action.gh_args(pr, repository),
        format!("post the aethyme proof lane summary on pull request #{pr}"),
    ))
}
