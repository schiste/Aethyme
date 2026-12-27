//! The relation to an earlier revision and what binds it.

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RevisionRelation {
    Same,
    Cross,
}

/// The accepted source that a frozen wave is allowed to build on. The
/// completion's accepted commit is the request baseline; its source snapshot
/// is the retained identity used by the Local wave and resolver request.
#[derive(Debug, Clone)]
pub(crate) struct Binding {
    pub(super) key: RecordId,
    pub(super) completion: CompletionSpec,
    pub(super) previous: WaveSpec,
    pub(super) relation: RevisionRelation,
    pub(super) source: SourceSnapshotId,
    pub(super) accepted_commit: CommitOid,
}
