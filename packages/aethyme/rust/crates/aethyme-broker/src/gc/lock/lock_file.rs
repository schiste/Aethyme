//! Creating the lock file, and removing it on drop.

use super::*;

/// A lock file younger than this without a readable PID is being written.
pub(in super::super) const GC_LOCK_FILE_WRITE_GRACE: Duration = Duration::from_secs(5);

pub(in super::super) fn gc_lock_file_is_young(path: &Path) -> bool {
    std::fs::symlink_metadata(path)
        .ok()
        .and_then(|metadata| metadata.modified().ok())
        .and_then(|modified| modified.elapsed().ok())
        .is_some_and(|age| age < GC_LOCK_FILE_WRITE_GRACE)
}

/// Create the GC lock file with this process's PID already in it, so no
/// reader ever sees it empty: the PID is written to a private file that is
/// then hard-linked into place (failing when the lock exists). Where hard
/// links are unavailable it falls back to create-then-write.
pub(in super::super) fn create_gc_lock_file(path: &Path) -> std::io::Result<()> {
    let pid = std::process::id();
    let write_pid = |file: &mut std::fs::File| -> std::io::Result<()> {
        writeln!(file, "{pid}")?;
        file.sync_all()
    };
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    let temporary = path.with_file_name(format!(".gc.lock.{pid}.{nanos}"));
    let staged = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .and_then(|mut file| write_pid(&mut file));
    if staged.is_ok() {
        let linked = std::fs::hard_link(&temporary, path);
        // Best effort: the staged name is private to this attempt.
        std::fs::remove_file(&temporary).ok();
        match linked {
            Ok(()) => return Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => return Err(error),
            // No hard links here: fall back below.
            Err(_) => {}
        }
    } else {
        std::fs::remove_file(&temporary).ok();
    }
    let mut file = std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(path)?;
    write_pid(&mut file)
}

impl Drop for GcLock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
        GC_LOCKS_HELD.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}
