//! The owner locks of running gates.

use super::*;

pub(super) struct GateOwnerLocks {
    pub(super) locks: Vec<crate::file_lock::ExclusiveFileLock>,
}

impl Drop for GateOwnerLocks {
    /// Clear each holder line while the lock is still held, so the next run
    /// to take the lock never shows this run's checkout before it writes its
    /// own line: a reader then sees an empty line ("owner unknown"), not a
    /// stale one. A crash skips this, which is why readers also require the
    /// recorded holder process to still be running.
    fn drop(&mut self) {
        for lock in &self.locks {
            crate::warn_unrecorded("clear a gate owner lock holder line", lock.clear_holder());
        }
    }
}

impl GateOwnerLocks {
    /// Take every owner lock of `gate_name`, in a fixed order.
    ///
    /// A free lock is taken silently. A held one is named with its holder (the
    /// worker that wrote itself into the lock file) and re-reported every
    /// `report_every` until it frees, so a gate queued behind another never
    /// sits silent for minutes.
    #[cfg(test)]
    pub(super) fn acquire(
        owner_dir: &Path,
        gate_name: &str,
        owner_paths: &[String],
        holder: &str,
        report_every: Duration,
        progress: &dyn GateProgressSink,
        waits: (&Path, Option<i64>),
    ) -> Result<Self, std::io::Error> {
        Self::acquire_bounded(
            owner_dir,
            gate_name,
            owner_paths,
            holder,
            report_every,
            progress,
            waits,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn acquire_bounded(
        owner_dir: &Path,
        gate_name: &str,
        owner_paths: &[String],
        holder: &str,
        report_every: Duration,
        progress: &dyn GateProgressSink,
        waits: (&Path, Option<i64>),
        deadline: Option<Instant>,
    ) -> Result<Self, std::io::Error> {
        std::fs::create_dir_all(owner_dir)?;
        let mut paths = gate_owner_lock_paths(owner_dir, gate_name, owner_paths);
        paths.sort();
        paths.dedup();

        // Every lock goes into the guard as soon as it is taken, so a later
        // lock that times out or fails still clears the holder lines of the
        // ones already taken before they are released.
        let mut acquired = Self {
            locks: Vec::with_capacity(paths.len()),
        };
        for path in paths {
            let started = Instant::now();
            let mut next_report = Duration::ZERO;
            // Recorded on the first contended poll, so `broker status` lists
            // this gate as waiting; removed when the lock is taken.
            let mut registration: Option<crate::waiters::WaitRegistration> = None;
            let lock = loop {
                if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        "gate owner admission deadline exhausted",
                    ));
                }
                let file = crate::file_lock::open_lock_file(&path)?;
                if let Some(lock) = crate::file_lock::ExclusiveFileLock::try_acquire(file)? {
                    break lock;
                }
                if progress.early_verification_cancelled().is_some() {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::WouldBlock,
                        "gate owner lock is occupied",
                    ));
                }
                let waited = started.elapsed();
                if waited >= next_report {
                    let held_by = describe_owner_lock_holder(&path);
                    progress.report(&format!(
                        "gate {gate_name} waiting for an owner lock held by {held_by} ({}s)",
                        waited.as_secs()
                    ));
                    let held_by = format!("held by {held_by}");
                    match registration.as_mut() {
                        Some(registration) => registration.update_holder(&held_by),
                        None => {
                            registration = Some(crate::waiters::WaitRegistration::start(
                                waits.0,
                                waits.1,
                                crate::waiters::WAIT_GATE_OWNER_LOCK,
                                &format!(
                                    "{gate_name} ({})",
                                    path.file_name()
                                        .map(|name| name.to_string_lossy())
                                        .unwrap_or_default()
                                ),
                                &held_by,
                            ));
                        }
                    }
                    next_report = waited + report_every;
                }
                let sleep = deadline
                    .map(|d| {
                        d.saturating_duration_since(Instant::now())
                            .min(OWNER_LOCK_POLL)
                    })
                    .unwrap_or(OWNER_LOCK_POLL);
                std::thread::sleep(sleep);
            };
            acquired.locks.push(lock);
            acquired
                .locks
                .last()
                .expect("the lock was just pushed")
                .record_holder(holder)?;
        }
        Ok(acquired)
    }
}
