//! Which formatter handles a file, and running it.

use super::{FORMAT_TIMEOUT, FormatFixer, VERSION_TIMEOUT, rust_edition};
use crate::fix::command::{CommandRunner, RunOutcome};
use crate::walk;
use std::path::Path;

pub(super) fn language_for(file_path: &Path) -> Option<&'static str> {
    match walk::py_suffix(file_path).to_lowercase().as_str() {
        ".py" => Some("python"),
        ".js" | ".jsx" => Some("javascript"),
        ".ts" | ".tsx" => Some("typescript"),
        ".go" => Some("go"),
        ".rs" => Some("rust"),
        _ => None,
    }
}

/// Port of `_is_tool_available`.
pub(super) fn is_tool_available(runner: &dyn CommandRunner, tool: &str) -> bool {
    matches!(
        runner.run(&[tool, "--version"], None, Some(VERSION_TIMEOUT), None),
        RunOutcome::Completed { code: 0, .. }
    )
}

/// Port of the prettier parser map. Keyed on the VERBATIM suffix (not
/// lowercased), defaulting to `babel`.
pub(super) fn prettier_parser(file_path: &Path) -> &'static str {
    match walk::py_suffix(file_path).as_str() {
        ".ts" | ".tsx" => "typescript",
        ".json" => "json",
        ".css" => "css",
        ".md" => "markdown",
        _ => "babel",
    }
}

impl FormatFixer {
    /// Port of `_run_formatter`'s dispatch table. `yapf`, and any tool
    /// not listed, returns nothing.
    pub(super) fn run_formatter(
        &self,
        tool: &str,
        file_path: &Path,
        content: &str,
    ) -> Option<String> {
        let input = content.as_bytes();
        let outcome = match tool {
            "black" => self.runner.run(
                &["black", "--quiet", "-"],
                Some(input),
                Some(FORMAT_TIMEOUT),
                None,
            ),
            "prettier" => {
                let parser = prettier_parser(file_path);
                self.runner.run(
                    &["prettier", "--parser", parser],
                    Some(input),
                    Some(FORMAT_TIMEOUT),
                    None,
                )
            }
            "gofmt" => self
                .runner
                .run(&["gofmt"], Some(input), Some(FORMAT_TIMEOUT), None),
            "rustfmt" => {
                let edition = rust_edition(&self.repo_path, &self.repo_path_prefix, file_path)?;
                self.runner.run(
                    &["rustfmt", "--edition", edition.as_str(), "--emit", "stdout"],
                    Some(input),
                    Some(FORMAT_TIMEOUT),
                    None,
                )
            }
            "autopep8" => {
                self.runner
                    .run(&["autopep8", "-"], Some(input), Some(FORMAT_TIMEOUT), None)
            }
            _ => return None,
        };
        match outcome {
            // Only a zero exit yields output; the decode is strict, so
            // non-UTF-8 formatter output is discarded.
            RunOutcome::Completed { code: 0, stdout } => String::from_utf8(stdout).ok(),
            _ => None,
        }
    }
}
