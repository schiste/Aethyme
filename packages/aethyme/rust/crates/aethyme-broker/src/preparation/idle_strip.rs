//! The notice that idle outputs were stripped.

use super::*;

/// The first line of the notice the idle strip leaves in a checkout.
pub(crate) const IDLE_STRIP_NOTICE_HEADER: &str = "<!-- aethyme: idle-strip notice -->";

/// The one command that prepares `session_id` again.
pub(crate) fn prepare_command(session_id: i64) -> String {
    format!("aethyme broker submit prepare --session {session_id}")
}

/// Whether `path` is the idle strip's notice (its first line).
pub(crate) fn is_idle_strip_notice(path: &Path) -> bool {
    fs::read_to_string(path).is_ok_and(|text| text.starts_with(IDLE_STRIP_NOTICE_HEADER))
}

/// Remove the idle strip's notice from `worktree` (never another notice).
pub(super) fn clear_idle_strip_notice(worktree: &Path) {
    let notice = worktree.join(crate::merge::ACTION_REQUIRED_RELPATH);
    if is_idle_strip_notice(&notice) {
        crate::warn_unrecorded(
            "clear a satisfied idle strip notice",
            fs::remove_file(&notice),
        );
    }
}

/// Record that the idle strip removed `relatives` from `session_id`'s
/// checkout: its preparation reads stale until it is prepared again.
pub(crate) fn mark_stripped(
    main_root: &Path,
    session_id: i64,
    relatives: &[String],
) -> std::io::Result<()> {
    let path = stripped_marker_path(main_root, session_id);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(&path, relatives.join("\n"))
}
