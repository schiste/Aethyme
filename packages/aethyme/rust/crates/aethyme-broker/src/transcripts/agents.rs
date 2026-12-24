//! Whether a Claude Code session may still be live for a transcript.
//!
//! Claude Code does not keep its transcript open while a session is idle, so
//! "not open" proves nothing: archiving an idle session's transcript would
//! split it (the next message starts a new file at the same path). A Claude
//! transcript is therefore never archived while any `claude` process runs
//! whose working directory maps to the transcript's project directory, or
//! whose command line names the transcript's session id. A process whose
//! working directory cannot be read counts as a match, and an unavailable
//! process table skips every Claude transcript.

use super::providers;
use std::path::{Path, PathBuf};

mod claude;
mod recognition;
mod system;

pub(crate) use claude::claude_session_live;
#[cfg(test)]
pub(crate) use claude::project_dir_name;
pub(crate) use recognition::is_claude;
pub(crate) use recognition::is_codex;
pub(crate) use recognition::names_session;

/// One running Claude Code process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ClaudeProcess {
    /// `None` when the working directory could not be read.
    pub cwd: Option<PathBuf>,
    pub args: String,
}

/// A source of running Claude Code processes.
pub(crate) trait AgentProbe {
    /// Every running Claude Code process, or why the table is unavailable.
    fn claude_processes(&mut self) -> Result<Vec<ClaudeProcess>, String>;

    /// The command lines of every running Codex process.
    fn codex_command_lines(&mut self) -> Result<Vec<String>, String>;
}

/// The host's own process table.
#[derive(Debug, Default)]
pub(crate) struct SystemAgents;

/// From this length on a project directory name may have been shortened
/// (file systems cap a name at 255 bytes, and an agent may truncate earlier
/// and add a suffix), so a shared prefix is enough to count as related.
pub(crate) const PLAUSIBLE_TRUNCATION: usize = 128;
