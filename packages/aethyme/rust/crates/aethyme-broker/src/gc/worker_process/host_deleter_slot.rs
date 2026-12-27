//! The one-deleter-per-host slot.

use super::*;

/// Outcome of waiting for the host-wide single-deleter lock.
pub(crate) enum HostDeleterSlot {
    /// This worker is the machine's only unattended deleter until it drops.
    Held(crate::file_lock::ExclusiveFileLock),
    /// No host state directory could hold the lock; proceed unserialised
    /// rather than strand the reclaim.
    Unavailable,
    /// Another repository's worker kept the lock for the whole wait.
    Busy,
}

/// The directory that holds the host deleter lock (and the host judging
/// permits): the broker's host state directory, shared by every repository
/// on this machine. Unit tests opt in per thread so parallel tests never
/// contend on a real host directory.
pub(in super::super) fn host_deleter_lock_directory() -> Option<PathBuf> {
    #[cfg(test)]
    {
        tests::HOST_DELETER_DIRECTORY.with(|directory| directory.borrow().clone())
    }
    #[cfg(not(test))]
    {
        crate::host_state::default_host_state_dir().map(|directory| directory.join("run"))
    }
}

/// The directory holding the host-wide shared preparation cache measurement
/// lock: the same host state directory as the deleter lock.
pub(crate) fn measurement_host_lock_directory() -> Option<PathBuf> {
    host_deleter_lock_directory()
}

/// Wait up to `wait` for the host deleter lock in `directory`, trying again
/// every `poll` and sleeping with `sleep`. Returns the slot and the time
/// spent waiting.
pub(crate) fn wait_for_host_deleter_slot(
    directory: Option<&Path>,
    wait: Duration,
    poll: Duration,
    mut sleep: impl FnMut(Duration),
) -> (HostDeleterSlot, Duration) {
    let Some(directory) = directory else {
        return (HostDeleterSlot::Unavailable, Duration::ZERO);
    };
    if std::fs::create_dir_all(directory).is_err() {
        return (HostDeleterSlot::Unavailable, Duration::ZERO);
    }
    let path = directory.join(HOST_DELETER_LOCK_FILE);
    let mut waited = Duration::ZERO;
    loop {
        let attempt = crate::file_lock::open_lock_file(&path)
            .and_then(crate::file_lock::ExclusiveFileLock::try_acquire);
        match attempt {
            Ok(Some(lock)) => return (HostDeleterSlot::Held(lock), waited),
            Ok(None) => {}
            Err(_) => return (HostDeleterSlot::Unavailable, waited),
        }
        if waited >= wait {
            return (HostDeleterSlot::Busy, waited);
        }
        let step = poll
            .max(Duration::from_millis(1))
            .min(wait.saturating_sub(waited));
        sleep(step);
        waited += step;
    }
}
