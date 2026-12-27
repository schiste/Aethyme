//! Judging and removing one leftover lock or hold file.

use super::*;

pub(super) fn judge_gc_lock_staging(
    path: &Path,
    pid: u32,
    created_nanos: u128,
    gc_lock_holder: Option<u32>,
    now: SystemTime,
) -> Result<(), &'static str> {
    let metadata = std::fs::symlink_metadata(path).map_err(|_| "unreadable")?;
    if !metadata.file_type().is_file() {
        return Err("not_a_file");
    }
    let created = SystemTime::UNIX_EPOCH
        + Duration::from_nanos(u64::try_from(created_nanos).map_err(|_| "unreadable")?);
    let named_age = now.duration_since(created).unwrap_or_default();
    let modified_age = age_of(&metadata, now).unwrap_or_default();
    if named_age <= GC_LOCK_STAGING_MAX_AGE || modified_age <= GC_LOCK_STAGING_MAX_AGE {
        return Err("too_young");
    }
    let alive = crate::broker::pid_alive(i64::from(pid));
    if alive && gc_lock_holder == Some(pid) {
        return Err("lock_held");
    }
    if alive {
        // A live PID is the creator unless the process provably started
        // after the file was written (a reused PID). Where the start time is
        // unknown, the live process is taken for the creator.
        let created_ms = i64::try_from(created_nanos / 1_000_000).unwrap_or(i64::MAX);
        let reused = i32::try_from(pid)
            .ok()
            .and_then(crate::gates::process_started_at_ms)
            .is_some_and(|started| started > created_ms);
        if !reused {
            return Err("pid_alive");
        }
    }
    Ok(())
}

/// The files to remove when the hold directory at `path` may go.
pub(super) fn judge_maintenance_hold(
    path: &Path,
    main_root: &Path,
    now: SystemTime,
) -> Result<Vec<std::path::PathBuf>, &'static str> {
    let metadata = std::fs::symlink_metadata(path).map_err(|_| "unreadable")?;
    if !metadata.file_type().is_dir() {
        return Err("not_a_directory");
    }
    let mut files = Vec::new();
    let mut newest = Duration::MAX;
    let mut manifest = None;
    for entry in std::fs::read_dir(path).map_err(|_| "unreadable")? {
        let entry = entry.map_err(|_| "unreadable")?;
        if files.len() >= HOLD_FILE_LIMIT {
            return Err("unknown_content");
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let file_metadata = std::fs::symlink_metadata(entry.path()).map_err(|_| "unreadable")?;
        let is_item = name
            .strip_prefix("item-")
            .and_then(|rest| rest.strip_suffix(".json"))
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
        if !file_metadata.file_type().is_file() || !(is_item || name == "manifest.json") {
            return Err("unknown_content");
        }
        newest = newest.min(age_of(&file_metadata, now).unwrap_or_default());
        if name == "manifest.json" {
            manifest = Some(entry.path());
        }
        files.push(entry.path());
    }
    newest = newest.min(age_of(&metadata, now).unwrap_or_default());
    let manifest = manifest.ok_or("hold_incomplete")?;
    let text = std::fs::read_to_string(&manifest).map_err(|_| "unreadable")?;
    let document: serde_json::Value = serde_json::from_str(&text).map_err(|_| "hold_incomplete")?;
    if document.get("phase").and_then(serde_json::Value::as_str) != Some("complete")
        || document
            .get("schema_version")
            .and_then(serde_json::Value::as_u64)
            != Some(1)
    {
        return Err("hold_incomplete");
    }
    if let Some(repository) = document
        .get("repository")
        .and_then(serde_json::Value::as_str)
    {
        let same = Path::new(repository).canonicalize().ok() == main_root.canonicalize().ok();
        if !same {
            return Err("foreign_repository");
        }
    }
    if newest <= MAINTENANCE_HOLD_RETENTION {
        return Err("hold_recent");
    }
    Ok(files)
}
