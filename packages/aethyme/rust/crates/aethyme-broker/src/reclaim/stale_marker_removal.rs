//! Removing a stale in-flight marker.

use super::*;

/// Remove the in-flight marker at `path` only if it still holds `judged`, the
/// bytes that were found stale.
///
/// Reading and then unlinking `path` races: between the two, the stale marker
/// can be replaced by a live plan's, and the unlink would remove that one. So
/// the marker is first renamed to `aside`, a name only this attempt uses; a
/// rename moves one directory entry atomically, so what lands at `aside` is
/// exactly what is no longer at `path`. Only then are its bytes compared. If
/// they are the stale bytes, `aside` is removed. If a live plan's marker was
/// moved instead, it is linked back into place, unless yet another marker has
/// appeared there meanwhile; either way no live plan's marker is ever
/// deleted while it is published, and the worst case -- a holder whose marker
/// lost its place -- costs only a duplicate measurement.
pub(super) fn remove_stale_marker(
    path: &Path,
    aside: &Path,
    judged: Option<&[u8]>,
) -> io::Result<()> {
    match std::fs::rename(path, aside) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    }
    let moved = std::fs::read(aside).ok();
    if moved.as_deref() != judged {
        match std::fs::hard_link(aside, path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            // Leave it aside: a bookkeeping-named file costs nothing, and
            // deleting it would delete a live plan's marker.
            Err(error) => return Err(error),
        }
    }
    match std::fs::remove_file(aside) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}
