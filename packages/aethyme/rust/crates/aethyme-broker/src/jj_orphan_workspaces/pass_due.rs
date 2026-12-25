//! Asking for the next pass.

use super::*;

/// The marker a failed forget leaves so the next worker run passes at once
/// instead of waiting out the lane's interval.
pub(crate) fn due_marker(main_root: &Path) -> PathBuf {
    main_root.join(".aethyme/run/jj-orphan-workspaces.due")
}

/// Make the lane due on the next worker run (a removal's forget failed).
pub(crate) fn request_pass_soon(main_root: &Path) {
    let marker = due_marker(main_root);
    if let Some(parent) = marker.parent() {
        crate::warn_unrecorded(
            "create the JJ orphan workspace marker directory",
            std::fs::create_dir_all(parent),
        );
    }
    crate::warn_unrecorded(
        "ask the JJ orphan workspace rule to run soon",
        std::fs::write(&marker, b""),
    );
}
