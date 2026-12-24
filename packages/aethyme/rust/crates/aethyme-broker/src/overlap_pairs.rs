//! Lease overlaps grouped by session pair and ranked by whether they conflict.
//!
//! A lease overlap only says two live sessions changed the same path. Most
//! such overlaps merge cleanly: the sessions edited different hunks, or both
//! carry the same inherited change. Measured on one machine, a repository
//! with 151 sessions recorded 304,749 `lease.overlap` events against two
//! real merge conflicts: one event per overlapping *path*, so a pair of
//! sessions sharing a 1,388-file inherited diff announced itself 1,388 times.
//!
//! This module answers the question an agent can act on -- would these two
//! sessions conflict? -- with Git's own merge condition. Each session's state
//! (HEAD, or a commit built from a private copy of the index when tracked
//! edits are uncommitted, so the session's real index is never rewritten)
//! is merged in memory with `git merge-tree`; a path Git reports as
//! conflicted is high severity, anything else is low. Untracked files are
//! invisible to that merge, so an untracked overlap is high only when the two
//! sessions' files differ. Classification is best-effort: any Git failure
//! leaves the pair low and unclassified, and nothing here stops the broker.
//!
//! Results are cached per pair in broker metadata, keyed by both sessions'
//! state and the overlapping path set, so repeated refreshes run no merge
//! simulation. The same cache records what was last announced, so a
//! `lease.overlap` event is emitted once when a pair starts overlapping and
//! again only when its severity or conflicting paths change.

use crate::git::GitRepo;
use crate::leases::Overlap;
use crate::{Broker, BrokerOpError};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

mod announce;
mod classify_entry;
mod classify_into;
mod pass;
mod ranking;
mod session_state;
mod severity;
mod snapshot;

use announce::announcement_signature;
pub(crate) use announce::cached_conflicting_paths;
pub(crate) use announce::mid_operation_advice;
use announce::read_cache;
use ranking::build_pair;
pub use ranking::group_overlaps;
pub use ranking::rank;
use session_state::classify;
use session_state::input_key;
use session_state::session_state;
pub use severity::overlap_state_reads;
use severity::pair_key_string;
use severity::retain_live_pairs;

/// Broker metadata key holding the per-pair classification cache.
const PAIR_CACHE_META_KEY: &str = "lease.overlap.pairs.v1";

/// How many paths a pair lists before summarising the rest as a count.
pub const OVERLAP_SAMPLE_PATHS: usize = 5;

/// Wall-clock budget for one classification pass. Reading a session's state
/// runs Git in its worktree, which on a loaded host with large worktrees can
/// take seconds; past the budget the remaining pairs keep their last verdict
/// (or report themselves unclassified) and the next refresh continues.
pub(crate) const CLASSIFY_BUDGET: std::time::Duration = std::time::Duration::from_secs(10);

/// Reason recorded on a pair the budget left unclassified.
pub const BUDGET_EXHAUSTED_REASON: &str =
    "not classified: the classification time budget ran out; the next lease refresh continues";

/// Whether two sessions' overlapping edits would conflict when merged.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum OverlapSeverity {
    /// Same paths, but the edits merge cleanly (or could not be classified).
    Low,
    /// Git reports a conflict on at least one overlapping path.
    High,
}

/// Every overlapping path between two live sessions, as one ranked finding.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct OverlapPair {
    /// Lower session id first; the pair is unordered.
    pub session_a: i64,
    pub session_b: i64,
    pub severity: OverlapSeverity,
    /// Overlapping paths in total.
    pub paths_count: usize,
    /// Paths on which Git reports a conflict (all of them, sorted).
    pub conflicting_paths: Vec<String>,
    /// Up to [`OVERLAP_SAMPLE_PATHS`] overlapping paths, conflicting first.
    pub sample_paths: Vec<String>,
    /// False when the pair has not been classified yet, or classification
    /// failed; the severity is then `low` and `reason` says why.
    pub classified: bool,
    pub reason: String,
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
struct CachedPair {
    /// Digest of both sessions' states and the overlapping path set.
    input_key: String,
    severity: Option<OverlapSeverity>,
    conflicting_paths: Vec<String>,
    classified: bool,
    reason: String,
    /// Signature of the last `lease.overlap` event emitted for this pair.
    announced: Option<String>,
}

type PairKey = (i64, i64);

/// Session states read by classification since the process started. Lets a
/// test prove a pass reads each session once, however many pairs it is in.
static STATE_READS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Session states read side by side before the budget is checked again.
const STATE_READ_BATCH: usize = 8;

/// Why one session's state could not be read for a merge simulation.
#[derive(Clone)]
enum StateError {
    /// The worktree is part-way through a merge, rebase, cherry-pick or
    /// revert, or holds unresolved conflicts. Not an error in the broker: the
    /// pair stays unclassified, and the reason says what to finish.
    MidOperation(String),
    Other(String),
}

/// One session's state for a merge simulation: a commit plus the identity
/// that decides whether a cached verdict is still valid.
struct SessionState {
    commit: String,
    /// Tree of the state commit: stable across refreshes, while a rebuilt
    /// working-state commit gets a new id every time.
    identity: String,
    untracked: BTreeSet<String>,
    root: std::path::PathBuf,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn overlap(a: i64, b: i64, path: &str) -> Overlap {
        Overlap {
            session_a: a,
            session_b: b,
            path: path.into(),
        }
    }

    #[test]
    fn per_path_overlaps_group_into_one_finding_per_pair() {
        let grouped = group_overlaps(&[
            overlap(1, 2, "b.rs"),
            overlap(1, 2, "a.rs"),
            overlap(1, 3, "a.rs"),
        ]);
        assert_eq!(grouped.len(), 2);
        assert_eq!(
            grouped[&(1, 2)],
            vec!["a.rs".to_string(), "b.rs".to_string()]
        );
    }

    #[test]
    fn conflicting_pairs_rank_first_and_list_conflicts_first() {
        let conflicting = CachedPair {
            classified: true,
            severity: Some(OverlapSeverity::High),
            conflicting_paths: vec!["z.rs".into()],
            ..CachedPair::default()
        };
        let clean = CachedPair {
            classified: true,
            severity: Some(OverlapSeverity::Low),
            ..CachedPair::default()
        };
        let paths: Vec<String> = ["a.rs", "b.rs", "z.rs"].map(String::from).to_vec();
        let mut pairs = vec![
            build_pair((1, 2), &paths, Some(&clean)),
            build_pair((3, 4), &paths, Some(&conflicting)),
        ];
        rank(&mut pairs);
        assert_eq!(
            (pairs[0].session_a, pairs[0].severity),
            (3, OverlapSeverity::High)
        );
        assert_eq!(pairs[0].sample_paths[0], "z.rs");
        assert_eq!(pairs[1].severity, OverlapSeverity::Low);
    }

    #[test]
    fn an_unclassified_pair_is_low_and_says_why() {
        let pair = build_pair((1, 2), &["a.rs".to_string()], None);
        assert_eq!(pair.severity, OverlapSeverity::Low);
        assert!(!pair.classified);
        assert!(pair.reason.contains("not classified"), "{}", pair.reason);
    }
}
