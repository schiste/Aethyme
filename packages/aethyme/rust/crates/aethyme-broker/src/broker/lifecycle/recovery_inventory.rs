//! What a reserved fresh root already holds.

use super::*;

#[cfg(unix)]
pub(super) fn fresh_root_recovery_inventory(
    root: &Path,
    expected_marker: &WorktreeRootMarker,
) -> Result<FreshRootRecoveryInventory, String> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    if canonical_prefix(root)? != root {
        return Err("reserved root path is not its canonical unresolved name".into());
    }
    let root_metadata = match std::fs::symlink_metadata(root) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(FreshRootRecoveryInventory {
                state: FreshRootRecoveryPathState::Missing,
                root_identity: None,
                root_mode: None,
                entries: Vec::new(),
                marker_bytes_sha256: None,
                marker_identity: None,
                cargo: None,
            });
        }
        Err(error) => return Err(error.to_string()),
    };
    // SAFETY: geteuid has no pointer arguments or caller-side memory preconditions.
    let effective_uid = unsafe { libc::geteuid() };
    if root_metadata.file_type().is_symlink()
        || !root_metadata.is_dir()
        || root_metadata.uid() != effective_uid
    {
        return Err("reserved root is not a real directory owned by the current user".into());
    }
    let root_identity = bound_directory_identity(root)?;
    verify_private_worktree_root_permissions(root)?;
    let root_mode = root_metadata.permissions().mode() & 0o7777;
    let mut entries = Vec::new();
    for entry in std::fs::read_dir(root).map_err(|error| error.to_string())? {
        if entries.len() >= 4 {
            return Err("reserved root exceeds the recovery entry limit".into());
        }
        let entry = entry.map_err(|error| error.to_string())?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| "reserved root contains a non-UTF-8 entry".to_owned())?;
        if !matches!(
            name.as_str(),
            crate::broker::WORKTREE_ROOT_MARKER | ".cargo"
        ) {
            return Err(format!("unexpected reserved-root entry {name:?}"));
        }
        let kind = entry.file_type().map_err(|error| error.to_string())?;
        if kind.is_symlink()
            || (name == ".cargo" && !kind.is_dir())
            || (name != ".cargo" && !kind.is_file())
        {
            return Err(format!(
                "reserved-root entry {name:?} has an unexpected type"
            ));
        }
        entries.push(name);
    }
    entries.sort();
    let marker_path = root.join(crate::broker::WORKTREE_ROOT_MARKER);
    let (marker_bytes_sha256, marker_identity) = if entries
        .iter()
        .any(|name| name == crate::broker::WORKTREE_ROOT_MARKER)
    {
        let (bytes, identity) = recovery_path_file_bytes(&marker_path)?;
        let expected_bytes = fresh_root_recovery_marker_bytes(expected_marker)?;
        if bytes != expected_bytes {
            return Err(
                "reserved-root marker bytes differ from the exact fresh reservation".into(),
            );
        }
        (Some(hex_digest(&bytes)), Some(identity))
    } else {
        (None, None)
    };
    let cargo = if entries.iter().any(|name| name == ".cargo") {
        Some(fresh_root_recovery_cargo_inventory(&root.join(".cargo"))?)
    } else {
        None
    };
    if bound_directory_identity(root)? != root_identity {
        return Err("reserved root identity changed during inspection".into());
    }
    let state = if marker_bytes_sha256.is_some() {
        FreshRootRecoveryPathState::ExactMarker
    } else if entries.is_empty() {
        FreshRootRecoveryPathState::Empty
    } else {
        return Err("unmarked reserved root is not empty".into());
    };
    Ok(FreshRootRecoveryInventory {
        state,
        root_identity: Some(root_identity),
        root_mode: Some(root_mode),
        entries,
        marker_bytes_sha256,
        marker_identity,
        cargo,
    })
}

#[cfg(not(unix))]
pub(super) fn fresh_root_recovery_inventory(
    _root: &Path,
    _expected_marker: &WorktreeRootMarker,
) -> Result<FreshRootRecoveryInventory, String> {
    Err("fresh-root recovery requires Unix no-follow filesystem checks".into())
}

#[cfg(unix)]
pub(super) fn fresh_root_recovery_cargo_temporary_name(name: &str) -> bool {
    // tempfile 3.27.0 uses six random ASCII alphanumeric characters by default.
    name.strip_prefix(".config.toml-").is_some_and(|suffix| {
        suffix.len() == 6 && suffix.bytes().all(|byte| byte.is_ascii_alphanumeric())
    })
}

#[cfg(unix)]
pub(super) fn fresh_root_recovery_cargo_writer_temporary_name(name: &str) -> bool {
    let Some(suffix) = name
        .strip_prefix(".config.")
        .and_then(|name| name.strip_suffix(".tmp"))
    else {
        return false;
    };
    let mut parts = suffix.split('.');
    let pid = parts.next().unwrap_or_default();
    let timestamp = parts.next().unwrap_or_default();
    if parts.next().is_some()
        || pid.is_empty()
        || !pid.bytes().all(|byte| byte.is_ascii_digit())
        || timestamp.is_empty()
        || !timestamp.bytes().all(|byte| byte.is_ascii_digit())
    {
        return false;
    }
    let (Ok(pid_value), Ok(timestamp_value)) = (pid.parse::<u32>(), timestamp.parse::<u64>())
    else {
        return false;
    };
    pid_value > 0
        && timestamp_value > 0
        && pid == pid_value.to_string()
        && timestamp == timestamp_value.to_string()
}
