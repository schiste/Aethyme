//! Trying and recording an owner lock.

use super::*;

impl GateOwnerLocks {
    /// Take every owner lock of `gate_name` only if none is held, without
    /// waiting or registering a waiter. `None` when one is held: the locks
    /// already taken are released (their holder lines cleared) on return.
    pub(super) fn try_acquire(
        owner_dir: &Path,
        gate_name: &str,
        owner_paths: &[String],
        holder: &str,
    ) -> Result<Option<Self>, std::io::Error> {
        std::fs::create_dir_all(owner_dir)?;
        let mut paths = gate_owner_lock_paths(owner_dir, gate_name, owner_paths);
        paths.sort();
        paths.dedup();
        let mut acquired = Self {
            locks: Vec::with_capacity(paths.len()),
        };
        for path in paths {
            let file = crate::file_lock::open_lock_file(&path)?;
            let Some(lock) = crate::file_lock::ExclusiveFileLock::try_acquire(file)? else {
                return Ok(None);
            };
            acquired.locks.push(lock);
            acquired
                .locks
                .last()
                .expect("the lock was just pushed")
                .record_holder(holder)?;
        }
        Ok(Some(acquired))
    }

    /// Rewrite every holder line, still under the locks: after a handoff the
    /// gate runs in a different checkout than the one it waited for.
    pub(super) fn record_holder(&self, holder: &str) -> Result<(), std::io::Error> {
        self.locks
            .iter()
            .try_for_each(|lock| lock.record_holder(holder))
    }
}
