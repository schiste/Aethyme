//! Looking one archived transcript up.

use super::*;

impl Index {
    /// Archived transcripts matching an agent session id or either path.
    pub fn find_archives(&self, key: &str) -> Result<Vec<ArchiveRow>, String> {
        self.archive_rows(
            "WHERE agent_session_id = lower(?1) OR original_path = ?1 OR archive_path = ?1",
            key,
        )
    }

    /// The archive row for one original path.
    pub fn archive_for(&self, original_path: &Path) -> Result<Option<ArchiveRow>, String> {
        let key = text(original_path);
        Ok(self
            .archive_rows("WHERE original_path = ?1", &key)?
            .into_iter()
            .next())
    }
}
