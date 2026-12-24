//! Build failures and Cargo commands.

use super::*;

/// Whether the gate failed before it could run anything.
///
/// A broken build and a failing assertion are both the diff's fault, but they
/// are different repairs: one fixes a symbol, the other fixes behaviour.
/// Filing both as `TestFailure` hid that -- a stale test import of a renamed
/// symbol was recorded as a test failure, and the only tell was in the
/// numbers: exit 101 after 24s, against the ~400s a run that reaches the tests
/// takes.
///
/// This stays behind the resource and environment checks on purpose. A build
/// that dies because the disk is full is a host problem, and classifying it
/// here would let the tree-hash cache condemn the very change that frees the
/// space.
///
/// Scoped to cargo, whose "could not compile" line is unambiguous and is
/// emitted only when compilation itself failed. Other gates have no portable
/// equivalent, so they keep their existing classification rather than guess.
pub(super) fn is_build_failure(command: &str, log_path: &Path) -> bool {
    command_mentions_cargo(command) && log_contains_any(log_path, &["could not compile"])
}

pub(super) fn command_mentions_cargo(command: &str) -> bool {
    command
        .split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '_' && ch != '-')
        .any(|part| part == "cargo")
}
