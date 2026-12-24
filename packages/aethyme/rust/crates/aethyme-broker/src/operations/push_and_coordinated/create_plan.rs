//! Planning a GitHub create.

use super::*;

/// How many entries a post-failure listing reads back.
pub(super) const CREATE_OBSERVATION_LIMIT: usize = 50;

/// A `gh` command that would have GitHub assign a new number.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum CreatePlanning {
    NotApplicable,
    Unplannable { reason: &'static str },
    Planned(CreatePlan),
}

/// What makes a created resource findable after a run that exited non-zero.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub(super) struct CreatePlan {
    /// The `gh` subcommand, which is also the collection to list.
    pub(super) collection: String,
    /// The listing field whose value names this particular create.
    pub(super) identity_field: String,
    pub(super) identity: String,
    /// The highest number the repository had already assigned.
    ///
    /// A create that lands takes a number strictly greater than every number
    /// the repository had, so this one integer separates the resource this run
    /// created from one that merely looks like it. `None` means the
    /// observation failed, which is what keeps such an outcome unknown.
    pub(super) watermark: Option<i64>,
}

impl CreatePlanning {
    pub(super) fn journal_value(&self) -> Option<serde_json::Value> {
        match self {
            Self::NotApplicable => None,
            Self::Unplannable { reason } => Some(json!({
                "planning": "unplannable",
                "reason": reason,
            })),
            Self::Planned(plan) => Some(json!({
                "planning": "planned",
                "plan": plan,
            })),
        }
    }
}

/// Plan how a failed `gh issue create` / `gh pr create` would be recognised.
///
/// Identity is the title for an issue and the head branch for a pull request.
/// Neither is unique on its own, which is why the number watermark taken in
/// [`observe_create_watermark`] is what makes the pair conclusive.
///
/// Reading the checkout's branch is not a guess: it is the same thing `gh pr
/// create` does with an omitted `--head`. A detached HEAD has no branch to
/// read, and says so rather than proposing the literal `HEAD`.
pub(super) fn plan_github_create(args: &[String], cwd: &Path) -> CreatePlanning {
    match gh_subcommand(args) {
        Some(("issue", "create")) => match gh_flag_values(args, "--title", Some("-t")).first() {
            Some(title) => CreatePlanning::Planned(CreatePlan {
                collection: "issue".into(),
                identity_field: "title".into(),
                identity: (*title).to_string(),
                watermark: None,
            }),
            None => CreatePlanning::Unplannable {
                reason: "issue_create_without_an_explicit_title",
            },
        },
        Some(("pr", "create")) => {
            let head = gh_flag_values(args, "--head", Some("-H"))
                .first()
                .map(|head| (*head).to_string())
                .or_else(|| {
                    crate::GitRepo::discover(cwd)
                        .ok()?
                        .current_branch()
                        .ok()
                        .filter(|branch| branch != "HEAD")
                });
            match head {
                Some(head) => CreatePlanning::Planned(CreatePlan {
                    collection: "pr".into(),
                    identity_field: "headRefName".into(),
                    identity: head,
                    watermark: None,
                }),
                None => CreatePlanning::Unplannable {
                    reason: "pull_request_create_without_a_resolvable_head",
                },
            }
        }
        _ => CreatePlanning::NotApplicable,
    }
}
