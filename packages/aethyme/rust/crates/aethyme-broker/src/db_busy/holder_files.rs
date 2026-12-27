//! Write and sweep holder record files.

use super::*;

/// Largest holder record read back; a real one is under 200 bytes.
pub(super) const MAX_HOLDER_RECORD_BYTES: u64 = 4096;

/// Distinguishes this process's temporary record files.
static HOLDER_TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// When this process last swept leftover temporary record files.
static LAST_TEMP_SWEEP_MS: AtomicI64 = AtomicI64::new(0);

/// A temporary record file older than this was left by a writer that died
/// between creating and renaming it.
const TEMP_LEFTOVER_AGE: Duration = Duration::from_secs(60);

/// Remove `<record>.*.tmp` files older than [`TEMP_LEFTOVER_AGE`], at most
/// once a minute per process. Lists a directory, so never under the lock.
pub(super) fn sweep_temporary_records(path: &Path) {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return;
    };
    let now_ms = crate::clock::epoch_ms();
    let last = LAST_TEMP_SWEEP_MS.load(Ordering::Relaxed);
    let interval = i64::try_from(TEMP_LEFTOVER_AGE.as_millis()).unwrap_or(i64::MAX);
    if now_ms.saturating_sub(last) < interval
        || LAST_TEMP_SWEEP_MS
            .compare_exchange(last, now_ms, Ordering::AcqRel, Ordering::Relaxed)
            .is_err()
    {
        return;
    }
    remove_temporary_leftovers(path, name);
}

pub(super) fn remove_temporary_leftovers(path: &Path, name: &str) {
    let Some(directory) = path.parent() else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    let prefix = format!("{name}.");
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let Some(file_name) = file_name.to_str() else {
            continue;
        };
        if !file_name.starts_with(&prefix) || !file_name.ends_with(".tmp") {
            continue;
        }
        let old = entry
            .metadata()
            .and_then(|metadata| metadata.modified())
            .ok()
            .and_then(|modified| modified.elapsed().ok())
            .is_some_and(|age| age >= TEMP_LEFTOVER_AGE);
        if old && entry.file_type().is_ok_and(|kind| kind.is_file()) {
            remove_record_file(&entry.path());
        }
    }
}

/// Write the record to a fresh private file beside it and rename that into
/// place. Nothing at the record's name is ever opened for writing, so a
/// symlink planted there is replaced, not followed.
pub(super) fn write_holder(path: &Path, holder: &WriterHolder) -> std::io::Result<()> {
    use std::io::Write as _;
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| std::io::Error::other("holder record path has no name"))?;
    let sequence = HOLDER_TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let temporary = path.with_file_name(format!("{name}.{}.{sequence}.tmp", std::process::id()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    }
    let written = options.open(&temporary).and_then(|mut file| {
        file.write_all(serde_json::to_string(holder)?.as_bytes())?;
        std::fs::rename(&temporary, path)
    });
    if written.is_err() {
        remove_record_file(&temporary);
    }
    written
}

/// Remove the record of a released lock, unless the next writer already
/// replaced it with its own.
pub(super) fn remove_own_record(path: &Path, own: &WriterHolder) {
    let recorded = read_holder_bytes(path).and_then(|bytes| parse_holder(&bytes));
    if recorded.is_none_or(|holder| holder == *own) {
        remove_record_file(path);
    }
}
