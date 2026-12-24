//! Where a session's monitoring marker lives.

use super::*;

pub(super) fn monitoring_dir(main_root: &Path) -> PathBuf {
    main_root.join(".aethyme/run/pr-monitoring")
}

pub(super) fn marker(main_root: &Path, session_id: i64) -> PathBuf {
    monitoring_dir(main_root).join(session_id.to_string())
}
