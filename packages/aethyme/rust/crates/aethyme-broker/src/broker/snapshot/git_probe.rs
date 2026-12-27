//! Probing Git, and the temporary files of a snapshot.

use super::*;

impl TempFiles {
    fn new_path(&self, dir: &Path, stem: &str) -> PathBuf {
        let path = dir.join(format!(
            "{stem}-{}-{}.tmp",
            std::process::id(),
            NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed)
        ));
        self.0.borrow_mut().push(path.clone());
        path
    }
}

impl<'a> Ctx<'a> {
    /// Raw stdout when the command succeeds, `None` when it exits non-zero.
    pub(super) fn probe_bytes(&self, args: &[&str]) -> Result<Option<Vec<u8>>, SnapshotError> {
        let output = self.call(args, None, None, false, &[])?;
        Ok(output.status.success().then_some(output.stdout))
    }

    /// `Some(stdout)` when the command succeeds, `None` when it exits
    /// non-zero (the expected answer of `rev-parse --verify`).
    pub(super) fn probe(&self, args: &[&str]) -> Result<Option<String>, SnapshotError> {
        let output = self.call(args, None, None, false, &[])?;
        Ok(output
            .status
            .success()
            .then(|| String::from_utf8_lossy(&output.stdout).trim().to_string()))
    }

    pub(super) fn private_index(&self, stem: &str) -> PathBuf {
        self.temp.new_path(&self.index_dir, stem)
    }
}
