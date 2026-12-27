//! Counting why a stored answer was not used.

use super::*;

impl Miss {
    /// The phase counter this miss adds one occurrence to.
    pub(crate) fn counter(self) -> &'static str {
        match self {
            Miss::Unsupported => "changed_files_miss_unsupported",
            Miss::SymbolicBase => "changed_files_miss_symbolic_base",
            Miss::WorktreeUnreadable => "changed_files_miss_worktree_unreadable",
            Miss::NoWatcher => "changed_files_miss_no_watcher",
            Miss::NoCounter => "changed_files_miss_no_counter",
            Miss::IndexUnreadable => "changed_files_miss_index_unreadable",
            Miss::NoAnswer => "changed_files_miss_no_answer",
            Miss::CounterMoved => "changed_files_miss_counter_moved",
            Miss::BaseChanged => "changed_files_miss_base_changed",
            Miss::IndexChanged => "changed_files_miss_index_changed",
            Miss::AnswerExpired => "changed_files_miss_answer_expired",
        }
    }
}

/// Add one zero-length occurrence of `name`: a count in `phase_counts`.
pub(super) fn count(name: &'static str) {
    crate::phase_telemetry::add(name, Duration::ZERO);
}
