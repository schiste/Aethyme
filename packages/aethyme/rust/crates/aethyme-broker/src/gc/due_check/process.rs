//! The entry of the detached check process.

use super::*;

/// `gc __check-due <root>`: run the worker admission an open claimed. The
/// open resumes only a confirmed journal, so admission runs exactly once.
pub(crate) fn run_due_check_process(root: &Path) -> Result<(), BrokerOpError> {
    let mut broker = Broker::open_for_cleanup_resolve(root)?;
    broker.maybe_start_artifact_sweep_worker(false)
}
