//! Which review workspaces are finished.

use super::*;

/// Reviewer workspaces this tick should reclaim.
///
/// The counterpart to [`dispatch_review`], and the answer to the question that
/// function deliberately does not ask: a tab occupies a workspace, but is
/// anyone still using it?
///
/// The signal is the ledger, not the tab. Tab status cannot answer this --
/// `running` is what Chau7 reports for a shell that is thinking and for one
/// sitting at its prompt with the review posted an hour ago, and the reviewer
/// shell is interactive, so it never exits to report anything else. So a
/// dimension is finished exactly when no row for it still
/// [`ReviewRequestState::occupies_a_slot`], which covers every way a review
/// can end: reported `satisfied` by the reviewer, `failed` by a reviewer that
/// could not conclude, or `abandoned` by the staleness sweep for one that
/// never came back.
///
/// Keyed on the dimension rather than on one row, because the workspace is
/// per pull request and per dimension and outlives any single head. A reviewer
/// working on the current head holds a live row, so its tab is never in this
/// list even though older settled rows for the same dimension are.
///
/// `rows` must already carry this tick's expiries. Reading them straight from
/// the database would make a dry run plan a teardown a real run would not, and
/// the point of the dry run is that it prints what would happen.
pub fn finished_workspaces(
    policy: &ReviewRoutingPolicy,
    repo_root: &Path,
    pull_request: i64,
    rows: &[ReviewRequest],
    tabs: &[Chau7Tab],
) -> Vec<Chau7Teardown> {
    let mut live: BTreeSet<&str> = BTreeSet::new();
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    for row in rows {
        // Only this pull request's own rows. The caller passes them already
        // scoped, but a workspace path is derived from `pull_request` below
        // and reclaiming a neighbour's tab on a mismatch would be silent.
        if row.pr_number != pull_request {
            continue;
        }
        seen.insert(row.review_type.as_str());
        if row.state.occupies_a_slot() {
            live.insert(row.review_type.as_str());
        }
    }

    let mut teardown = Vec::new();
    for review_type in seen.difference(&live) {
        // Only Chau7 routes have a workspace. A dimension re-routed to
        // `record` since its tab was spawned still has one on disk, which is
        // why the tab list decides this and the current policy does not.
        let workspace = policy.workspace(repo_root, pull_request, review_type);
        let tab_ids = workspace_tab_ids(tabs, &workspace);
        if tab_ids.is_empty() {
            continue;
        }
        let sandbox = ReviewerSandbox::for_workspace(&workspace);
        teardown.push(Chau7Teardown {
            review_type: (*review_type).to_string(),
            pull_request,
            post_comment_args: sandbox.post_args(pull_request, false),
            post_request_changes_args: sandbox.post_args(pull_request, true),
            sandbox,
            workspace,
            tab_ids,
            why: format!("every {review_type} review of #{pull_request} has settled"),
        });
    }
    teardown
}
