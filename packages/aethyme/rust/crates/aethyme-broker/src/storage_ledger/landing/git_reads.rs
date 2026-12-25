//! One bounded Git read and commit id helpers.

use super::*;

/// One read-only Git command at an ordinary disk priority, within
/// `budget`: no automatic maintenance, no lazy fetch, and ancestry from
/// the real commits only (replace refs and grafts can fake it), in exactly
/// `repository` (inherited repository routing is dropped).
pub(super) fn read_git(repository: &Path, args: &[&str], budget: Duration) -> Read {
    let mut command = crate::git::git_command();
    for variable in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_COMMON_DIR",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_NAMESPACE",
        "GIT_REPLACE_REF_BASE",
        "GIT_SHALLOW_FILE",
        "GIT_CONFIG_PARAMETERS",
        "GIT_CONFIG_COUNT",
    ] {
        command.env_remove(variable);
    }
    command
        .arg("-c")
        .arg("core.useReplaceRefs=false")
        .arg("-C")
        .arg(repository)
        .args(args)
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("LC_ALL", "C");
    #[cfg(unix)]
    command.env("GIT_GRAFT_FILE", "/dev/null");
    #[cfg(windows)]
    command.env("GIT_GRAFT_FILE", "NUL");
    crate::git::prepare_git_child_io(&mut command);
    match crate::bounded_output::output_within(&mut command, budget) {
        Ok(Some(output)) if output.status.success() => {
            Read::Success(String::from_utf8_lossy(&output.stdout).trim().to_string())
        }
        Ok(Some(output)) if output.status.code() == Some(1) => Read::No,
        Ok(Some(_)) | Err(_) => Read::Failed,
        Ok(None) => Read::TimedOut,
    }
}

pub(super) fn is_full_commit_id(text: &str) -> bool {
    matches!(text.len(), 40 | 64) && text.chars().all(|c| c.is_ascii_hexdigit())
}

pub(super) fn short(commit: &str) -> &str {
    &commit[..commit.len().min(12)]
}

pub(super) fn not_in(commit: &str, tip: &str) -> String {
    format!("commit {} is not in {tip}", short(commit))
}
