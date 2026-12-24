//! A publication action as `gh` arguments and a reason.

use super::*;

impl QualityReportPublicationAction {
    /// Arguments for `aethyme broker advanced gh --repo <repository> -- <these>`;
    /// see [`crate::PrProjectionAction::gh_args`] for why the API write names
    /// `repository` literally and uses `-X`.
    pub fn gh_args(&self, pull_request: i64, repository: &str) -> Vec<String> {
        match self {
            Self::CreateComment { body } => vec![
                "pr".into(),
                "comment".into(),
                pull_request.to_string(),
                "--body".into(),
                body.clone(),
            ],
            Self::UpdateComment { comment_id, body } => vec![
                "api".into(),
                "-X".into(),
                "PATCH".into(),
                format!("repos/{repository}/issues/comments/{comment_id}"),
                "-f".into(),
                format!("body={body}"),
            ],
        }
    }

    pub fn reason(&self, pull_request: i64, digest: &str) -> String {
        match self {
            Self::CreateComment { .. } | Self::UpdateComment { .. } => format!(
                "publish revision-bound quality report {digest} on pull request #{pull_request}"
            ),
        }
    }
}
