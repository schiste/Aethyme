//! Reading an override safely to prove what was generated.

use super::*;

mod report;

pub use report::override_freshness;
pub use report::recommendation_summary;

// ── freshness & recommendation ──────────────────────────────────────────────

pub(in crate::onboarding) const MAX_OVERRIDE_PROOF_BYTES: u64 = 4 * 1024 * 1024;

pub(in crate::onboarding) fn mtime_from_metadata(metadata: &std::fs::Metadata) -> Option<f64> {
    let modified = metadata.modified().ok()?;
    let duration = modified.duration_since(std::time::UNIX_EPOCH).ok()?;
    // CPython computes st_mtime as sec + nsec * 1e-9 in double math.
    Some(duration.as_secs() as f64 + duration.subsec_nanos() as f64 * 1e-9)
}

fn same_file_snapshot(left: &std::fs::Metadata, right: &std::fs::Metadata) -> bool {
    if !left.is_file() || !right.is_file() || left.len() != right.len() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        left.dev() == right.dev()
            && left.ino() == right.ino()
            && left.mtime() == right.mtime()
            && left.mtime_nsec() == right.mtime_nsec()
            && left.ctime() == right.ctime()
            && left.ctime_nsec() == right.ctime_nsec()
    }
    #[cfg(not(unix))]
    {
        left.modified().ok() == right.modified().ok()
    }
}

pub(in crate::onboarding) fn open_regular_file_nofollow(
    repo_path: &Path,
    path: &Path,
    max_bytes: u64,
) -> Result<(std::fs::File, std::fs::Metadata), String> {
    crate::artifact::ensure_no_symlink_in_path(repo_path, path)?;
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options
        .open(path)
        .map_err(|error| format!("{}: {error}", path.display()))?;
    let metadata = file
        .metadata()
        .map_err(|error| format!("{}: {error}", path.display()))?;
    if !metadata.is_file() || metadata.len() > max_bytes {
        return Err(format!(
            "{}: expected a regular file no larger than {max_bytes} bytes",
            path.display()
        ));
    }
    crate::artifact::ensure_no_symlink_in_path(repo_path, path)?;
    let named_metadata =
        std::fs::symlink_metadata(path).map_err(|error| format!("{}: {error}", path.display()))?;
    if !same_file_snapshot(&metadata, &named_metadata) {
        return Err(format!("{}: file changed while opening", path.display()));
    }
    Ok((file, metadata))
}

pub(in crate::onboarding) fn read_regular_file_nofollow(
    repo_path: &Path,
    path: &Path,
    max_bytes: u64,
) -> Result<(Vec<u8>, Option<f64>), String> {
    let (file, before) = open_regular_file_nofollow(repo_path, path, max_bytes)?;
    let mut bytes = Vec::new();
    (&file)
        .take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|error| format!("{}: {error}", path.display()))?;
    if bytes.len() as u64 > max_bytes {
        return Err(format!(
            "{}: file grew beyond its read bound",
            path.display()
        ));
    }
    let after = file
        .metadata()
        .map_err(|error| format!("{}: {error}", path.display()))?;
    if !same_file_snapshot(&before, &after) {
        return Err(format!("{}: file changed while reading", path.display()));
    }
    crate::artifact::ensure_no_symlink_in_path(repo_path, path)?;
    let named_after =
        std::fs::symlink_metadata(path).map_err(|error| format!("{}: {error}", path.display()))?;
    if !same_file_snapshot(&before, &named_after) {
        return Err(format!("{}: file changed while reading", path.display()));
    }
    Ok((bytes, mtime_from_metadata(&before)))
}
