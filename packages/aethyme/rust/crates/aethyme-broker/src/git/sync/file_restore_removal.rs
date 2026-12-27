//! Overwriting working files from the index.

use super::*;

impl GitRepo {
    /// Rewrite the working files at `paths` from their index entries, and
    /// nothing else. Only for files the caller has proven replaceable; no
    /// repository hook runs.
    pub(crate) fn restore_working_files_from_index(
        &self,
        paths: &[String],
    ) -> Result<(), GitError> {
        if paths.is_empty() {
            return Ok(());
        }
        let hooks_off = format!("core.hooksPath={NO_HOOKS_PATH}");
        let mut input = Vec::new();
        for path in paths {
            input.extend_from_slice(path.as_bytes());
            input.push(0);
        }
        run_git_bytes_with_stdin(
            &self.root,
            &[
                "-c",
                &hooks_off,
                "checkout-index",
                "--force",
                "--quiet",
                "--stdin",
                "-z",
            ],
            &input,
        )?;
        Ok(())
    }
}
