//! Installing a progress reporter for the current thread.

use super::*;

/// Report this thread's cache work for one preparation until the guard drops.
/// `resource_db_path` places the record; without it only stderr and the
/// summaries are produced. Call [`lease_acquired`] once the lease is granted.
pub(crate) fn install(
    resource_db_path: Option<&Path>,
    repository: &str,
    session_id: i64,
) -> ActivityGuard {
    install_with(
        resource_db_path,
        repository,
        session_id,
        PROGRESS_INTERVAL,
        // A closed stderr must never fail or abort a drain in progress.
        Box::new(|line| writeln!(std::io::stderr(), "{line}").unwrap_or(())),
    )
}

pub(crate) fn install_with(
    resource_db_path: Option<&Path>,
    repository: &str,
    session_id: i64,
    interval: Duration,
    sink: Box<dyn FnMut(&str)>,
) -> ActivityGuard {
    let now = Instant::now();
    let directory = resource_db_path.and_then(state_directory);
    if let Some(directory) = directory.as_deref() {
        sweep_stale(directory, SystemTime::now());
    }
    let path = directory
        .as_deref()
        .map(|directory| directory.join(record_name(repository, session_id)));
    let reporter = Reporter {
        directory,
        path,
        repository: repository.to_owned(),
        session_id,
        lease_acquired: None,
        lease_acquired_at_ms: None,
        interval,
        next_emit: now + interval,
        open: None,
        summaries: Vec::new(),
        sink,
        wrote_record: false,
        warned_write: false,
    };
    let previous = ACTIVE.with(|active| active.borrow_mut().replace(reporter));
    ActivityGuard {
        previous,
        restored: false,
    }
}

pub(super) fn with_reporter<T>(apply: impl FnOnce(&mut Reporter) -> T) -> Option<T> {
    ACTIVE.with(|active| {
        let mut active = active.try_borrow_mut().ok()?;
        active.as_mut().map(apply)
    })
}
