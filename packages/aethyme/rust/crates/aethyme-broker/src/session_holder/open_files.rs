//! Open-file observations for checkout removal.

use super::*;

/// One host-wide open-file observation for a checkout retirement run,
/// bounded by `budget`. The run takes it once and judges every checkout with
/// it; tests on this thread observe the queued or fixed snapshot instead.
pub(crate) fn retirement_run_process_use_snapshot(
    budget: Duration,
) -> crate::reclaim::OpenFileSnapshot {
    retirement_run_process_use_snapshot_with_limit(budget, budget)
}

/// [`retirement_run_process_use_snapshot`] allowing `lsof` up to `limit`
/// (within `budget`), for the retry of an observation that ran out of time.
pub(crate) fn retirement_run_process_use_snapshot_with_limit(
    budget: Duration,
    limit: Duration,
) -> crate::reclaim::OpenFileSnapshot {
    #[cfg(test)]
    if let Some(snapshot) = TEST_PROCESS_USE_QUEUE
        .with(|queue| queue.borrow_mut().pop_front())
        .or_else(|| TEST_PROCESS_USE_SNAPSHOT.with(|cell| cell.borrow().clone()))
    {
        return snapshot;
    }
    if limit <= Duration::from_secs(10) {
        return crate::reclaim::open_file_snapshot_under_with_budget(Path::new("/"), budget);
    }
    crate::reclaim::open_file_snapshot_under_with_limit(Path::new("/"), budget, limit)
}

/// One host-wide open-file observation for a checkout trash deleter run,
/// bounded by `budget`.
#[cfg(not(test))]
pub(crate) fn trash_deleter_process_use_snapshot(
    budget: Duration,
) -> crate::reclaim::OpenFileSnapshot {
    crate::reclaim::open_file_snapshot_under_with_budget(Path::new("/"), budget)
}

/// Tests on this thread observe the fixed snapshot, or, when none is set,
/// what this process itself has open. The real listing includes the deleter
/// too: one that opens an entry before it looks finds that entry in use.
#[cfg(test)]
pub(crate) fn trash_deleter_process_use_snapshot(
    _budget: Duration,
) -> crate::reclaim::OpenFileSnapshot {
    if let Some(snapshot) = TEST_PROCESS_USE_SNAPSHOT.with(|cell| cell.borrow().clone()) {
        return snapshot;
    }
    #[cfg(target_os = "macos")]
    let path_of = |fd: i32| {
        let mut path = [0_u8; libc::PATH_MAX as usize];
        // SAFETY: `F_GETPATH` writes at most `PATH_MAX` bytes, NUL included,
        // and fails on a descriptor that is not open.
        let found = unsafe { libc::fcntl(fd, libc::F_GETPATH, path.as_mut_ptr()) } == 0;
        let text = std::ffi::CStr::from_bytes_until_nul(&path).ok()?;
        found.then(|| std::path::PathBuf::from(text.to_string_lossy().into_owned()))
    };
    #[cfg(not(target_os = "macos"))]
    let path_of = |fd: i32| std::fs::read_link(format!("/proc/self/fd/{fd}")).ok();
    let open = (0..1024)
        .filter_map(|fd| {
            Some(crate::reclaim::OpenFileUse {
                pid: std::process::id(),
                command: "this test".into(),
                descriptor: fd.to_string(),
                file_type: None,
                path: path_of(fd)?,
            })
        })
        .collect();
    crate::reclaim::OpenFileSnapshot::Complete(open)
}
