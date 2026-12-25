//! Creating a reservation.

use super::*;

/// Reserve `slug` for `worktree_path` and `branch`. The caller must hold the
/// wide lifecycle lock (invariant 1). Creates the reservation file, locks it,
/// writes the record, then creates the destination directory empty.
pub(crate) fn reserve(
    main_root: &Path,
    slug: &str,
    worktree_path: &Path,
    branch: &str,
    base: &str,
) -> io::Result<Reserve> {
    let directory = reservations_directory(main_root)?;
    let lock_path = reservation_path(&directory, slug);
    let mut options = OpenOptions::new();
    options.read(true).write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
        options.mode(0o600);
    }
    let file = match options.open(&lock_path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => return Ok(Reserve::Taken),
        Err(error) => return Err(error),
    };
    // Only a reader probing liveness can hold this brand-new file, and only
    // for an instant (reapers and other reservations need the wide lock we
    // hold), so wait for it rather than abandon the slug.
    if let Err(error) = file.lock() {
        crate::warn_unrecorded(
            "remove an unlockable start reservation file",
            std::fs::remove_file(&lock_path),
        );
        return Err(error);
    }
    // From here on, dropping `reservation` unlinks and unlocks the file.
    let mut reservation = StartReservation {
        file: Some(file),
        lock_path,
        worktree_path: None,
    };
    let record = ReservationRecord {
        pid: std::process::id(),
        process_start: i32::try_from(std::process::id())
            .ok()
            .and_then(crate::gates::process_start_time)
            .unwrap_or(0),
        worktree_path: worktree_path.to_path_buf(),
        branch: branch.to_string(),
        base: base.to_string(),
        created_at_ms: crate::clock::epoch_ms(),
    };
    let bytes = serde_json::to_vec(&record).map_err(io::Error::other)?;
    reservation
        .file
        .as_mut()
        .expect("a new reservation holds its file")
        .write_all(&bytes)?;
    if let Some(parent) = worktree_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    match std::fs::create_dir(worktree_path) {
        Ok(()) => {
            let held = comparable(worktree_path);
            if let Ok(mut set) = held_here().lock() {
                set.insert(held.clone());
            }
            reservation.worktree_path = Some(held);
            Ok(Reserve::Reserved(reservation))
        }
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            drop(reservation);
            Ok(Reserve::Taken)
        }
        Err(error) => Err(error),
    }
}
