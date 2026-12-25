//! Volumes and the import method.

use super::*;

/// Whether `left` and `right` live on one volume (one `st_dev`), or `None`
/// when either cannot be inspected. A package manager can only clone or hard
/// link within one volume.
#[cfg(unix)]
pub(crate) fn same_volume(left: &Path, right: &Path) -> Option<bool> {
    use std::os::unix::fs::MetadataExt;
    let left = fs::metadata(left).ok()?;
    let right = fs::metadata(right).ok()?;
    Some(left.dev() == right.dev())
}

#[cfg(not(unix))]
pub(crate) fn same_volume(_left: &Path, _right: &Path) -> Option<bool> {
    None
}

/// Probe, inside `store_root`, the cheapest import the volume supports:
/// clone, then hard link, then copy. A store on another volume than the
/// checkout can only be copied from, whatever the volume supports. The probe
/// writes and removes three small files in the store.
pub(crate) fn probe_import_method(
    store_root: &Path,
    same_volume: Option<bool>,
) -> PackageImportMethod {
    if same_volume == Some(false) {
        return PackageImportMethod::Copy;
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0);
    let stem = format!(".aethyme-import-probe-{}-{nanos}", std::process::id());
    let source = store_root.join(&stem);
    let cloned = store_root.join(format!("{stem}.clone"));
    let linked = store_root.join(format!("{stem}.link"));
    if fs::write(&source, b"aethyme import probe\n").is_err() {
        return PackageImportMethod::Copy;
    }
    let method = if clone_file(&source, &cloned).is_ok() {
        PackageImportMethod::Clone
    } else if fs::hard_link(&source, &linked).is_ok() {
        PackageImportMethod::Hardlink
    } else {
        PackageImportMethod::Copy
    };
    for path in [&cloned, &linked, &source] {
        remove_probe_file(path);
    }
    method
}

/// Remove one probe file. A file that was never created is fine; any other
/// failure leaves a few bytes behind and is reported, never fatal.
pub(super) fn remove_probe_file(path: &Path) {
    if let Err(error) = fs::remove_file(path)
        && error.kind() != io::ErrorKind::NotFound
    {
        eprintln!(
            "warning: aethyme could not remove import probe {}: {error}",
            path.display()
        );
    }
}
