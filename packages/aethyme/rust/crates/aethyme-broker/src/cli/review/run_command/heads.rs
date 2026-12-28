//! What a head has to prove before a waiver or a base is bound to it.

use super::*;

pub(super) fn hold_waivers_to_head(
    parsed: &Parsed,
    (root, change_root): (&Path, &Path),
    repository: &str,
    pull_request: i64,
    head: &str,
    rule_actions: &mut crate::RuleActions,
) {
    // A waiver binds to the head that was classified, and holds only if the
    // file list and the diff described that head. Both were read after it, so
    // the same head now, before anything shows or writes the waiver, proves
    // it: a push in between must not carry an excuse onto code nobody
    // measured. Unreadable counts as moved.
    if !rule_actions.waivers.is_empty() && !parsed.dry_run {
        let current = if parsed.from_provider {
            read_pull_request_head(root, repository, pull_request)
        } else {
            git_output(change_root, &["rev-parse", "HEAD"])
                .ok()
                .map(|head| head.trim().to_string())
        };
        if current.as_deref() != Some(head) {
            eprintln!(
                "Warning: {repository}#{pull_request} is no longer at {} after it was \
                 classified; no automatic waiver was written. The next run classifies the new head.",
                short_sha(head)
            );
            refuse_waivers(
                rule_actions,
                "the head moved while the change was being read",
            );
        }
    }
}

pub(super) fn base_commit_for(
    parsed: &Parsed,
    snapshot: Option<&crate::ProviderPullRequest>,
    head: &str,
    change_root: &Path,
    base: &str,
) -> Option<String> {
    // A provider-driven run must never present a local tracking ref as the
    // current target of the PR, nor use a snapshot of a different head.
    // A local run without a provider observation
    // can still schedule against the base it actually used to read the change.
    let base_commit = match snapshot {
        Some(snapshot) if snapshot.head_commit == head => snapshot.base_commit.clone(),
        None if !parsed.from_provider => git_output(change_root, &["rev-parse", base])
            .ok()
            .map(|oid| oid.trim().to_string())
            .filter(|oid| !oid.is_empty()),
        _ => None,
    };
    if base_commit.is_none() {
        crate::phase_telemetry::add("review_run_base_unproven", std::time::Duration::ZERO);
    }
    base_commit
}
