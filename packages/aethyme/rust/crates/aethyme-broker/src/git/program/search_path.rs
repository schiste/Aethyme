//! The candidate programs on the search path.

use super::*;

/// The operator-facing half of a set of rejected candidates, in probe order.
pub fn join_reasons(bypassed: &[BypassedGit]) -> String {
    bypassed
        .iter()
        .map(BypassedGit::to_string)
        .collect::<Vec<_>>()
        .join("; ")
}

/// A PATH entry as an absolute directory, or `None` when it cannot be one.
///
/// Shared with [`path_candidates`] so the sanitizer compares the same
/// directories the probe walked. Resolving these differently is how a removal
/// silently misses the entry it was built to remove.
pub(super) fn absolute_path_dir(dir: &Path) -> Option<PathBuf> {
    if dir.is_absolute() {
        Some(dir.to_path_buf())
    } else {
        Some(std::env::current_dir().ok()?.join(dir))
    }
}

/// Refuse rather than guess -- but only on proof.
///
/// Called only by the dirtiness predicates, which is deliberate: those are
/// the answers that authorize removing a worktree or refuse to publish one,
/// and a wrong answer there costs work rather than bytes. Every other git
/// call stays available on a wrapped machine, because making the whole broker
/// unusable would not protect anything -- it would only remove the tool the
/// operator needs to recover.
pub(in super::super) fn require_trustworthy_porcelain() -> Result<(), GitError> {
    match &git_program().trust {
        GitOutputTrust::Undecorated { .. } | GitOutputTrust::Indeterminate { .. } => Ok(()),
        GitOutputTrust::Decorated { detail } => Err(GitError::UntrustedOutput {
            detail: detail.clone(),
        }),
    }
}

/// Executable files named `program` on PATH, in PATH order.
pub(super) fn path_candidates(program: &str) -> Vec<PathBuf> {
    let Some(path) = std::env::var_os("PATH") else {
        return Vec::new();
    };
    std::env::split_paths(&path)
        .filter_map(|dir| {
            let candidate = absolute_path_dir(&dir)?.join(program);
            is_executable_file(&candidate).then_some(candidate)
        })
        .collect()
}
