//! The current route and source.

use super::*;

pub(super) fn current(
    store: &CollaborationStore,
    owner: &ControllerOwner,
    intent: &Intent,
) -> Result<(), TransportError> {
    let s = &intent.spec;
    if store.project().as_str() != s.project
        || owner.target() != s.target
        || owner.issuer() != s.issuer
        || owner.authority_epoch().as_str() != s.epoch
    {
        return Err(TransportError::Invalid("project, owner or epoch".into()));
    }
    let state = target::status(store, owner.target())?;
    if state.revision.as_ref().map(RecordId::as_str) != Some(s.revision.as_str())
        || !matches!(
            state.phase,
            target::Phase::Verifying
                | target::Phase::ReadyForAcceptance
                | target::Phase::AwaitingProviderOrReview
        )
    {
        return Err(TransportError::Invalid(
            "stopped or superseded target".into(),
        ));
    }
    let w = wave::load(store, &parse_id(&s.wave)?)?;
    if w.phase != WavePhase::Verifying
        || w.spec.revision != s.revision
        || w.candidate_snapshot.as_ref().map(SourceSnapshotId::as_str) != Some(s.source.as_str())
        || w.candidate_commit.as_ref().map(CommitOid::as_str) != Some(s.commit.as_str())
    {
        return Err(TransportError::Invalid("candidate wave changed".into()));
    }
    Ok(())
}

pub(crate) fn route(carrier: &GitCarrier, intent: &Intent) -> Result<(), TransportError> {
    let s = &intent.spec;
    if s.profile != PROFILE
        || s.peer != carrier.identity.coordination_key
        || s.remote_binding != remote_binding(carrier)?
        || s.repository_binding != carrier.repository_binding
        || s.destination != carrier.destination
        || s.session != carrier.session
    {
        return Err(TransportError::Invalid(
            "exact carrier route differs".into(),
        ));
    }
    carrier.check()
}

pub(super) fn source(
    store: &CollaborationStore,
    carrier: &GitCarrier,
    intent: &Intent,
) -> Result<(), TransportError> {
    let oid = CommitOid::parse(&intent.spec.commit)?;
    let actual = archive::snapshot_of_commit(carrier.repo.root(), &oid)?;
    if actual.id().as_str() != intent.spec.source
        || archive::raw_commit_tree(carrier.repo.root(), &oid)? != intent.spec.tree
    {
        return Err(TransportError::Invalid(
            "Git objects differ from retained source".into(),
        ));
    }
    let snapshot = SourceSnapshotId::parse(&intent.spec.source)
        .map_err(|e| TransportError::Invalid(e.to_string()))?;
    crate::composer::snapshot_entries(store, &snapshot).map_err(target::TargetError::from)?;
    Ok(())
}
