//! Whether outputs were stripped since preparation.

use super::*;

/// When the session's last completed, current preparation ran (epoch ms:
/// start, completion). `None` when there is no such record. A file a step
/// writes only while it creates something (a Python environment's
/// `pyvenv.cfg`) dated inside this window was created by that preparation.
pub(crate) fn completed_preparation_window(
    main_root: &Path,
    session_id: i64,
) -> Option<(i64, i64)> {
    let record = read_record(&record_path(main_root, session_id)).ok()??;
    // A start of zero or less (an unreadable clock) proves nothing.
    (record.state == PreparationState::Current && record.started_at > 0)
        .then(|| record.completed_at.map(|done| (record.started_at, done)))
        .flatten()
}

/// Whether the idle strip removed directories after the session's last
/// preparation record was written (a later preparation rewrites the record
/// and so reads current again).
pub(crate) fn stripped_since_prepared(main_root: &Path, session_id: i64) -> bool {
    let modified = |path: PathBuf| fs::metadata(path).and_then(|metadata| metadata.modified());
    match (
        modified(stripped_marker_path(main_root, session_id)),
        modified(record_path(main_root, session_id)),
    ) {
        (Ok(stripped), Ok(prepared)) => stripped >= prepared,
        (Ok(_), Err(_)) => true,
        _ => false,
    }
}
