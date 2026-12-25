//! Plan digests and restricting a plan to what was reviewed.

use super::*;

/// Digest over exactly the deletion decision: the sorted candidate paths and
/// whether each is reclaimable. A candidate's measured size is displayed in a
/// plan but is not authorization-bearing, so an active build can grow without
/// invalidating an otherwise unchanged review.
///
/// `scope` is the one worktree a session-scoped plan covers. It is part of
/// what the digest authorizes: such a plan was scanned from that worktree
/// alone, so it says nothing about the rest of the root, and a whole-root
/// plan was not reviewed as being about one session.
pub fn plan_digest(root: &Path, scope: Option<&Path>, candidates: &[ReclaimCandidate]) -> String {
    decision_digest(root, scope, &decisions(candidates))
}

/// Digest for a whole-root plan whose discovery stopped before every worktree
/// was walked. It is displayed for reference but never saved as a review, and
/// it cannot match any complete scan, so apply refuses it.
pub fn partial_plan_digest(root: &Path, candidates: &[ReclaimCandidate]) -> String {
    decision_digest_of(root, None, true, &decisions(candidates))
}

/// A fresh scan narrowed to what a review authorized.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewedScope {
    /// The fresh candidates, with every one the review did not mark
    /// reclaimable demoted to kept.
    pub candidates: Vec<ReclaimCandidate>,
    /// Reviewed-reclaimable paths this apply will not remove, and why.
    pub withdrawn: Vec<String>,
    /// Reclaimable in the fresh scan but absent from the review.
    pub not_reviewed: Vec<PathBuf>,
}

/// Narrow a fresh scan to the decisions an operator reviewed.
///
/// A confirmation authorizes the reviewed reclaimable paths, and nothing else.
/// The fresh scan still decides whether each of them may go *now*: a reviewed
/// path is removed only if it is also reclaimable today, so a session that
/// became active, a directory Git now tracks, or a worktree no session records
/// any more keeps it. What changed elsewhere in the root -- another session's
/// build creating a `target/`, a kept candidate appearing or vanishing -- no
/// longer voids the review, which on a machine with many concurrent agents
/// made a reviewed plan nearly impossible to apply.
pub fn restrict_to_review(
    current: &[ReclaimCandidate],
    reviewed: &[ReclaimDecision],
) -> ReviewedScope {
    let authorized = reviewed
        .iter()
        .filter(|decision| decision.reclaimable)
        .map(|decision| decision.path.clone())
        .collect::<BTreeSet<_>>();
    let mut not_reviewed = Vec::new();
    let candidates = current
        .iter()
        .cloned()
        .map(|mut candidate| {
            if candidate.reclaimable && !authorized.contains(&candidate.path) {
                candidate.reclaimable = false;
                candidate.reason = NOT_REVIEWED_REASON.into();
                not_reviewed.push(candidate.path.clone());
            }
            candidate
        })
        .collect::<Vec<_>>();
    let withdrawn = authorized
        .iter()
        .filter_map(
            |path| match candidates.iter().find(|candidate| &candidate.path == path) {
                None => Some(format!("{}: no longer present", path.display())),
                Some(candidate) if !candidate.reclaimable => Some(format!(
                    "{}: now kept ({})",
                    path.display(),
                    candidate.reason
                )),
                Some(_) => None,
            },
        )
        .collect();
    not_reviewed.sort();
    ReviewedScope {
        candidates,
        withdrawn,
        not_reviewed,
    }
}

/// The worktree directory directly under `root` that is `worktree`, spelled
/// as a scan of `root` spells it, so a one-worktree plan names exactly the
/// paths the whole-root plan would.
///
/// `None` when `worktree` is not a direct child of `root`: such a worktree is
/// outside what this command may delete from, as it is for a whole-root scan.
pub fn worktree_in_root(root: &Path, worktree: &Path) -> Option<PathBuf> {
    let base = root.join(worktree.file_name()?);
    if !base.is_dir() {
        return None;
    }
    // Session rows and a scan can spell one directory differently, e.g.
    // macOS `/var/...` versus `/private/var/...`.
    let same = base == worktree
        || std::fs::canonicalize(&base)
            .is_ok_and(|found| std::fs::canonicalize(worktree).is_ok_and(|wanted| found == wanted));
    same.then_some(base)
}
