//! Whether the lock is still held, and letting it go.

use super::*;

impl WorkerLock {
    /// Whether the lock is still this worker's.
    pub fn held(&self) -> bool {
        fs::read(&self.path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<LockRecord>(&bytes).ok())
            .is_some_and(|record| record.token == self.record.token)
    }

    pub fn lost(&self) -> bool {
        self.lost
    }
}

impl Drop for WorkerLock {
    fn drop(&mut self) {
        if self.held() {
            crate::warn_unrecorded(
                "release the storage worker lock",
                fs::remove_file(&self.path),
            );
        }
    }
}
