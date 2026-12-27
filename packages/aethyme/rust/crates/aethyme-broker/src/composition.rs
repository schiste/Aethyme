//! The candidate boundary (L4, #663; plan v3 §6.1, §6.6, §7.3).
//!
//! Constructing a candidate is one operation; verifying, gating and promoting
//! it are others. Everything that produces a candidate, the legacy Git replay
//! here and the composer of #664 later, returns a [`CompositionOutcome`]. Only
//! [`CompositionOutcome::Candidate`] names source: every other outcome carries
//! no snapshot, tree or commit, so nothing success-shaped can be read out of a
//! conflict or a refusal.
//!
//! [`Broker::legacy_candidate`] builds, for one session, the candidate that
//! `submit` would gate on now, and changes nothing: no queue row, gate, slot,
//! ref, trust record or event. Like `submission_plan`, replaying can leave
//! unreachable Git objects behind. Submit itself does not use this boundary
//! yet: routing the gate through it waits for the typed verification
//! candidate of #692 (PR #725). See
//! `docs/architecture/local-v3-l4-boundary.md`.
//!
//! Provisional until E1 (#650) closes D04–D06/D12: the outcome shape is
//! internal and may change with the first composer profile.

use crate::collaboration_archive::{self, ArchiveError, CommitOid};
use crate::merge::{
    PromoteConfig, SubmissionCommitOwnership, SubmissionIntegrationState,
    VERIFIED_AGAINST_INTEGRATION, VERIFIED_AGAINST_LOCAL_DEFAULT, VERIFIED_AGAINST_UPSTREAM,
};
use crate::{Broker, BrokerOpError};
use aethyme_contracts::experimental_v0::SourceSnapshotId;
use std::path::Path;

mod codes;
mod legacy;
mod outcome;

/// The profile ID of candidates the legacy Git replay produces.
pub const LEGACY_GIT_REPLAY_PROFILE: &str = "legacy-git-replay/v0";

/// What built a candidate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Producer {
    /// `submit`'s Git path: normalized pending patches, or the exact tree
    /// of a fully proven owned merge DAG based on current integration.
    LegacyGitReplay,
    /// A composer running the named profile (#664).
    Composer { profile: String },
    /// A bounded resolver's accepted proposal, under the named profile
    /// (#665). Never a composition: its content is the resolver's.
    Resolver { profile: String },
}

/// How the candidate's content was actually merged, as observed, not as
/// hoped. A producer that cannot tell whether a structural engine fell back
/// to text reports `Hybrid` (plan §7.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompositionMode {
    Text,
    Structural,
    Hybrid,
    /// The producer retained an exact existing source tree without merging
    /// its content. Makes no text or structural engine claim.
    Preserved,
    /// A bounded resolver wrote the content (#665). Never verified by being
    /// produced: the candidate is checked again as its own candidate.
    Synthesized,
}

/// One contribution a candidate applies: its own change from `base` to
/// `result`. Snapshot IDs are filled in when the producer read them from the
/// archive (#657); the legacy replay knows only commits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CandidateInput {
    pub base: CommitOid,
    pub result: CommitOid,
    pub base_snapshot: Option<SourceSnapshotId>,
    pub result_snapshot: Option<SourceSnapshotId>,
}

/// A complete candidate: the exact source the gates would judge.
///
/// Every candidate is **unverified**, whoever produced it: constructing one
/// proves nothing about behavior, and a resolver's (`Producer::Resolver`)
/// least of all. Nothing here marks a candidate verified, and no field can
/// be set to make it so. Acceptance (L5) must require a passing verification
/// of this exact `subject` before it promotes or publishes anything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    /// The #652 identity of the candidate's committed bytes.
    pub subject: SourceSnapshotId,
    /// The Git tree the candidate materializes as.
    pub tree: String,
    /// A commit of `tree` whose only parent is `baseline`. Nothing refers to
    /// it; acceptance is a separate step that decides whether anything will.
    pub commit: CommitOid,
    /// The accepted state the inputs were applied to.
    pub baseline: CommitOid,
    /// Where `baseline` came from: `integration`, `local_default` or
    /// `upstream`, as in a submit outcome's `verified_against.source`, or `retained` for a
    /// composer's baseline read from the archive.
    pub baseline_source: &'static str,
    /// In application order.
    pub inputs: Vec<CandidateInput>,
    pub producer: Producer,
    pub mode: CompositionMode,
}

/// One path an input could not be applied to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompositionConflict {
    pub path: String,
    /// The input whose application conflicted.
    pub input: CommitOid,
    pub reason: ConflictReason,
}

/// Why a path conflicted. The legacy replay reports only `content`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictReason {
    /// Both sides changed overlapping content.
    Content,
    /// One side deleted the path, the other changed it.
    DeleteModify,
    /// Both sides added the path with different content.
    AddAdd,
    /// Both sides changed the path's kind (mode) differently.
    Mode,
    /// Both sides changed a binary file or symlink: exact replacement only.
    Binary,
    /// A side moved a block of lines, which a line merge cannot carry
    /// another side's edit along (#664's text profile limit).
    MovedBlock,
    /// A side deleted lines that have an identical twin left in the base,
    /// so a line merge cannot tell which copy went (#664's text profile
    /// limit).
    AmbiguousAnchor,
    /// The result would hold a file where another path needs a directory.
    DirectoryFile,
}

/// Why construction was refused before any candidate could exist. The
/// composer's codes are reserved here so every producer shares one
/// vocabulary (plan §7.2, §7.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// An input's base is neither the baseline nor explained by known
    /// lineage.
    UnknownBase,
    DependencyCycle,
    MissingInput,
    CompetingRevisions,
    /// Distinct logical D10 proposals create the same project path.
    FileNamespaceConflict,
    BudgetExhausted,
    /// The selection cannot be separated from a synthesized result.
    InseparableSelection,
    /// Legacy commit provenance is ambiguous; submit refuses the same plan.
    UnsafePlan,
    /// The gate policy at the baseline is not trusted on this machine.
    UntrustedPolicy,
    /// The session's checkout is on another branch than the one recorded,
    /// or moved; submit refuses with `SessionCheckoutDrift`.
    CheckoutDrift,
    /// The session's changes are not its own to submit: unleased paths,
    /// another active session's conflicting lease, or adoption-time foreign
    /// files. Submit refuses with `OwnershipViolation`.
    OwnershipViolation,
}

/// Inputs the producer cannot represent at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unsupported {
    /// A pending input merge lacks the proof needed to retain its complete
    /// owned history; first-parent patch replay cannot represent it safely.
    MergeCommit,
    /// The candidate holds an entry a #652 snapshot cannot name (a gitlink,
    /// say), so it has no subject.
    SnapshotEntry,
    /// A pending input commit has no parent at all (a root commit), so it
    /// has no change of its own to apply.
    CommitShape,
    /// A path of the candidate has a checkout-transforming attribute
    /// (`filter`, `working-tree-encoding`, `ident`), which the archive
    /// refuses to retain, so no subject could ever be retained.
    TransformingAttribute,
    /// The repository is a partial clone: the archive reads no source from
    /// one, so the candidate cannot be named.
    PartialClone,
}

/// The result of constructing one candidate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompositionOutcome {
    Candidate(Candidate),
    /// Applying every input leaves the baseline's content unchanged: there is
    /// nothing to verify.
    NoChange {
        baseline: CommitOid,
    },
    Conflict {
        baseline: CommitOid,
        conflicts: Vec<CompositionConflict>,
    },
    Unsupported {
        reason: Unsupported,
        detail: String,
    },
    Refused {
        reason: Refusal,
        detail: String,
    },
}
