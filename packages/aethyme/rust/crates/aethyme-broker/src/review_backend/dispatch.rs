//! What dispatching a review consists of.

use super::*;

/// Keep a review type usable as one path segment.
///
/// A type is free-form because the dimension set is repository policy, and a
/// repository that writes `security/authn` must not thereby get a nested
/// directory that no longer matches what the identity check looks for.
pub(super) fn sanitize_segment(value: &str) -> String {
    value
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect()
}

impl ReviewDispatchAction {
    pub fn review_type(&self) -> &str {
        match self {
            Self::SpawnChau7Review { review_type, .. }
            | Self::MentionOnPullRequest { review_type, .. }
            | Self::RecordOnly { review_type, .. }
            | Self::Defer { review_type, .. } => review_type,
        }
    }

    /// Arguments for `aethyme broker advanced gh --repo <owner/name> -- <these>`, for
    /// the one variant that talks to GitHub.
    pub fn gh_args(&self) -> Option<Vec<String>> {
        match self {
            Self::MentionOnPullRequest {
                pull_request, body, ..
            } => Some(vec![
                "pr".into(),
                "comment".into(),
                pull_request.to_string(),
                "--body".into(),
                body.clone(),
            ]),
            _ => None,
        }
    }
}

/// Route one requested review.
///
/// `tabs` is the live Chau7 snapshot and `in_flight` the reviews already
/// running, both observed. Deriving the slot count from observation rather than
/// from a stored counter is what makes this safe to run after a crash: a
/// dispatcher that died between deciding and spawning leaves no phantom slot.
///
/// `refused` is how the previous attempt at this dimension ended, and selects
/// a declared `on_refusal` edge when there is one. `None` is both "first
/// attempt" and "the last one did not refuse", which route identically -- the
/// edge exists to escape a refusal, so nothing else may take it.
#[allow(clippy::too_many_arguments)]
pub fn dispatch_review(
    policy: &ReviewRoutingPolicy,
    reporting: &ReviewReportingPolicy,
    repo_root: &Path,
    repository: &str,
    review_type: &str,
    pull_request: i64,
    head: &str,
    tabs: &[Chau7Tab],
    in_flight: &[InFlightReview],
    refused: Option<RefusalClass>,
) -> ReviewDispatchAction {
    if !policy.enabled {
        return ReviewDispatchAction::RecordOnly {
            review_type: review_type.to_string(),
            why: "review routing is not enabled for this repository".into(),
        };
    }
    let route = &policy.effective_route(review_type, refused);
    match route.backend {
        ReviewBackend::Record => ReviewDispatchAction::RecordOnly {
            review_type: review_type.to_string(),
            why: "routed to record only; CI carries the check".into(),
        },
        ReviewBackend::ProviderComment => {
            let mention = route.mention.as_deref().unwrap_or_default();
            ReviewDispatchAction::MentionOnPullRequest {
                review_type: review_type.to_string(),
                pull_request,
                body: format!(
                    "@{mention} please review this pull request for **{review_type}**.\n\n\
                     Requested by Aethyme for commit `{head}`."
                ),
            }
        }
        ReviewBackend::Chau7 => {
            let workspace = policy.workspace(repo_root, pull_request, review_type);

            // The workspace is occupied. Checked before the slot count, so a
            // repeated tick reports the truth rather than "no slots" -- an
            // operator reading the second would go looking for a capacity
            // problem.
            //
            // A tab is evidence of occupancy and nothing more. It is not
            // evidence that a review is in progress: the reviewer's shell is
            // interactive, so a finished reviewer sits at its prompt looking
            // exactly like a working one, and this message said "a review is
            // already running" about both until 2026-09-12. The ledger is what
            // knows which -- and [`finished_workspaces`] is what turns the
            // finished case into a closed tab instead of a defer that never
            // ends.
            if !workspace_tab_ids(tabs, &workspace).is_empty() {
                return ReviewDispatchAction::Defer {
                    review_type: review_type.to_string(),
                    why: format!(
                        "a tab still occupies {workspace}; the next tick reclaims it if its \
                         review is settled"
                    ),
                };
            }

            if route.max_concurrent > 0 {
                let running = in_flight
                    .iter()
                    .filter(|review| review.review_type == review_type)
                    .count();
                if running >= route.max_concurrent as usize {
                    return ReviewDispatchAction::Defer {
                        review_type: review_type.to_string(),
                        why: format!(
                            "{running} of {} {review_type} reviews already in flight",
                            route.max_concurrent
                        ),
                    };
                }
            }

            ReviewDispatchAction::SpawnChau7Review {
                review_type: review_type.to_string(),
                pull_request,
                prompt: review_prompt(
                    review_type,
                    repository,
                    pull_request,
                    head,
                    &workspace,
                    reporting,
                    route.instructions.as_deref(),
                ),
                sandbox: Box::new(ReviewerSandbox::for_workspace(&workspace)),
                workspace,
            }
        }
    }
}
