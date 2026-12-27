//! Finding the repository's pull request template and draft rule.

use super::*;

/// The repository's single default pull request template among `paths`
/// (tracked paths at the base commit), if it has one.
pub(crate) fn template_path(paths: &[String]) -> Option<&str> {
    TEMPLATE_PATHS.iter().find_map(|wanted| {
        paths
            .iter()
            .find(|path| path.eq_ignore_ascii_case(wanted))
            .map(String::as_str)
    })
}

/// Whether a workflow file skips draft pull requests: it gates on
/// `github.event.pull_request.draft`. A text match is enough here; the answer
/// only decides whether `push --pr` adds a one-line note.
pub(crate) fn workflow_skips_drafts(workflow: &str) -> bool {
    workflow.contains("pull_request.draft")
}
