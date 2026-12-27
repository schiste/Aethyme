//! The guard of one host operation.

use super::*;

pub struct HostOperationGuard {
    pub(super) conn: Connection,
    pub(super) _lock: HostRemoteLock,
    pub(super) operation: HostOperation,
    pub(super) terminal: bool,
}

impl Drop for HostOperationGuard {
    fn drop(&mut self) {
        if !self.terminal && self.operation.status == OperationStatus::Prepared {
            let now = now_ms();
            crate::warn_unrecorded(
                "mark an abandoned host operation failed",
                self.conn.execute(
                    "UPDATE host_operations SET status='failed', updated_at=?2, finished_at=?2
                     WHERE operation_id=?1 AND status='prepared'",
                    params![self.operation.operation_id, now],
                ),
            );
        }
    }
}
