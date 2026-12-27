//! The narrow interface of a bounded resolver.

use super::*;

/// Who resolved: carried into the synthesized group record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolverIdentity {
    pub name: String,
    pub version: String,
}

/// One file a proposal writes: its kind and bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProposedFile {
    pub kind: EntryKind,
    pub bytes: Vec<u8>,
}

/// A resolver's proposed source: whole files by path, `None` to delete.
/// The proposal is not trusted: everything is checked before it is used.
#[derive(Debug, Clone, Default)]
pub struct Proposal {
    pub writes: BTreeMap<String, Option<ProposedFile>>,
    /// The resolver's compact decision brief (an archive record or digest).
    pub brief: Option<String>,
}

/// What a resolver returned.
#[derive(Debug, Clone)]
pub enum Response {
    Proposal(Proposal),
    /// The resolver found no acceptable resolution.
    Unresolved(String),
    /// The resolver could not tell.
    Inconclusive(String),
}

/// The narrow interface of a bounded resolver.
pub trait Resolver {
    fn identity(&self) -> ResolverIdentity;
    /// Propose a resolution. `Err` is an infrastructure failure: the
    /// attempt is still charged and the outcome is `infrastructure_deferred`.
    fn propose(
        &mut self,
        request: &ResolutionRequest,
        inputs: &ResolutionInputs<'_>,
    ) -> Result<Response, String>;
}

/// Read access to exactly a request's inputs: the scoped paths of its
/// baseline, accumulator, members' and contents' snapshots.
pub struct ResolutionInputs<'a> {
    pub(super) store: &'a CollaborationStore,
    pub(super) request: &'a ResolutionRequest,
}

impl ResolutionInputs<'_> {
    /// `path` in `snapshot`, or `None` when that snapshot has no such path.
    pub fn read(
        &self,
        snapshot: &SourceSnapshotId,
        path: &str,
    ) -> Result<Option<ProposedFile>, ResolutionError> {
        let request = self.request;
        let known = *snapshot == request.baseline.snapshot_id
            || *snapshot == request.accumulator.snapshot_id
            || request
                .members
                .iter()
                .chain(&request.contents)
                .any(|m| m.base == *snapshot || m.result == *snapshot);
        if !known || !request.scope.iter().any(|p| p == path) {
            return Err(ResolutionError::OutOfScopeRead {
                snapshot: snapshot.to_string(),
                path: path.to_string(),
            });
        }
        let entries = composer::snapshot_entries(self.store, snapshot)?;
        match entries.get(path.as_bytes()) {
            Some((kind, digest)) => Ok(Some(ProposedFile {
                kind: *kind,
                bytes: composer::blob(self.store, digest)?,
            })),
            None => Ok(None),
        }
    }
}

/// How a resolution failed (§7.5). None is success with reduced
/// requirements.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolutionFailure {
    Unresolved,
    Inconclusive,
    ScopeViolation,
    InfrastructureDeferred,
    BudgetExhausted,
}

impl ResolutionFailure {
    pub fn code(self) -> &'static str {
        match self {
            Self::Unresolved => "unresolved",
            Self::Inconclusive => "inconclusive",
            Self::ScopeViolation => "scope_violation",
            Self::InfrastructureDeferred => "infrastructure_deferred",
            Self::BudgetExhausted => "budget_exhausted",
        }
    }
}
