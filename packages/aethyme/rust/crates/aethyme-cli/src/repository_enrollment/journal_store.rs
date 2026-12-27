//! The enrollment lock and journal on disk.

use super::*;

pub(super) fn acquire_enrollment_lock(common_dir: &Path) -> Result<EnrollmentLock, String> {
    let directory = common_dir.join("aethyme-broker");
    std::fs::create_dir_all(&directory)
        .map_err(|error| format!("create enrollment runtime directory: {error}"))?;
    let path = directory.join("enrollment-publication.lock");
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&path)
        .map_err(|error| format!("open enrollment lock: {error}"))?;
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        // SAFETY: `file` is a live `File` opened above and still owned here,
        // so `as_raw_fd` yields a valid descriptor. `flock` takes the descriptor
        // by value and only sets an advisory lock on it; it dereferences
        // nothing and cannot invalidate the borrow.
        let result = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        if result != 0 {
            return Err("another first-enrollment execution holds the repository lock".into());
        }
    }
    Ok(EnrollmentLock { _file: file })
}

pub(super) fn read_journal(path: &Path) -> Result<EnrollmentJournal, String> {
    let bytes = std::fs::read(path).map_err(|error| format!("read enrollment journal: {error}"))?;
    let journal: EnrollmentJournal = serde_json::from_slice(&bytes)
        .map_err(|error| format!("parse enrollment journal: {error}"))?;
    if journal.schema_version != PLAN_SCHEMA_VERSION {
        return Err(format!(
            "unsupported enrollment journal schema {}",
            journal.schema_version
        ));
    }
    Ok(journal)
}

pub(super) fn write_journal(path: &Path, journal: &EnrollmentJournal) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("create enrollment journal directory: {error}"))?;
    }
    let bytes = serde_json::to_vec_pretty(journal)
        .map_err(|error| format!("serialize enrollment journal: {error}"))?;
    let temporary = path.with_extension(format!("tmp-{}", std::process::id()));
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&temporary)
        .map_err(|error| format!("create enrollment journal replacement: {error}"))?;
    let result = (|| {
        file.write_all(&bytes)
            .map_err(|error| format!("write enrollment journal: {error}"))?;
        file.sync_all()
            .map_err(|error| format!("sync enrollment journal: {error}"))?;
        std::fs::rename(&temporary, path)
            .map_err(|error| format!("replace enrollment journal: {error}"))?;
        if let Some(parent) = path.parent() {
            File::open(parent)
                .and_then(|directory| directory.sync_all())
                .map_err(|error| format!("sync enrollment journal directory: {error}"))?;
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

pub(super) fn maybe_stop_after(phase: EnrollmentPhase) -> Result<(), String> {
    if cfg!(debug_assertions)
        && std::env::var("AETHYME_TEST_ENROLLMENT_STOP_AFTER_PHASE")
            .ok()
            .as_deref()
            == Some(phase.as_str())
    {
        return Err(format!(
            "test interruption after persisted enrollment phase {}; resume with the same confirmed plan digest",
            phase.as_str()
        ));
    }
    Ok(())
}
