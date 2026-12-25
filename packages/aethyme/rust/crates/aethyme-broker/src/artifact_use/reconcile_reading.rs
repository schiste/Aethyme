//! Reading the marker files a reconciliation judges.

use super::*;

pub(super) fn read_reconcile_marker_inventory(
    locations: &ArtifactUseLocations,
) -> io::Result<(DirectoryIdentity, Vec<ReconcileMarkerRecord>)> {
    let directory_metadata = fs::symlink_metadata(&locations.marker_dir)?;
    if !directory_metadata.file_type().is_dir()
        || locations.marker_dir.canonicalize()? != locations.marker_dir
    {
        return Err(invalid_marker(
            "artifact-use marker directory is not a real directory",
        ));
    }
    let directory_identity = metadata_identity(&directory_metadata)?;
    let mut names = Vec::new();
    for entry in fs::read_dir(&locations.marker_dir)? {
        let entry = entry?;
        if names.len() >= MAX_MARKERS_PER_CHECKOUT {
            return Err(invalid_marker(
                "artifact-use marker inventory exceeded its cap; retain the checkout",
            ));
        }
        let name = entry.file_name().into_string().map_err(|_| {
            invalid_marker("artifact-use marker inventory contains a non-UTF-8 name")
        })?;
        if !name.ends_with(".json") {
            return Err(invalid_marker(format!(
                "unexpected artifact-use marker entry {name:?}"
            )));
        }
        names.push(name);
    }
    names.sort_unstable();
    let mut records = Vec::with_capacity(names.len());
    for name in names {
        records.push(read_reconcile_marker_file(&locations.marker_dir, &name)?);
    }
    let after = fs::symlink_metadata(&locations.marker_dir)?;
    if metadata_identity(&after)? != directory_identity {
        return Err(invalid_marker(
            "artifact-use marker directory changed while it was inventoried",
        ));
    }
    Ok((directory_identity, records))
}

fn read_reconcile_marker_file(
    marker_dir: &Path,
    filename: &str,
) -> io::Result<ReconcileMarkerRecord> {
    read_reconcile_marker_file_with_handle(marker_dir, filename).map(|(record, _file)| record)
}

pub(super) fn read_reconcile_marker_file_with_handle(
    marker_dir: &Path,
    filename: &str,
) -> io::Result<(ReconcileMarkerRecord, File)> {
    let nonce = filename
        .strip_suffix(".json")
        .ok_or_else(|| invalid_marker("artifact-use marker has an invalid filename"))?;
    if nonce.is_empty() || nonce.contains('/') || nonce.contains('\\') {
        return Err(invalid_marker(
            "artifact-use marker has an invalid nonce filename",
        ));
    }
    let path = marker_dir.join(filename);
    let mut file = open_existing_nofollow(&path)?;
    super::super::verify_named_lock_file(&path, &file)?;
    let before = file.metadata()?;
    if !before.is_file() || before.len() > MAX_MARKER_BYTES {
        return Err(invalid_marker(
            "artifact-use marker is not a bounded regular file",
        ));
    }
    let before_identity = metadata_identity(&before)?;
    let mut bytes = Vec::with_capacity(before.len() as usize);
    (&mut file)
        .take(MAX_MARKER_BYTES + 1)
        .read_to_end(&mut bytes)?;
    let after = file.metadata()?;
    super::super::verify_named_lock_file(&path, &file)?;
    if before.len() != after.len()
        || bytes.len() as u64 != after.len()
        || metadata_identity(&after)? != before_identity
    {
        return Err(invalid_marker(
            "artifact-use marker changed while it was read",
        ));
    }
    let marker = serde_json::from_slice(&bytes)
        .map_err(|error| invalid_marker(format!("malformed artifact-use marker: {error}")))?;
    Ok((
        ReconcileMarkerRecord {
            filename: filename.to_owned(),
            marker,
            bytes_sha256: format!("{:x}", Sha256::digest(&bytes)),
            bytes,
            file_identity: before_identity,
        },
        file,
    ))
}
