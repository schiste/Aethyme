//! The guard over the current acceptance.

use super::*;

impl CurrentAcceptanceGuard {
    /// Recheck immediately before committing a generation after materialization.
    pub fn check_clock(&self) -> Result<(), AcceptanceError> {
        if now()? >= self.expires_ms {
            return Err(AcceptanceError::NotAccepted);
        }
        Ok(())
    }
}

/// Re-observe the pinned provider representation and verifier trust immediately
/// before consuming a private grant. A receipt alone cannot enter this API.
pub fn current_guard(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    broker: &mut Broker,
    carrier: &GitCarrier,
    grant: &QualifiedAcceptance<'_>,
) -> Result<CurrentAcceptanceGuard, AcceptanceError> {
    let guard = verifier::acceptance_guard(
        store,
        owner,
        grant.execution,
        grant.artifact,
        grant.permit,
        grant.evidence,
    )?;
    let observed = observe(
        store,
        owner,
        broker,
        carrier,
        &id(&grant.receipt.spec.binding)?,
    )?;
    if observed.spec.decision != ProviderDecision::Accepted
        || observed.spec.accepted_commit != grant.receipt.spec.accepted_commit
        || observed.spec.accepted_tree != grant.receipt.spec.accepted_tree
        || now()? >= grant.expires_ms()
    {
        return Err(AcceptanceError::NotAccepted);
    }
    Ok(CurrentAcceptanceGuard {
        _verification: guard,
        expires_ms: grant.expires_ms(),
    })
}
