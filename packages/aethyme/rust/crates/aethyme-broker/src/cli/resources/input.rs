//! Reading resource requests and writing grants.

use super::*;

pub(in super::super) fn read_resource_json<T: serde::de::DeserializeOwned>(
    path: &std::path::Path,
) -> Result<T, UsageError> {
    read_resource_json_with_hook(path, || {})
}

pub(super) fn read_resource_json_with_hook<T: serde::de::DeserializeOwned>(
    path: &std::path::Path,
    after_open: impl FnOnce(),
) -> Result<T, UsageError> {
    use std::io::Read as _;

    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        // Inspect the reparse point itself rather than following it.
        options.custom_flags(0x0020_0000); // FILE_FLAG_OPEN_REPARSE_POINT
    }
    #[cfg(not(any(unix, windows)))]
    return Err(UsageError::Message(
        "resource input verification is unsupported on this platform".into(),
    ));

    let file = options.open(path).map_err(|error| {
        UsageError::Message(format!(
            "cannot open resource input {}: {error}",
            path.display()
        ))
    })?;
    let before = file.metadata().map_err(|error| {
        UsageError::Message(format!("cannot inspect {}: {error}", path.display()))
    })?;
    #[cfg(windows)]
    let reparse_point = {
        use std::os::windows::fs::MetadataExt as _;
        before.file_attributes() & 0x400 != 0 // FILE_ATTRIBUTE_REPARSE_POINT
    };
    #[cfg(not(windows))]
    let reparse_point = false;
    if !before.is_file() || reparse_point {
        return Err(UsageError::Message(format!(
            "resource input must be a regular, non-symlink file: {}",
            path.display()
        )));
    }
    if before.len() > HOST_RESOURCE_INPUT_MAX_BYTES {
        return Err(UsageError::Message(format!(
            "resource input exceeds {HOST_RESOURCE_INPUT_MAX_BYTES} bytes"
        )));
    }
    after_open();
    let mut bytes = Vec::new();
    (&file)
        .take(HOST_RESOURCE_INPUT_MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| UsageError::Message(format!("cannot read {}: {error}", path.display())))?;
    if bytes.len() as u64 > HOST_RESOURCE_INPUT_MAX_BYTES {
        return Err(UsageError::Message(format!(
            "resource input exceeds {HOST_RESOURCE_INPUT_MAX_BYTES} bytes"
        )));
    }
    let after = file.metadata().map_err(|error| {
        UsageError::Message(format!("cannot recheck {}: {error}", path.display()))
    })?;
    let stable = before.len() == after.len()
        && bytes.len() as u64 == before.len()
        && before
            .modified()
            .ok()
            .zip(after.modified().ok())
            .is_some_and(|(before, after)| before == after);
    #[cfg(unix)]
    let stable = {
        use std::os::unix::fs::MetadataExt as _;
        stable && before.ctime() == after.ctime() && before.ctime_nsec() == after.ctime_nsec()
    };
    if !stable {
        return Err(UsageError::Message(format!(
            "resource input changed while reading {}",
            path.display()
        )));
    }
    serde_json::from_slice(&bytes).map_err(|error| {
        UsageError::Message(format!("invalid JSON in {}: {error}", path.display()))
    })
}

pub(in super::super) fn parse_resource_duration(
    value: &str,
) -> Result<std::time::Duration, UsageError> {
    let (digits, multiplier) = if let Some(value) = value.strip_suffix("ms") {
        (value, 1_u64)
    } else if let Some(value) = value.strip_suffix('s') {
        (value, 1_000)
    } else if let Some(value) = value.strip_suffix('m') {
        (value, 60_000)
    } else if let Some(value) = value.strip_suffix('h') {
        (value, 3_600_000)
    } else {
        return Err(UsageError::Message(
            "duration must use ms, s, m, or h (for example 30m)".into(),
        ));
    };
    let amount = digits.parse::<u64>().map_err(|_| {
        UsageError::Message("duration must be a non-negative integer plus ms, s, m, or h".into())
    })?;
    let millis = amount
        .checked_mul(multiplier)
        .ok_or_else(|| UsageError::Message("duration is too large".into()))?;
    Ok(std::time::Duration::from_millis(millis))
}

pub(in super::super) fn write_private_grant(
    path: &std::path::Path,
    grant: &crate::HostResourceGrant,
) -> Result<(), UsageError> {
    use std::io::Write as _;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt as _;

    if path.exists() {
        return Err(UsageError::Message(format!(
            "refusing to overwrite existing grant file {}",
            path.display()
        )));
    }
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(std::path::Path::new("."));
    if !parent.is_dir() {
        return Err(UsageError::Message(format!(
            "grant parent directory does not exist: {}",
            parent.display()
        )));
    }
    let mut temporary = tempfile::NamedTempFile::new_in(parent).map_err(|error| {
        UsageError::Message(format!(
            "cannot create private grant beside {}: {error}",
            path.display()
        ))
    })?;
    #[cfg(unix)]
    temporary
        .as_file()
        .set_permissions(std::fs::Permissions::from_mode(0o600))
        .map_err(|error| UsageError::Message(format!("cannot protect grant file: {error}")))?;
    serde_json::to_writer_pretty(&mut temporary, grant)?;
    temporary
        .write_all(b"\n")
        .map_err(|error| UsageError::Message(format!("cannot finish private grant: {error}")))?;
    temporary
        .as_file()
        .sync_all()
        .map_err(|error| UsageError::Message(format!("cannot sync private grant: {error}")))?;
    temporary.persist_noclobber(path).map_err(|error| {
        UsageError::Message(format!(
            "cannot publish private grant {}: {}",
            path.display(),
            error.error
        ))
    })?;
    Ok(())
}
