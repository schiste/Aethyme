//! The names of the checks and the seam that neuters one in tests.

use super::*;

/// One check of the rule, so a test can neuter it and show which fixture
/// depends on it.
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SafetyCheck {
    InProgress,
    Stash,
    HeadContained,
    BranchContained,
    /// The remote is asked for the session branch, not the local tracking ref.
    RemoteAsked,
    /// The diff base is not exempt.
    DiffBaseNotExempt,
    Staged,
    Unstaged,
    /// Assume-unchanged and skip-worktree entries make the tree unexamined.
    IndexFlags,
    Untracked,
}

#[cfg(test)]
thread_local! {
    static NEUTERED: std::cell::RefCell<Vec<SafetyCheck>> = const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(test)]
thread_local! {
    pub(super) static FAIL_NEXT_LOOKS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// The next `looks` rule evaluations on this thread fail as `Untracked`, as
/// a transient file would make them (tests only).
#[cfg(test)]
pub(crate) fn fail_next_looks_for_test(looks: u32) {
    FAIL_NEXT_LOOKS.with(|remaining| remaining.set(looks));
}

/// Skip `check` on this thread until `None` (tests only).
#[cfg(test)]
pub(crate) fn neuter_for_test(check: Option<SafetyCheck>) {
    NEUTERED.with(|neutered| *neutered.borrow_mut() = check.into_iter().collect());
}

#[cfg(test)]
pub(super) fn neutered(check: SafetyCheck) -> bool {
    NEUTERED.with(|neutered| neutered.borrow().contains(&check))
}

#[cfg(not(test))]
#[allow(dead_code)]
#[derive(Clone, Copy)]
pub(super) enum SafetyCheck {
    InProgress,
    Stash,
    HeadContained,
    BranchContained,
    RemoteAsked,
    DiffBaseNotExempt,
    Staged,
    Unstaged,
    /// Assume-unchanged and skip-worktree entries make the tree unexamined.
    IndexFlags,
    Untracked,
}

#[cfg(not(test))]
pub(super) const fn neutered(_check: SafetyCheck) -> bool {
    false
}
