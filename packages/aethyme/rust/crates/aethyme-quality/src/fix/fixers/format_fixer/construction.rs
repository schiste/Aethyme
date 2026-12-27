//! Construction and tool discovery.

use super::{FORMATTERS, FormatFixer, is_tool_available};
use crate::fix::command::{CommandRunner, SystemCommandRunner};
use std::fs;
use std::path::{Path, PathBuf};

/// Capture the repository root at construction time so a later current
/// directory change cannot retarget edition lookup.
pub(super) fn freeze_repo_path(repo_path: &Path) -> PathBuf {
    let absolute = if repo_path.is_absolute() {
        repo_path.to_path_buf()
    } else if let Ok(current_dir) = std::env::current_dir() {
        current_dir.join(repo_path)
    } else {
        return repo_path.to_path_buf();
    };
    fs::canonicalize(&absolute).unwrap_or(absolute)
}

impl FormatFixer {
    pub fn new(repo_path: &Path) -> Self {
        Self::with_repo_path_and_runner(repo_path, Box::new(SystemCommandRunner))
    }

    /// Preserve the injectable constructor for callers that do not need to
    /// supply a repository root. Such callers resolve relative paths from the
    /// current directory captured at construction time.
    pub fn with_runner(runner: Box<dyn CommandRunner>) -> Self {
        Self::with_repo_path_and_runner(Path::new("."), runner)
    }

    /// Port of `__init__`: discovery runs eagerly, one `--version`
    /// probe per (language, tool) pair — so `prettier` is probed twice,
    /// once for javascript and once for typescript.
    pub(super) fn with_repo_path_and_runner(
        repo_path: &Path,
        runner: Box<dyn CommandRunner>,
    ) -> Self {
        let repo_path_prefix = repo_path.to_path_buf();
        let repo_path = freeze_repo_path(repo_path);
        let mut available_tools: Vec<(&'static str, Vec<&'static str>)> = Vec::new();
        for (language, tools) in FORMATTERS {
            let mut found: Vec<&'static str> = Vec::new();
            for tool in tools {
                if is_tool_available(runner.as_ref(), tool) {
                    found.push(tool);
                }
            }
            available_tools.push((language, found));
        }
        FormatFixer {
            repo_path,
            repo_path_prefix,
            runner,
            available_tools,
        }
    }
}
