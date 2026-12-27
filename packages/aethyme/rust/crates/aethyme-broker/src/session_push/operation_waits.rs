//! How long a push or a fetch waits for its turn.

use super::*;

/// How long one push or GitHub call may queue for the repository write lock.
pub(super) fn push_operation_wait() -> QueueWait {
    QueueWait::Seconds(60)
}

/// The total deadline for one coordinated default-branch refresh.
///
/// `QueueWait::Seconds` is shared across operation preparation, repository
/// lock admission and the Git child process; it is not a queue-only budget.
/// Thirty seconds leaves room for ordinary contention while keeping refreshes
/// bounded. A timeout with an unknown write outcome still blocks writes until
/// reconciliation; this budget never makes a cached ref safe to assume.
pub(super) fn fetch_operation_wait() -> QueueWait {
    QueueWait::Seconds(30)
}
