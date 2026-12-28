//! Reading the change under review, from the provider or the checkout.

use super::*;

/// The change as one head describes it.
pub(super) struct ChangeRead {
    pub(super) paths: Vec<String>,
    pub(super) classification: crate::CommitClassification,
    pub(super) head: String,
    pub(super) provider_change: Option<ProviderChange>,
}

pub(super) fn read_change(
    parsed: &Parsed,
    (root, change_root): (&Path, &Path),
    base: &str,
    repository: &str,
    pull_request: i64,
) -> Result<ChangeRead, UsageError> {
    // Where the change is read from. The working directory is right for an
    // agent routing its own branch and impossible for a sweep, which visits
    // every open pull request and is standing in none of them; the git reads
    // below would fail on the first one. So the source is chosen before either
    // is attempted, never after.
    let change_read = crate::phase_telemetry::span("review_run_change_read");
    let (paths, classification, head, provider_change) = if parsed.from_provider {
        let change =
            read_change_from_provider(root, repository, pull_request).ok_or_else(|| {
                UsageError::Message(format!(
                    "cannot read pull request {pull_request} from {repository}; \
                 --from-provider needs an authenticated gh. Nothing was reviewed or \
                 waived; run it again"
                ))
            })?;
        (
            change.paths.clone(),
            change.classification.clone(),
            change.head.clone(),
            Some(change),
        )
    } else {
        let LocalChange {
            head,
            paths,
            classification,
        } = read_local_change(change_root, base)?;
        (paths, classification, head, None)
    };
    drop(change_read);

    Ok(ChangeRead {
        paths,
        classification,
        head,
        provider_change,
    })
}

pub(super) fn check_expected_head(
    parsed: &Parsed,
    head: &str,
    pull_request: i64,
) -> Result<(), UsageError> {
    // Push-triggered runs must never classify a later head as the pushed one.
    // This check also happens before expiring or creating any ledger rows.
    if let Some(expected) = parsed.head.as_deref()
        && expected != head
    {
        return Err(UsageError::Message(format!(
            "pull request {pull_request} is at {head}, not the expected head {expected}; review was not run"
        )));
    }

    Ok(())
}
