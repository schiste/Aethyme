//! Whether a deadline has passed or the archive has room.

use super::*;

pub(in super::super) fn deadline_expired(deadline: Option<Instant>) -> bool {
    deadline.is_some_and(|deadline| Instant::now() >= deadline)
}

pub(in super::super) fn gc_journal_archive_budget_admits(
    count: usize,
    bytes: u64,
    incoming: u64,
) -> bool {
    count < GC_JOURNAL_ARCHIVE_MAX_COUNT
        && bytes
            .checked_add(incoming)
            .is_some_and(|total| total <= GC_JOURNAL_ARCHIVE_MAX_BYTES)
}

pub(in super::super) fn check_deadline(deadline: Option<Instant>) -> bool {
    deadline.is_some_and(|deadline| Instant::now() >= deadline)
}
