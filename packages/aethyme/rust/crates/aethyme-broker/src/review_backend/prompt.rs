//! The instructions a reviewer is given.

use super::*;

/// The prompt a spawned reviewer receives.
///
/// Bounded on purpose. An agent told to "review this" reads the whole
/// repository; an agent told which pull request, which dimension, and where
/// the diff is reads the diff. The instruction not to push is not decoration
/// -- a reviewer with a checkout can commit, and a review that edited the code
/// under review is no longer a review -- but it is not the control either:
/// [`ReviewerSandbox`] is, because a prompt can be countermanded by the diff
/// it asks the reviewer to read.
///
/// Three parts, in descending order of how much a repository may change them.
/// The task is generated and fixed. The reporting half comes from
/// [`ReviewReportingPolicy`], so a repository chooses its severity ladder and
/// its posting lane but never whether findings are tagged and located at all.
/// `instructions` is free text and last, for what only this repository knows.
pub fn review_prompt(
    review_type: &str,
    repository: &str,
    pull_request: i64,
    head: &str,
    workspace: &str,
    reporting: &ReviewReportingPolicy,
    instructions: Option<&str>,
) -> String {
    let sandbox = ReviewerSandbox::for_workspace(workspace);
    let mut prompt = format!(
        "Review pull request #{pull_request} in {repository} (head `{head}`) for \
         **{review_type}**.\n\n\
         - Read the diff from `{diff}` and the pull request's title, body and base \
           from `{metadata}`; the checkout in this directory is at that head.\n\
         - Limit the review to {review_type}. Another reviewer covers the rest.\n\
         - Do not commit, push, or edit the branch under review.\n\
         - This session has no GitHub credentials, on purpose: `gh`, `git push` and \
           `aethyme broker advanced gh` will fail. Do not try to work around that; everything \
           you need is in the files above, and the broker posts your review.\n\n",
        diff = sandbox.diff_file,
        metadata = sandbox.metadata_file,
    );
    prompt.push_str(&reporting.instructions(
        review_type,
        repository,
        pull_request,
        head,
        &sandbox.body_file,
        &sandbox.request_changes_marker,
    ));
    if let Some(extra) = instructions {
        prompt.push('\n');
        prompt.push_str(extra.trim_end());
        prompt.push('\n');
    }
    prompt
}
