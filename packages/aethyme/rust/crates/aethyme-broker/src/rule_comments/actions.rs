//! A comment action as `gh` arguments and a reason.

use super::*;

impl RuleCommentAction {
    /// Arguments for `aethyme broker advanced gh --repo <repository> -- <these>`.
    ///
    /// Each is one of the exact forms the gh ref guard (#566) allowlists as a
    /// write that cannot touch a branch, so none needs an acknowledgement.
    pub fn gh_args(&self, repository: &str, pull_request: i64) -> Vec<String> {
        match self {
            Self::Create { body, .. } => vec![
                "pr".into(),
                "comment".into(),
                pull_request.to_string(),
                "--body".into(),
                body.clone(),
            ],
            Self::Update {
                comment_id, body, ..
            } => vec![
                "api".into(),
                "-X".into(),
                "PATCH".into(),
                format!("repos/{repository}/issues/comments/{comment_id}"),
                "-f".into(),
                format!("body={body}"),
            ],
            Self::Delete { comment_id, .. } => vec![
                "api".into(),
                "-X".into(),
                "DELETE".into(),
                format!("repos/{repository}/issues/comments/{comment_id}"),
            ],
        }
    }

    /// The `--reason` for the coordinated write, naming the rule and key, so
    /// the operation journal records which rule posted what.
    pub fn reason(&self, pull_request: i64) -> String {
        let (verb, key, rule) = match self {
            Self::Create { key, rule, .. } => ("post", key, rule),
            Self::Update { key, rule, .. } => ("update", key, rule),
            Self::Delete { key, rule, .. } => ("delete", key, rule),
        };
        format!(
            "{verb} review rule comment `{key}` on pull request #{pull_request} (rule `{rule}`)"
        )
    }
}
