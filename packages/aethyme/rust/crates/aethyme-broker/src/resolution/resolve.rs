//! Dispatching a request to a resolver once.

use super::*;

/// Dispatch the request recorded at `record` to `resolver` once, within
/// its decision's allowance, and accept its proposal only if it stays in
/// scope and drops nothing.
pub fn resolve(
    store: &mut CollaborationStore,
    repo: &Path,
    record: &RecordRef,
    resolver: &mut dyn Resolver,
) -> Result<Resolution, ResolutionError> {
    let request = load_request(store, repo, record)?;
    let identity = resolver.identity();
    let label = format!("{} {}", identity.name, identity.version);
    let allowance = |store: &CollaborationStore| -> Result<Allowance, ResolutionError> {
        Ok(Allowance {
            limit: MAX_SYNTHESIS_ATTEMPTS,
            used: attempts_used(store, &request.decision)?,
        })
    };
    let Some((attempt, row)) = charge(store, &request, record, &label)? else {
        return Ok(Resolution {
            outcome: failed(
                ResolutionFailure::BudgetExhausted,
                format!(
                    "decision {} already used its {MAX_SYNTHESIS_ATTEMPTS} synthesis attempts",
                    request.decision.key()
                ),
            ),
            attempt: None,
            allowance: allowance(store)?,
        });
    };
    // Whatever happens after dispatch is a recorded outcome, never a bare
    // error that leaves the attempt unsettled.
    let outcome = match attempt_once(store, repo, &request, resolver, &identity, attempt) {
        Ok(outcome) => outcome,
        Err(error) => failed(after_dispatch(&error), format!("{}: {error}", error.code())),
    };
    settle(store, row, outcome.code())?;
    Ok(Resolution {
        outcome,
        attempt: Some(attempt),
        allowance: allowance(store)?,
    })
}

/// A proposal the archive refuses to name is out of scope; anything else
/// after dispatch is the infrastructure's.
pub(super) fn after_dispatch(error: &ResolutionError) -> ResolutionFailure {
    let archive = match error {
        ResolutionError::Archive(error)
        | ResolutionError::Compose(ComposeError::Archive(error)) => Some(error),
        _ => None,
    };
    match archive {
        Some(
            ArchiveError::UnsupportedFilter { .. }
            | ArchiveError::UnsupportedEntry { .. }
            | ArchiveError::InvalidSnapshot(_),
        ) => ResolutionFailure::ScopeViolation,
        _ => ResolutionFailure::InfrastructureDeferred,
    }
}

pub(super) fn failed(state: ResolutionFailure, detail: impl Into<String>) -> ResolutionOutcome {
    ResolutionOutcome::Failed {
        state,
        detail: detail.into(),
    }
}

fn attempt_once(
    store: &mut CollaborationStore,
    repo: &Path,
    request: &ResolutionRequest,
    resolver: &mut dyn Resolver,
    identity: &ResolverIdentity,
    attempt: u32,
) -> Result<ResolutionOutcome, ResolutionError> {
    let response = {
        let inputs = ResolutionInputs { store, request };
        resolver.propose(request, &inputs)
    };
    apply_response(store, repo, request, response, identity, attempt)
}
