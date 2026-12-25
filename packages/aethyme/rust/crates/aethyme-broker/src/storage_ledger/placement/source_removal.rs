//! Removing a moved source and its markers.

use super::*;

pub(super) fn remove_source_markers(source: &Path) -> io::Result<()> {
    for marker in [
        super::super::keep_marker(source),
        super::super::dismiss_marker(source),
    ] {
        match fs::remove_file(&marker) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

/// Remove the host copy once the archive is in place: renamed aside in
/// host state (atomically: readers never see it half gone), then deleted.
pub(super) fn remove_source(host_state: &Path, id: &str, beat: &mut dyn FnMut()) -> io::Result<()> {
    let candidate = Candidate {
        class: Class::RecoveryArchives,
        root_kind: RootKind::HostState,
        root: host_state.to_path_buf(),
        relative: format!("{RECOVERY_ARCHIVE_DIRECTORY}/{id}"),
        bytes: 0,
        newest_ms: 0,
        reason: Reason::Expired,
        expires_ms: None,
        allow_unlanded: false,
    };
    // An interrupted deletion is left aside for the worker's sweep.
    evict::remove(&candidate, beat, None).map(drop)
}
