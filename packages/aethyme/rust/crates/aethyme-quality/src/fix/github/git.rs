//! Branch, commit and push.

use super::{BRANCH_PREFIX, GitHubIntegration, local_compact_timestamp};
use crate::fix::command::RunOutcome;
use std::path::PathBuf;

impl GitHubIntegration {
    pub(super) fn git(&self, args: &[&str]) -> RunOutcome {
        self.runner.run(args, None, None, Some(&self.repo_path))
    }

    /// Port of `create_branch`. The default name is
    /// `autofix/%Y%m%d-%H%M%S` in LOCAL time (`datetime.now()`, not
    /// `now(UTC)`). Returns `None` where the Python raises.
    pub fn create_branch(&self, branch_name: Option<&str>) -> Option<String> {
        let branch_name = match branch_name {
            Some(name) => name.to_string(),
            None => format!("{BRANCH_PREFIX}/{}", local_compact_timestamp()),
        };
        if self
            .git(&["git", "checkout", "-b", &branch_name])
            .succeeded()
        {
            Some(branch_name)
        } else {
            None
        }
    }

    /// Port of `commit_changes`: stage the listed files one at a time
    /// (or everything with `-A` when no list is given), commit, and
    /// return the resulting SHA. `None` where the Python raises.
    pub fn commit_changes(&self, message: &str, files: Option<&[PathBuf]>) -> Option<String> {
        match files {
            Some(files) if !files.is_empty() => {
                for file_path in files {
                    let rendered = file_path.display().to_string();
                    if !self.git(&["git", "add", &rendered]).succeeded() {
                        return None;
                    }
                }
            }
            // An empty list is falsy in Python, so it takes the `-A`
            // branch just like `None` does.
            _ => {
                if !self.git(&["git", "add", "-A"]).succeeded() {
                    return None;
                }
            }
        }
        if !self.git(&["git", "commit", "-m", message]).succeeded() {
            return None;
        }
        let outcome = self.git(&["git", "rev-parse", "HEAD"]);
        if !outcome.succeeded() {
            return None;
        }
        Some(outcome.stdout_text().trim().to_string())
    }

    /// Port of `push_branch`.
    pub fn push_branch(&self, branch_name: &str, set_upstream: bool) -> bool {
        if set_upstream {
            self.git(&["git", "push", "-u", "origin", branch_name])
                .succeeded()
        } else {
            self.git(&["git", "push", branch_name]).succeeded()
        }
    }
}
