//! Which `git` program is run, and whether its output can be trusted.

use super::*;

mod executables;
mod resolution;
mod search_path;
mod subprocess_path;
mod trust_types;
mod verdict;
mod verdict_checks;

use executables::is_executable_file;
use resolution::resolve_git_program;
pub(super) use resolution::resolve_git_program_with;
pub use search_path::join_reasons;
pub(super) use search_path::require_trustworthy_porcelain;
use search_path::{absolute_path_dir, path_candidates};
#[cfg(test)]
pub(super) use subprocess_path::path_without;
pub use subprocess_path::{
    SUBPROCESS_PATH_NOTE_PREFIX, sanitized_subprocess_path, subprocess_path_note,
};
pub(super) use trust_types::GitProgram;
pub use trust_types::{BypassedGit, GitOutputTrust};
pub(super) use verdict::git_program;
pub use verdict::require_fresh_git_probe;
pub(crate) use verdict::{ensure_fresh_git_verdict, ensure_fresh_git_verdict_io};
pub(super) use verdict_checks::confirm_cached_verdict;
pub(crate) use verdict_checks::fresh_git_verdict_or_report;
pub use verdict_checks::git_output_trust;
