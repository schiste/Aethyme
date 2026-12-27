//! Choosing and removing what goes, per class.
//!
//! Deletion sites, and why each removal is safe:
//! - `gate_cache` (`<host cache>/gates/<repository>/<key>`): a cargo target a
//!   gate rebuilds; regenerable. Superseded workspace build units are pruned
//!   out of it first ([`super::gate_prune`]); a whole entry is removed only
//!   while holding the entry's exclusive gate cache lease, so a gate never
//!   loses it mid-run.
//! - `recovery_archives` (`<host state>/recovery-archives/<repository>/<id>`):
//!   only for size, only when every commit it records is contained in the
//!   repository's default branch and it holds no patch, untracked or ignored
//!   file (landed), and only after its manifest's creation time plus its
//!   recorded minimum retention. Never by age alone; an unlanded archive is
//!   never removed here, only reported by id.
//! - `symbol_index`, `graph_stores`, `main_graphs`, `tool_caches`, `qualification_retained`:
//!   indexes and caches rebuilt on demand; a child used within the class's
//!   idle time is kept, and recency is re-read just before removal. The
//!   Node.js compile cache's past days go an hour after their last change;
//!   today's directory is never removed.
//! - `release_artifacts`, `rollout_artifacts`, `quick_test_pools`: leftovers
//!   of release and test runs with Aethyme's exact generated names, removed
//!   whole once nothing in them changed for their age.
//!
//! Every removal first renames the entry aside (atomically, out of its live
//! location), then deletes the renamed copy without following links. A path
//! with a symbolic link anywhere below its root is never removed.

use super::landing::Refusal;
use super::{Budgets, Child, Class, Item, Ledger, Policy, RootKind};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

mod archive_landing_checks;
mod archive_manifest;
mod candidate_removal;
mod candidates;
mod child_rules;
mod child_verdict;
mod content_checks;
mod gate_leases;
mod holds_verdict;
mod plan;
mod refusal_checks;
mod tree_removal;

pub use archive_landing_checks::{
    archive_landed, archive_landed_with, archive_landing, archive_landing_with,
};
pub use archive_manifest::{DAMAGED_ARCHIVE_REASON, archive_landing_and_holds};
use archive_manifest::{manifest_landing, read_manifest};
pub use candidate_removal::{delete_tree, remove, remove_protected, with_gate_cache_lease};
pub(crate) use candidates::duration_ms;
pub use candidates::{Candidate, Reason};
use child_rules::last_used;
pub(super) use child_rules::{ChildRule, child_candidate};
pub(super) use child_verdict::{ChildFate, child_fate};
pub use content_checks::{UNPROVEN_PREFIX, link_free};
use content_checks::{content_and_commits, recent_change};
pub use gate_leases::leased_gate_caches;
pub use holds_verdict::ArchiveHolds;
pub use plan::{GATE_CACHE_LAST_ENTRY_IDLE, gate_cache_by_repository, gate_entry_expired, plan};
pub use refusal_checks::refuse;
pub use tree_removal::{delete_tree_measured, sweep_aside};
