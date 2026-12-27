//! The message and JSON form of a timeout.

use super::*;

impl GitTimeoutDetail {
    /// One line: `git status timed out after 16.2 s (limit 15.0 s, per-call) in repo/wt`.
    pub fn message(&self, args: &str) -> String {
        let subcommand = if self.subcommand.is_empty() {
            args
        } else {
            self.subcommand.as_str()
        };
        let place = self
            .directory
            .as_deref()
            .map(|directory| format!(" in {directory}"))
            .unwrap_or_default();
        match self.source {
            GitTimeoutSource::NotStarted if self.limit_ms == 0 => format!(
                "git {subcommand} was not started: the command's deadline had no time left{place}"
            ),
            GitTimeoutSource::NotStarted => format!(
                "git {subcommand} was not started: the command's deadline had {} left{place}",
                Self::seconds(self.limit_ms)
            ),
            GitTimeoutSource::PerCall => format!(
                "git {subcommand} timed out after {} (limit {}, per-call){place} \
                 (AETHYME_GIT_TIMEOUT_SECS changes the general limit; caller caps may be shorter)",
                Self::seconds(self.elapsed_ms),
                Self::seconds(self.limit_ms),
            ),
            GitTimeoutSource::OuterDeadline => format!(
                "git {subcommand} timed out after {} (limit {}, outer command deadline){place}",
                Self::seconds(self.elapsed_ms),
                Self::seconds(self.limit_ms),
            ),
        }
    }

    /// The same fields for `--json` output, events and keep details.
    pub fn to_json(&self, args: &str) -> serde_json::Value {
        serde_json::json!({
            "source": self.source.as_str(),
            "started": self.started,
            "subcommand": self.subcommand,
            "args": args,
            "directory": self.directory,
            "limit_ms": self.limit_ms,
            "elapsed_ms": self.elapsed_ms,
        })
    }
}

pub(super) fn display_git_timeout(args: &str, detail: &GitTimeoutDetail) -> String {
    detail.message(args)
}
