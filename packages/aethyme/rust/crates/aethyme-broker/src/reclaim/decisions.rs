//! The decisions of a plan and their digest.

use super::*;

/// The part of a candidate that determines whether an apply would touch it.
/// Measured bytes deliberately do not belong here: a build may grow while the
/// operator is reviewing the same deletion decision.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ReclaimDecision {
    pub path: PathBuf,
    pub reclaimable: bool,
}

/// Return the stable, decision-only view of a scan.
pub fn decisions(candidates: &[ReclaimCandidate]) -> Vec<ReclaimDecision> {
    let mut decisions = candidates
        .iter()
        .map(|candidate| ReclaimDecision {
            path: candidate.path.clone(),
            reclaimable: candidate.reclaimable,
        })
        .collect::<Vec<_>>();
    decisions.sort_by(|left, right| {
        left.path
            .cmp(&right.path)
            .then_with(|| left.reclaimable.cmp(&right.reclaimable))
    });
    decisions
}

pub(super) fn decision_digest(
    root: &Path,
    scope: Option<&Path>,
    decisions: &[ReclaimDecision],
) -> String {
    decision_digest_of(root, scope, false, decisions)
}

pub(super) fn decision_digest_of(
    root: &Path,
    scope: Option<&Path>,
    partial: bool,
    decisions: &[ReclaimDecision],
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"aethyme-reclaim-plan-v1\0");
    hasher.update(root.as_os_str().as_encoded_bytes());
    // A plan whose discovery stopped early lists only part of the root. Its
    // digest can never equal a complete scan's, so no confirmation of it
    // reads as a review of the whole root.
    if partial {
        hasher.update(b"\0partial\0");
    }
    // A whole-root plan hashes as it always has, so its saved reviews stay
    // valid; a one-worktree plan also commits to which worktree it covers.
    if let Some(scope) = scope {
        hasher.update(b"\0scope\0");
        hasher.update(scope.as_os_str().as_encoded_bytes());
    }
    for decision in decisions {
        hasher.update(b"\n");
        hasher.update(decision.path.as_os_str().as_encoded_bytes());
        hasher.update(if decision.reclaimable {
            &b"\0reclaimable"[..]
        } else {
            &b"\0kept"[..]
        });
    }
    format!("{:x}", hasher.finalize())
}
