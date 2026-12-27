//! Bound the database file size.

use super::*;

pub(super) fn ensure_file_size(path: &Path) -> Result<(), BrokerError> {
    let metadata = fs::symlink_metadata(path).map_err(|source| io_error(path, source))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(refusal("fresh database stage is no longer a regular file"));
    }
    if metadata.len() > FRESH_DATABASE_MAX_BYTES {
        return Err(refusal(format!(
            "fresh database exceeds the {} byte image cap",
            FRESH_DATABASE_MAX_BYTES
        )));
    }
    Ok(())
}

pub(super) fn ensure_page_bound(connection: &Connection) -> Result<(), BrokerError> {
    let page_size: i64 = connection.query_row("PRAGMA page_size", [], |row| row.get(0))?;
    let page_count: i64 = connection.query_row("PRAGMA page_count", [], |row| row.get(0))?;
    if page_size <= 0 || page_count < 0 {
        return Err(refusal("fresh database has invalid SQLite page accounting"));
    }
    let bytes = (page_size as u64)
        .checked_mul(page_count as u64)
        .ok_or_else(|| refusal("fresh database page accounting overflowed"))?;
    if bytes > FRESH_DATABASE_MAX_BYTES {
        return Err(refusal("fresh database exceeds its SQLite page cap"));
    }
    Ok(())
}
