//! Whether rerere is on, and how large the cache is.

use super::*;

/// Whether a `git config --get` run found the key set true. Exit 1 means the
/// key is unset (`false`); anything else that is not a clean answer (a
/// timeout, a spawn failure, a parse error in the file) counts as enabled, the
/// conservative reading for a prune.
fn config_bool_enabled(command: &mut std::process::Command, budget: Duration) -> bool {
    match crate::bounded_output::output_limited_in_owned_group(command, budget, 4_096) {
        Ok(LimitedOutput::Completed(output)) => match output.status.code() {
            Some(0) => String::from_utf8_lossy(&output.stdout).trim() == "true",
            Some(1) => false,
            _ => true,
        },
        _ => true,
    }
}

/// Whether a linked worktree's own `config.worktree` sets `rerere.enabled`
/// true while `extensions.worktreeConfig` is on: that worktree records
/// resolutions in the shared cache, so the repository counts as enabled. A
/// `config.worktree` that cannot be read counts as enabling it.
pub(crate) fn worktree_enables_rerere(root: &Path, common: &Path, budget: Duration) -> bool {
    let Ok(entries) = std::fs::read_dir(common.join("worktrees")) else {
        return false;
    };
    let mut command = crate::git::git_command();
    command
        .args([
            "config",
            "--type=bool",
            "--get",
            "extensions.worktreeConfig",
        ])
        .current_dir(root)
        .env("GIT_OPTIONAL_LOCKS", "0");
    if !config_bool_enabled(&mut command, budget) {
        return false;
    }
    entries.flatten().any(|entry| {
        let file = entry.path().join("config.worktree");
        if !file.is_file() {
            return false;
        }
        let mut command = crate::git::git_command();
        command
            .args(["config", "--file"])
            .arg(&file)
            .args(["--includes", "--type=bool", "--get", "rerere.enabled"])
            .env("GIT_OPTIONAL_LOCKS", "0");
        config_bool_enabled(&mut command, budget)
    })
}

/// What `rerere.enabled` resolves to in `root`; `None` when Git cannot say
/// (an unreadable value), so nothing is pruned.
pub(crate) fn rerere_setting(root: &Path, budget: Duration) -> Option<Rerere> {
    let mut command = crate::git::git_command();
    command
        .args(["config", "--type=bool", "--get", "rerere.enabled"])
        .current_dir(root)
        .env("GIT_OPTIONAL_LOCKS", "0");
    let LimitedOutput::Completed(output) =
        crate::bounded_output::output_limited_in_owned_group(&mut command, budget, 4_096).ok()?
    else {
        return None;
    };
    let value = String::from_utf8_lossy(&output.stdout);
    match (output.status.code(), value.trim()) {
        (Some(0), "false") => Some(Rerere::Disabled),
        (Some(0), "true") => Some(Rerere::Enabled),
        // Exit 1: the key is unset.
        (Some(1), _) => Some(Rerere::Enabled),
        _ => None,
    }
}

pub(super) fn count_entries(cache: &Path) -> u64 {
    std::fs::read_dir(cache).map_or(0, |entries| {
        entries
            .flatten()
            .filter(|entry| entry.file_name().to_str().is_some_and(entry_name))
            .count() as u64
    })
}
