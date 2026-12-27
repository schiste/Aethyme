//! Opening, creating, staging, publishing and schema-checking the redb
//! store file.

use super::*;

mod artifact;
mod database;
mod delete;
mod indexing;
mod metadata;
mod open;
mod paths;
mod read_only;
mod read_only_access;
mod schema;
mod staging;

pub(super) use database::{open_or_create_database, open_read_only_database};
use read_only_access::current_head_commit;
pub(super) use schema::{ensure_schema, verify_schema_read_only};

/// How a read path should react to a store built from an older commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FreshnessPolicy {
    /// Fail the open with [`GraphStoreError::IndexedAtDifferentCommit`].
    ///
    /// Appropriate for consumers that will act on the answer, such as a
    /// gate or an automated edit planner, where a graph describing
    /// yesterday's code is worse than no graph.
    RefuseStale,
    /// Open anyway. The caller is expected to surface the freshness
    /// result in its own output.
    Ignore,
}

/// Outcome of comparing the store's recorded commit against HEAD.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Freshness {
    /// The store was built from the current HEAD.
    Current,
    /// The store was built from an earlier commit.
    Stale { indexed: String, head: String },
    /// Either side of the comparison is unavailable.
    Unknown,
}
