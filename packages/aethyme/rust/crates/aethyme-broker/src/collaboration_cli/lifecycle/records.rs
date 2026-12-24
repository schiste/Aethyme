//! Reading specifications and recorded authority.

use super::*;

pub(in super::super) fn existing_owner(
    store: &mut CollaborationStore,
    name: &str,
    issuer: &str,
) -> Result<target::ControllerOwner, Failure> {
    let actual: Option<String> = store
        .read_connection()
        .query_row(
            "SELECT issuer FROM local_targets WHERE target=?1",
            [name],
            |r| r.get(0),
        )
        .optional()
        .map_err(sqlite)?;
    if actual.as_deref() != Some(issuer) {
        return Err(Failure::refused(
            if actual.is_none() {
                "target_missing"
            } else {
                "issuer_mismatch"
            },
            "existing target and issuer must match before controller acquisition",
            "inspect the appointed target and use its issuer label",
        ));
    }
    target::acquire_controller(store, name, issuer).map_err(target_error)
}

pub(super) fn parse_record(value: &str) -> Result<RecordId, Failure> {
    RecordId::parse(value).map_err(|e| Failure::usage(e.to_string()))
}

pub(in super::super) fn version(flags: &Flags<'_>) -> Result<i64, Failure> {
    let n = flags
        .one("--version")?
        .parse::<i64>()
        .map_err(|_| Failure::usage("--version must be a nonnegative integer"))?;
    if n < 0 {
        return Err(Failure::usage("--version must be a nonnegative integer"));
    }
    Ok(n)
}

pub(super) fn read_spec(path: &str) -> Result<target::TargetSpec, Failure> {
    if !std::fs::symlink_metadata(path)
        .map_err(io)?
        .file_type()
        .is_file()
    {
        return Err(Failure::usage(
            "target specification must be a regular file",
        ));
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path).map_err(io)?;
    if !file.metadata().map_err(io)?.is_file() {
        return Err(Failure::usage(
            "target specification must be a regular file",
        ));
    }
    let mut bytes = Vec::new();
    file.take(MAX_SPEC + 1)
        .read_to_end(&mut bytes)
        .map_err(io)?;
    if bytes.len() as u64 > MAX_SPEC {
        return Err(Failure::refused(
            "file_too_large",
            "target specification exceeds 256 KiB",
            "supply a bounded target specification",
        ));
    }
    serde_json::from_slice(&bytes)
        .map_err(|e| Failure::usage(format!("invalid strict target specification: {e}")))
}
