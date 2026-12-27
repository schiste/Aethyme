//! Where a holder record lives and which process wrote it.

use super::*;

/// Where the holder record of `db_path` lives, `None` for in-memory databases.
pub(crate) fn holder_path(db_path: &Path) -> Option<PathBuf> {
    let name = db_path.file_name()?.to_str()?;
    if name.is_empty() || name == ":memory:" {
        return None;
    }
    Some(db_path.with_file_name(format!("{name}{HOLDER_SUFFIX}")))
}

/// This process's start token, read once.
pub(super) fn own_start() -> Option<u64> {
    static START: OnceLock<Option<u64>> = OnceLock::new();
    *START.get_or_init(|| {
        i32::try_from(std::process::id())
            .ok()
            .and_then(crate::gates::process_start_time)
    })
}
