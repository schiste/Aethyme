//! Bounded reads of configuration blobs.

use super::*;

impl GitRepo {
    pub(super) fn config_blob_checked(&self, object: &str, path: &str) -> Result<String, GitError> {
        const LIMIT: usize = 4 * 1024 * 1024;
        let program = ProgramRead { root: &self.root };
        let bytes = crate::git_read::answer(
            &self.root,
            ReadKind::BlobBytes,
            |git| git.blob_bytes(object, LIMIT),
            || program.blob_bytes(object, LIMIT),
        )?;
        String::from_utf8(bytes).map_err(|_| GitError::UntrustedOutput {
            detail: format!("committed configuration {path:?} is not UTF-8"),
        })
    }

    pub(in super::super) fn run_git_output_limited(
        &self,
        args: &[&str],
        max_output_bytes: usize,
    ) -> Result<std::process::Output, GitError> {
        let mut command = git_command();
        command
            .args(args)
            .current_dir(&self.root)
            .env("GIT_OPTIONAL_LOCKS", "0");
        let deadline = Instant::now() + git_timeout();
        let output =
            run_git_process_output_limited(&mut command, args, deadline, max_output_bytes)?;
        if !output.status.success() {
            return Err(GitError::Git {
                args: args.join(" "),
                stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
            });
        }
        Ok(output)
    }
}
