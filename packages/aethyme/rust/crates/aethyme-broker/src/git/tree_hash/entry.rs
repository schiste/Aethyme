//! The ways to ask for the hash.

use super::*;

/// Completion evidence is separate from the hash result: a failed operation
/// can still prove that its repository-selected child processes were stopped.
#[derive(Debug)]
pub(crate) struct WorkingTreeHashObservation {
    pub(crate) result: Result<String, GitError>,
    pub(crate) writers_quiescent: bool,
}

impl GitRepo {
    /// Deterministic tree hash of the checkout's current source working state
    /// (HEAD + staged + unstaged + untracked, .gitignore respected) — the
    /// gate-result cache key. Untracked broker runtime paths are excluded so
    /// publishing a broker marker cannot invalidate its own cache key; tracked
    /// changes under those paths remain included. Uses a throwaway index so
    /// the real index is never touched; identical content in different
    /// worktrees hashes identically, which is what makes cross-agent gate
    /// dedup work.
    /// On Unix, each private-index Git child runs in an owned process group;
    /// completion also proves same-group clean-filter descendants are quiescent.
    pub fn working_tree_hash(&self) -> Result<String, GitError> {
        self.working_tree_hash_observation().result
    }

    pub(crate) fn working_tree_hash_observation(&self) -> WorkingTreeHashObservation {
        let mut writers_quiescent = true;
        let result = self.working_tree_hash_with_quiescence(&mut writers_quiescent);
        WorkingTreeHashObservation {
            result,
            writers_quiescent,
        }
    }

    /// [`Self::working_tree_hash`] timed as the span `site`, so each caller's
    /// share of tree hashing shows in the command's phases.
    pub(crate) fn working_tree_hash_at(&self, site: &'static str) -> Result<String, GitError> {
        let _span = crate::phase_telemetry::span(site);
        self.working_tree_hash()
    }

    /// The same tree as [`Self::working_tree_hash_observation`], for a
    /// checkout the broker itself just created from a commit and that only
    /// the broker has touched since (a submit verification slot).
    ///
    /// Not only for broker-made slots: `snapshot::working_tree_hash_of` uses
    /// it for any checkout (the snapshot reuse check, the recheck under the
    /// lifecycle claim and the restore verification).
    ///
    /// The full hash re-reads every tracked file because its private index
    /// starts from `read-tree HEAD`, with no stat data. This one starts the
    /// private index from a copy of the checkout's own index, with the copy's
    /// timestamp set to the original's, so `add -u` re-reads only entries
    /// whose stat data no longer matches or that Git's racy-clean rule
    /// (entry mtime not older than the index timestamp) makes suspect, as
    /// `git status` would. Git compares mtime, ctime, size, inode and owner;
    /// stat checking, trusting ctime and the default stat check are forced,
    /// and fsmonitor and the untracked cache are disabled. It answers only when it can prove
    /// the seeded index equals a fresh `read-tree HEAD` apart from stat data
    /// (staged differences are put back to HEAD's version first, so only
    /// those entries are re-read), and that no attribute or setting converts content between the files
    /// and Git (where a fresh checkout can re-hash to a different tree than
    /// the commit's): every other case, and any error, takes the full hash.
    /// Each outcome is counted (`tree_hash_seeded`,
    /// `tree_hash_seed_fallback_<reason>`).
    pub(crate) fn working_tree_hash_observation_for_fresh_checkout(
        &self,
    ) -> WorkingTreeHashObservation {
        let mut writers_quiescent = true;
        let result = match self.seeded_working_tree_hash(&mut writers_quiescent) {
            Ok(tree) => {
                crate::phase_telemetry::add("tree_hash_seeded", Duration::ZERO);
                Ok(tree)
            }
            Err(reason) => {
                crate::phase_telemetry::add(reason.counter(), Duration::ZERO);
                self.working_tree_hash_with_quiescence(&mut writers_quiescent)
            }
        };
        WorkingTreeHashObservation {
            result,
            writers_quiescent,
        }
    }
}
