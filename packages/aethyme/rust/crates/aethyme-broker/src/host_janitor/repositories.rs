//! Repository cleanup from the host's one schedule: each repository Aethyme
//! recorded on this host gets its own `aethyme broker gc sweep`, so one that
//! has no per-repository service still empties its checkout trash and expired
//! build caches.
//!
//! The janitor decides only who is next. What goes, and at what pace, stays
//! with that repository's broker, its policy and the one host-wide deleter.
//! This process reads recorded paths and file metadata only; it never
//! lists a worktree root, because a launchd job that opens a directory on a
//! removable volume can wait for ever on a privacy prompt nobody sees. Only
//! the bounded child opens those, and a timeout ends it.

use super::policy::Tier;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

mod due_checks;
mod history;
mod serving;

pub use due_checks::due;
pub use due_checks::served_by_own_service;
pub use history::ever_recorded;
pub use history::recorded;
pub use serving::serve;

/// A repository whose own service finished a pass this recently is left to it.
const OWN_SERVICE_FRESH_MS: u64 = 2 * 60 * 60 * 1000;

/// One child's longest run; never longer than what the pass has left.
const CHILD_TIMEOUT: Duration = Duration::from_secs(300);

/// With less than this left, the next repository waits for the next tick.
const CHILD_MINIMUM: Duration = Duration::from_secs(30);

/// What one repository's turn did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepositoryReport {
    pub repository: PathBuf,
    /// `would_run`, `ok`, `failed:<code>`, `timed_out`, `output_limit` or
    /// `spawn_failed`.
    pub sweep: String,
    /// The same for `gc trash drain`; absent when the sweep failed or no
    /// time was left.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drain: Option<String>,
    pub elapsed_ms: u64,
}

impl RepositoryReport {
    /// Whether this was the repository's turn. A drain that exits with an
    /// error is refused at once, mostly because another repository's deleter
    /// holds the one host-wide slot, so it costs little to ask again soon.
    pub fn counts(&self) -> bool {
        self.drain
            .as_deref()
            .is_none_or(|drain| !drain.starts_with("failed:"))
    }
}

/// Runs `aethyme <args>` in one repository; tests replace it.
pub type Runner<'a> = dyn FnMut(&Path, &[&str], Duration) -> String + 'a;
