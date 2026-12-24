//! Classifying a create observation.

use super::*;

/// Read a listing of the collection, newest first, for the planned create.
///
/// Kept apart from the `gh` call so the question it answers -- what does this
/// listing prove? -- can be asked of any listing, including the ones a test
/// writes by hand.
pub(super) fn classify_create_observation(
    plan: &CreatePlan,
    watermark: i64,
    listed: &[serde_json::Value],
) -> (OperationStatus, serde_json::Value) {
    let identity_field = plan.identity_field.as_str();
    if let Some(created) = listed.iter().find(|entry| {
        entry["number"]
            .as_i64()
            .is_some_and(|number| number > watermark)
            && entry[identity_field].as_str() == Some(plan.identity.as_str())
    }) {
        return (
            OperationStatus::Succeeded,
            json!({
                "classification": "succeeded",
                "source": "post_create_observation",
                "created": created["url"],
                "number": created["number"],
            }),
        );
    }
    // The listing is newest first, so its last entry is the oldest it reached.
    // A full page that never got back to the watermark leaves a gap the create
    // could be hiding in, and "absent from the page" is then not "not created".
    let reached_watermark = listed.len() < CREATE_OBSERVATION_LIMIT
        || listed
            .last()
            .and_then(|entry| entry["number"].as_i64())
            .is_some_and(|oldest| oldest <= watermark);
    if !reached_watermark {
        return (
            OperationStatus::OutcomeUnknown,
            json!({
                "classification": "unknown",
                "reason": "post_create_listing_did_not_reach_the_watermark",
                "watermark": watermark,
            }),
        );
    }
    (
        OperationStatus::Failed,
        json!({
            "classification": "failed",
            "source": "post_create_observation",
            "watermark": watermark,
        }),
    )
}

/// How a provider's CLI is spelled on disk. Not `OperationProvider::as_str`,
/// which is the wire spelling stored in the journal: that says `github` where
/// the binary is `gh`.
pub(super) fn provider_executable(provider: OperationProvider) -> &'static str {
    match provider {
        OperationProvider::Git => "git",
        OperationProvider::Github => "gh",
    }
}

/// The binary that performs a coordinated operation.
///
/// The git arm is [`crate::git::git_command`] -- the probed binary -- and
/// never `Command::new("git")`. Until #179's review this was the one spawn in
/// the crate that still resolved its own executable through PATH, and it was
/// invisible to any audit grepping for `Command::new("git")` because the
/// literal had been factored into a `match` on the provider. Extracting it
/// here is half the fix: the choice now has a name, a doc comment, and a test.
///
/// Sharing the *name* with the pre-push dry run is not enough. On a machine
/// whose wrapper the probe rejects, the check would run the trusted binary and
/// the mutation a different one -- verifying one command and performing
/// another, which is the shape of every defect #176 and #178 were about -- and
/// the `--no-verify` this function's caller appends then removes the pre-push
/// hook that was the last thing able to notice.
pub(in super::super) fn provider_command(provider: OperationProvider) -> Command {
    match provider {
        OperationProvider::Git => crate::git::git_command(),
        OperationProvider::Github => github_command(),
    }
}
