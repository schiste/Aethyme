//! Reading markers and whether their checkout is still present.

use super::*;

/// Read a key's markers. `Blocked` for any entry that is not a readable
/// marker file named for its own nonce; unreadable markers are counted.
pub(super) fn read_markers(marker_dir: &Path, key: &str) -> io::Result<MarkerInventory> {
    let metadata = match fs::symlink_metadata(marker_dir) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(MarkerInventory::Missing);
        }
        Err(error) => return Err(error),
    };
    if !metadata.file_type().is_dir() {
        return Ok(MarkerInventory::Blocked);
    }
    let mut reads = Vec::new();
    let mut unreadable = 0_usize;
    for (count, entry) in fs::read_dir(marker_dir)?.enumerate() {
        if count >= MAX_MARKERS_PER_CHECKOUT {
            return Ok(MarkerInventory::Blocked);
        }
        let entry = entry?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            return Ok(MarkerInventory::Blocked);
        };
        let Some(nonce) = name.strip_suffix(".json") else {
            return Ok(MarkerInventory::Blocked);
        };
        let path = entry.path();
        match read_marker_file(&path) {
            Ok(marker)
                if marker.nonce == nonce
                    && marker.checkout_key == key
                    && checkout_key(Path::new(&marker.checkout_root))? == key =>
            {
                reads.push(MarkerRead { path, marker });
            }
            _ => unreadable += 1,
        }
    }
    reads.sort_by(|left, right| left.path.cmp(&right.path));
    if unreadable > 0 && reads.is_empty() {
        return Ok(MarkerInventory::Blocked);
    }
    Ok(MarkerInventory::Read(reads, unreadable))
}

/// Examine a checkout path. A path that does not exist is Gone only when its
/// parent directory exists and its volume is proven present: an unmounted
/// volume leaves no path either, and must not read as a removed checkout.
pub(super) fn checkout_presence(path: &Path, evidence: &VolumeEvidence) -> CheckoutPresence {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            // `proves` needs the parent to exist as a directory.
            if path.parent().is_some_and(|parent| evidence.proves(parent)) {
                CheckoutPresence::Gone
            } else {
                CheckoutPresence::VolumeAbsent
            }
        }
        Err(_) => CheckoutPresence::Unknown,
        Ok(_) => match directory_identity(path) {
            Ok(identity) => CheckoutPresence::Exists(identity),
            Err(_) => CheckoutPresence::Unknown,
        },
    }
}

pub(super) fn path_is_absent(path: &Path, evidence: &VolumeEvidence) -> bool {
    matches!(checkout_presence(path, evidence), CheckoutPresence::Gone)
}
