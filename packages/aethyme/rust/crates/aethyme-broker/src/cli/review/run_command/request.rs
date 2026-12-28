//! What the command was asked for, and the policies it runs under.

use super::*;

/// The five policy tables one tick reads.
pub(super) struct Policies {
    pub(super) trigger: crate::ReviewTriggerPolicy,
    pub(super) routing: crate::ReviewRoutingPolicy,
    pub(super) reporting: crate::ReviewReportingPolicy,
    pub(super) projection: crate::PrProjectionPolicy,
    pub(super) classification: crate::ChangeClassificationPolicy,
}

pub(super) fn check_request(parsed: &Parsed) -> Result<(Option<i64>, String, i64), UsageError> {
    // A dry run performs nothing, so it needs neither a session nor a write
    // lock -- which is what makes it runnable while other sessions are working.
    let session_id = match parsed.session {
        Some(id) => Some(id),
        None if parsed.dry_run => None,
        None => {
            return Err(UsageError::Message(
                "review run requires --session <id>".into(),
            ));
        }
    };
    let repository = parsed
        .repository
        .clone()
        .ok_or_else(|| UsageError::Message("review run requires --repo <owner/name>".into()))?;
    let pull_request = parsed
        .pr_number
        .ok_or_else(|| UsageError::Message("review run requires --pr <number>".into()))?;
    Ok((session_id, repository, pull_request))
}

pub(super) fn load_policies(root: &Path) -> Result<Policies, UsageError> {
    let trigger = crate::ReviewTriggerPolicy::load(root).map_err(to_usage)?;
    let routing = crate::ReviewRoutingPolicy::load(root).map_err(to_usage)?;
    let reporting = crate::ReviewReportingPolicy::load(root).map_err(to_usage)?;
    let mut projection_policy = crate::PrProjectionPolicy::load(root).map_err(to_usage)?;
    let classification_policy = crate::ChangeClassificationPolicy::load(root).map_err(to_usage)?;
    projection_policy.reserve_boundary_exemptions(classification_policy.boundaries.as_ref());

    Ok(Policies {
        trigger,
        routing,
        reporting,
        projection: projection_policy,
        classification: classification_policy,
    })
}
