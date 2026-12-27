//! Finding one archive and marking it dismissed or kept.

use super::*;

/// The directory of archive `id` (`<pool>/<archive>`, optionally prefixed
/// with `recovery-archives/`), checked to be a plain path inside the host
/// state's archive root or, for an archive placed or moved there, an
/// adopted storage root's (`storage.toml` `[placement]`).
pub fn archive_path(host_state: &Path, id: &str) -> Result<std::path::PathBuf, String> {
    let mut bases = vec![host_state.to_path_buf()];
    bases.extend(
        super::super::placement::archive_storage_roots(host_state)
            .into_iter()
            .map(|(root, _)| root),
    );
    let mut first_error = None;
    for base in &bases {
        match archive_path_in(base, id) {
            Ok(path) => return Ok(path),
            Err(error) => {
                first_error.get_or_insert(error);
            }
        }
    }
    Err(first_error.unwrap_or_else(|| format!("no archive {id}")))
}

/// [`archive_path`] in one base directory (host state or a storage root).
fn archive_path_in(host_state: &Path, id: &str) -> Result<std::path::PathBuf, String> {
    let id = id.strip_prefix("recovery-archives/").unwrap_or(id);
    let parts: Vec<&str> = id.split('/').collect();
    let plain = |part: &str| {
        !part.is_empty()
            && part != "."
            && part != ".."
            && !part.ends_with(super::super::KEEP_SUFFIX)
            && !part.ends_with(super::super::DISMISS_SUFFIX)
    };
    if parts.len() != 2 || !parts.iter().all(|part| plain(part)) {
        return Err(format!("{id:?} is not an archive id (<pool>/<archive>)"));
    }
    let root = host_state.join("recovery-archives");
    if !super::super::evict::link_free(&root, id) {
        return Err(format!("no archive {id} (or a link on its path)"));
    }
    let path = root.join(id);
    if !path.join("manifest.json").is_file() {
        return Err(format!("{id} has no manifest; not a recovery archive"));
    }
    Ok(path)
}

/// Write an archive's dismissal marker: its owner lets it expire at its
/// retention age although it holds unlanded work.
pub fn dismiss_archive(host_state: &Path, id: &str) -> Result<std::path::PathBuf, String> {
    let path = archive_path(host_state, id)?;
    let marker = super::super::dismiss_marker(&path);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW).mode(0o644);
    }
    match options.open(&marker) {
        Ok(mut file) => std::io::Write::write_all(
            &mut file,
            b"Dismissed by `aethyme storage keep-archive --dismiss`: may expire by age.\n",
        )
        .map_err(|error| error.to_string())?,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.to_string()),
    }
    crate::phase_telemetry::add("storage_archive_dismissed", std::time::Duration::ZERO);
    Ok(path)
}

/// Write (or with `keep = false`, remove) an archive's keep marker.
pub fn keep_archive(host_state: &Path, id: &str, keep: bool) -> Result<std::path::PathBuf, String> {
    let path = archive_path(host_state, id)?;
    let marker = super::super::keep_marker(&path);
    let existing = std::fs::symlink_metadata(&marker).ok();
    if existing
        .as_ref()
        .is_some_and(|metadata| !metadata.file_type().is_file())
    {
        return Err(format!(
            "{} exists and is not a plain file (a link?); remove it first",
            marker.display()
        ));
    }
    if keep {
        if existing.is_some() {
            // Already kept.
            return Ok(path);
        }
        // Created new, never through a link.
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOFOLLOW).mode(0o644);
        }
        let mut file = match options.open(&marker) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                return Ok(path);
            }
            Err(error) => return Err(error.to_string()),
        };
        std::io::Write::write_all(
            &mut file,
            b"Kept by `aethyme storage keep-archive`: never expired by age.\n",
        )
        .map_err(|error| error.to_string())?;
    } else if existing.is_some() {
        std::fs::remove_file(&marker).map_err(|error| error.to_string())?;
    }
    Ok(path)
}
