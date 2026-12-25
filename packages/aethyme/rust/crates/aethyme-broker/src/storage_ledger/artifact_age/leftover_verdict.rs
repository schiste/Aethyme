//! Whether a leftover worktree root may be removed.

use super::*;

/// What a scan of a candidate leftover worktree root found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MarkerScan {
    /// Nothing but Aethyme's marker files and directories.
    pub only_markers: bool,
    /// An entry with one of Aethyme's names (`.aethyme*`).
    pub evidence: bool,
    /// The newest modification time inside, the root included (epoch ms).
    pub newest_ms: u64,
}

/// What is known about one candidate leftover worktree root.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LeftoverFacts {
    /// A registered worktree root whose repository still exists.
    pub registered_live: bool,
    /// A quick-test pool (`aethyme-broker-quick-test-*`).
    pub quick_test: bool,
    /// Whether the repository its worktree-root marker names exists; `None`
    /// without a marker.
    pub marker_repository_exists: Option<bool>,
    /// `None` when it could not be scanned completely.
    pub scan: Option<MarkerScan>,
}

/// Whether a candidate leftover worktree root may be removed at `now_ms`;
/// `Err` is why it stays.
pub fn judge_leftover_root(
    facts: LeftoverFacts,
    now_ms: u64,
    max_age: Duration,
) -> Result<(), &'static str> {
    if facts.registered_live {
        return Err("registered");
    }
    if !facts.quick_test && facts.marker_repository_exists == Some(true) {
        return Err("repository_exists");
    }
    let Some(scan) = facts.scan else {
        return Err("not_scanned");
    };
    if !scan.only_markers {
        return Err("holds_content");
    }
    if !scan.evidence && !facts.quick_test {
        return Err("not_aethyme");
    }
    if scan.newest_ms == 0 || now_ms.saturating_sub(scan.newest_ms) < duration_ms(max_age) {
        return Err("recent");
    }
    Ok(())
}
