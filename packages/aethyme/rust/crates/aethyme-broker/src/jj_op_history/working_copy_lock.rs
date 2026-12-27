//! Holding the working copy lock of a workspace.

use super::*;

/// Run `body` holding a JJ working copy's lock file the way JJ does on Unix:
/// `flock` the file, confirm the path still names the locked file, and
/// unlink it before unlocking. `None` when it stays busy for `wait`, or the
/// name is a link.
#[cfg(unix)]
pub(super) fn with_working_copy_lock<T>(
    path: &Path,
    wait: Duration,
    body: impl FnOnce() -> T,
) -> Option<T> {
    use std::os::unix::fs::MetadataExt as _;

    let deadline = Instant::now() + wait;
    loop {
        let file = no_follow(
            std::fs::OpenOptions::new()
                .create(true)
                .truncate(false)
                .write(true),
        )
        .open(path)
        .ok()?;
        match file.try_lock() {
            Ok(()) => {
                let same = file
                    .metadata()
                    .ok()
                    .zip(std::fs::symlink_metadata(path).ok())
                    .is_some_and(|(held, named)| {
                        held.ino() == named.ino() && held.dev() == named.dev()
                    });
                if same {
                    let result = body();
                    crate::warn_unrecorded(
                        "remove a released JJ working-copy lock file",
                        std::fs::remove_file(path),
                    );
                    drop(file);
                    return Some(result);
                }
            }
            Err(std::fs::TryLockError::WouldBlock) => {}
            Err(std::fs::TryLockError::Error(_)) => return None,
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[cfg(not(unix))]
pub(super) fn with_working_copy_lock<T>(_: &Path, _: Duration, _: impl FnOnce() -> T) -> Option<T> {
    None
}
