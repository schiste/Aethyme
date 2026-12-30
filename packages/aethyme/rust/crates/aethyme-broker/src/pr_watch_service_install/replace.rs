//! Replacing the files of an installed service with those of another plan.

use super::*;

/// The files a plan installs, in publication order: the unit is last.
pub(super) fn plan_files(plan: &Plan) -> io::Result<Vec<(PathBuf, Vec<u8>)>> {
    let mut files: Vec<_> = script_contents()
        .into_iter()
        .map(|(name, content)| (plan.directory.join(name), content.as_bytes().to_vec()))
        .collect();
    let encoded = serde_json::to_vec(plan).map_err(io::Error::other)?;
    files.push((plan.directory.join("plan.json"), encoded));
    files.push((plan.unit_path.clone(), plan.unit.clone().into_bytes()));
    Ok(files)
}

/// Put `files` in place, each by an atomic rename. When one fails, the bytes
/// that were installed before go back, so the old service stays usable.
pub(super) fn replace_files(
    files: &[(PathBuf, Vec<u8>)],
    scratch: &Path,
    uid: u32,
) -> io::Result<()> {
    let mut previous = Vec::new();
    for (path, _) in files {
        if let Some((bytes, _)) = existing(path, uid)? {
            previous.push((path.clone(), bytes));
        }
    }
    let Err(error) = write_all(files, scratch) else {
        return Ok(());
    };
    match write_all(&previous, scratch) {
        Ok(()) => Err(error),
        Err(restore) => Err(io::Error::other(format!(
            "replacing the service files failed ({error}) and restoring them failed ({restore})"
        ))),
    }
}

/// `scratch` is the private service directory, on the same volume as the unit.
fn write_all(files: &[(PathBuf, Vec<u8>)], scratch: &Path) -> io::Result<()> {
    for (path, bytes) in files {
        if bytes.len() as u64 > MAX_FILE_BYTES {
            return Err(invalid("service content exceeds the file budget"));
        }
        let mut pending = tempfile::NamedTempFile::new_in(scratch)?;
        pending.write_all(bytes)?;
        pending.as_file().sync_all()?;
        pending.persist(path).map_err(|error| error.error)?;
        if let Some(parent) = path.parent() {
            File::open(parent)?.sync_all()?;
        }
    }
    Ok(())
}
