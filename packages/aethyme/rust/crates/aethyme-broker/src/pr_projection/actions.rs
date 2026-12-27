//! A projection action as `gh` arguments and a reason.

use super::*;

impl PrProjectionAction {
    /// Arguments for `aethyme broker advanced gh --repo <repository> -- <these>`.
    ///
    /// `repository` must be the same `owner/name` the outer broker command
    /// asserts. A `gh api` write names it literally, with `-X`: the #566 ref
    /// guard lets an API write through without acknowledgement only in the
    /// exact form `api -X <METHOD> repos/<repository>/<allowlisted path>`, so
    /// `{owner}`/`{repo}` placeholders or `--method` would be refused. No
    /// `--repo`/`-R` flag ever appears here; the target is resolved once.
    pub fn gh_args(&self, pull_request: i64, repository: &str) -> Vec<String> {
        let pr = pull_request.to_string();
        match self {
            Self::CreateComment { body } => {
                vec![
                    "pr".into(),
                    "comment".into(),
                    pr,
                    "--body".into(),
                    body.clone(),
                ]
            }
            Self::UpdateComment { comment_id, body } => vec![
                "api".into(),
                "-X".into(),
                "PATCH".into(),
                format!("repos/{repository}/issues/comments/{comment_id}"),
                "-f".into(),
                format!("body={body}"),
            ],
            Self::CreateLabel {
                name,
                color,
                description,
            } => vec![
                "label".into(),
                "create".into(),
                name.clone(),
                "--color".into(),
                color.clone(),
                "--description".into(),
                description.clone(),
            ],
            // One `gh` call for the whole set: each call is a coordinated
            // operation that takes the repository write lock, and a pull request
            // with six labels should not queue six times.
            Self::AddLabels { names } => {
                vec![
                    "pr".into(),
                    "edit".into(),
                    pr,
                    "--add-label".into(),
                    names.join(","),
                ]
            }
            Self::RemoveLabels { names } => {
                vec![
                    "pr".into(),
                    "edit".into(),
                    pr,
                    "--remove-label".into(),
                    names.join(","),
                ]
            }
        }
    }

    /// The `--reason` for the coordinated write.
    pub fn reason(&self, pull_request: i64) -> String {
        match self {
            Self::CreateComment { .. } | Self::UpdateComment { .. } => {
                format!("project aethyme review record onto pull request #{pull_request}")
            }
            Self::CreateLabel { name, .. } => {
                format!("create namespaced review label {name}")
            }
            Self::AddLabels { .. } | Self::RemoveLabels { .. } => {
                format!("reconcile aethyme review labels on pull request #{pull_request}")
            }
        }
    }
}
