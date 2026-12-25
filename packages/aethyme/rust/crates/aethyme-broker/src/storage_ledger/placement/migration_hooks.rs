//! The outcome of one move, and the test hooks of the migration.

#[cfg(test)]
use super::*;

/// How one archive's move ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Moved {
    /// Moved; the bytes and files copied (0 for a rename).
    Done(u64, u64),
    /// Left in place for now.
    Skipped(&'static str),
    /// Left in place; something is wrong with it or its destination.
    Failed(String),
    /// The pass ran out of time during the copy; nothing changed.
    OutOfTime,
}

pub(super) fn crashed_for_test(point: &'static str) -> bool {
    #[cfg(test)]
    {
        CRASH_FOR_TEST.with(std::cell::Cell::get) == Some(point)
    }
    #[cfg(not(test))]
    {
        let _ = point;
        false
    }
}

pub(super) fn force_copy() -> bool {
    #[cfg(test)]
    {
        FORCE_COPY_FOR_TEST.with(std::cell::Cell::get)
    }
    #[cfg(not(test))]
    {
        false
    }
}
