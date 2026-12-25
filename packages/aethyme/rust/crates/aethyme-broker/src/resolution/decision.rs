//! The decision a request asks for, and its key.

use super::*;

/// What a decision is about, for the allowance: its kind, every
/// contribution in the selection that touches it, and, for a conflict, the
/// conflicting paths. Two requests for the same decision, whatever the
/// order, names or commits, share one allowance; so do requests for a
/// larger or smaller set of the same contributions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Decision {
    pub(super) kind: &'static str,
    pub(super) members: BTreeSet<String>,
    pub(super) paths: BTreeSet<String>,
}

impl Decision {
    pub(super) fn key(&self) -> String {
        let mut hasher = Sha256::new();
        hasher.update(b"aethyme resolution decision v0\0");
        hasher.update(self.kind.as_bytes());
        for member in &self.members {
            hasher.update(b"\0m");
            hasher.update(member.as_bytes());
        }
        for path in &self.paths {
            hasher.update(b"\0p");
            hasher.update(path.as_bytes());
        }
        hex(&hasher.finalize())
    }

    /// Whether one decision's contributions and paths contain the other's.
    pub(super) fn comparable(&self, members: &BTreeSet<String>, paths: &BTreeSet<String>) -> bool {
        (self.members.is_subset(members) && self.paths.is_subset(paths))
            || (members.is_subset(&self.members) && paths.is_subset(&self.paths))
    }
}

/// One bounded decision. Read-only: [`resolve`] rebuilds it from its
/// archived record, so nothing a caller holds can widen it.
#[derive(Debug, Clone)]
pub struct ResolutionRequest {
    /// Set before any request leaves this module.
    pub(super) record: Option<RecordRef>,
    pub(super) decision: Decision,
    pub(super) decision_members: Vec<GroupMember>,
    pub(super) members: Vec<GroupMember>,
    pub(super) contents: Vec<GroupMember>,
    pub(super) trigger: Trigger,
    pub(super) baseline: RetainedSnapshot,
    pub(super) accumulator: RetainedSnapshot,
    pub(super) requirements: Vec<RequirementRef>,
    pub(super) scope: Vec<String>,
    pub(super) protection: Protection,
    pub(super) preference: Option<Preference>,
    pub(super) allowance: Allowance,
}

impl ResolutionRequest {
    pub fn record(&self) -> &RecordRef {
        self.record
            .as_ref()
            .expect("a request is recorded before it leaves this module")
    }
}
