//! Writing an export to a path.

use super::*;

/// Export a validated bundle to an exclusive 0600 file while holding fresh
/// native authority and both archive/response read barriers. An intent is
/// durable before file creation; a crash leaves an inspectable intent record.
pub fn export_to_path(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    scope: &Scope,
    selection: &Selection,
    output: &Path,
) -> Result<(u64, ObjectDigest), RestoreError> {
    let _epoch = target::authorize(store, owner)?;
    let _archive = gc::archive_use(store)?;
    let _response = crate::collaboration_sensitive::response_use(store)?;
    let bytes = export_inner(store, scope, selection)?;
    let path = canonical_output_path(output)?;
    if std::fs::symlink_metadata(&path).is_ok() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "export destination already exists",
        )
        .into());
    }
    let path_text = path
        .to_str()
        .ok_or_else(|| invalid("export destination is not valid UTF-8"))?;
    let bundle_digest = ObjectDigest::of(&bytes);
    let digest = format!("sha256:{}", bundle_digest.hex());
    let byte_count = u64::try_from(bytes.len()).map_err(|_| invalid("export byte count"))?;
    store.connection().execute(
        "INSERT INTO local_sensitive_exports(path,kind,sha256,bytes,state,created_ms)
         VALUES (?1,'export',?2,?3,'intent',?4)",
        rusqlite::params![path_text, digest, byte_count, crate::clock::epoch_ms()],
    )?;
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = options.open(&path)?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    let parent = path.parent().ok_or_else(|| invalid("export parent"))?;
    crate::collaboration_state::sync_directory(parent)?;
    store.connection().execute(
        "UPDATE local_sensitive_exports SET state='present' WHERE path=?1 AND state='intent'",
        [path_text],
    )?;
    Ok((byte_count, bundle_digest))
}

fn canonical_output_path(output: &Path) -> Result<PathBuf, RestoreError> {
    let file_name = output
        .file_name()
        .ok_or_else(|| invalid("export destination filename"))?;
    if file_name == "." || file_name == ".." {
        return Err(invalid("export destination filename"));
    }
    let raw_parent = output.parent().unwrap_or_else(|| Path::new("."));
    let parent = if raw_parent.as_os_str().is_empty() {
        Path::new(".").canonicalize()?
    } else {
        raw_parent.canonicalize()?
    };
    if !parent.is_dir() {
        return Err(invalid("export destination parent"));
    }
    Ok(parent.join(file_name))
}
