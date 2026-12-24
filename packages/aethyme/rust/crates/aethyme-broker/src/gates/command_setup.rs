//! Database folder, allowance and lateness.

use super::*;

/// The private directory holding one gate command's broker database.
///
/// The name carries the owning process id, not only tempfile's random suffix.
/// That suffix comes from fastrand, whose unix seed hashes nothing but the
/// monotonic clock and the thread id -- no OS entropy -- so two gate workers
/// that seed in the same clock tick draw identical names. While both
/// directories exist tempfile retries past the clash, but gates on the same
/// owner paths run one after the other: the second worker then recreates the
/// first worker's just-deleted path, and a child that escaped the first gate
/// (#361) would write into the second gate's database while both logs name
/// the same file (#430). Concurrent workers are distinct live processes, so
/// their ids cannot collide however their generators were seeded.
pub(super) fn isolated_broker_db_dir(
    run_dir: &Path,
    owner_pid: u32,
) -> std::io::Result<tempfile::TempDir> {
    tempfile::Builder::new()
        .prefix(&format!("broker-db-{owner_pid}-"))
        .tempdir_in(run_dir)
}

pub(super) fn require_command_allowance(deadline: Option<Instant>) -> Result<(), std::io::Error> {
    if deadline.is_some_and(|cutoff| Instant::now() >= cutoff) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            "native gate allowance exhausted before command dispatch",
        ));
    }
    Ok(())
}

pub(super) fn command_completion_is_late(deadline: Option<Instant>) -> bool {
    deadline.is_some_and(|cutoff| Instant::now() >= cutoff)
}
