//! The breeze view of the ledger: the per-diff lane's budgets, dedupe and
//! gate never see another lane's sessions.

use std::path::Path;

use super::ledger::{LedgerRow, load_all};

/// The breeze rows, oldest first, and the count of unreadable lines.
pub fn load(main_root: &Path) -> (Vec<LedgerRow>, usize) {
    let (mut rows, invalid) = load_all(main_root);
    rows.retain(|row| row.lane == "breeze");
    (rows, invalid)
}
