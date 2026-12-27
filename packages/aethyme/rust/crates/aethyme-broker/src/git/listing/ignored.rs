//! Whether a path is ignored.

use super::*;

impl GitRepo {
    /// Whether Git ignores `path`, relative to the repository root.
    pub fn path_is_ignored(&self, path: &str) -> bool {
        run_git(&self.root, &["check-ignore", "--quiet", "--", path]).is_ok()
    }

    /// Whether Git ignores `path`, preserving command failures separately
    /// from Git's expected exit status 1 for a path that is not ignored.
    /// Cleanup callers need the distinction: a timeout or malformed checkout
    /// must leave discovery incomplete instead of treating the path as safe.
    pub(crate) fn path_is_ignored_checked(&self, path: &str) -> Result<bool, GitError> {
        let args = ["check-ignore", "--quiet", "--", path];
        let mut command = git_command();
        command
            .args(args)
            .current_dir(&self.root)
            .env("GIT_OPTIONAL_LOCKS", "0");
        let output = run_git_process_output(command, &args, git_timeout())?;
        match output.status.code() {
            Some(0) => Ok(true),
            Some(1) => Ok(false),
            _ => Err(GitError::Git {
                args: args.join(" "),
                stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
            }),
        }
    }

    /// Ignored roots via `ls-files`, with ignored directories collapsed. The
    /// listing is a cleanup proof: unsupported path names fail closed instead
    /// of being dropped by the display-oriented path parser. It uses the
    /// bounded listing runner and refuses incomplete output.
    pub fn ignored_paths_readonly(&self) -> Result<Vec<String>, GitError> {
        let deadline = Instant::now() + Duration::from_secs(15);
        Ok(self
            .ignored_paths_readonly_until(deadline)?
            .into_iter()
            .map(|entry| {
                if entry.directory_marker {
                    format!("{}/", entry.relative)
                } else {
                    entry.relative
                }
            })
            .collect())
    }
}
