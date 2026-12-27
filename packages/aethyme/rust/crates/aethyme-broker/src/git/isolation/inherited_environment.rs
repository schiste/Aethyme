//! Removing the Git environment a child would inherit.

use super::*;

/// Every Git command this thread runs ignores `GIT_*` from the process
/// environment. For a thread reading another checkout: Git hands a hook its own
/// `GIT_DIR` and `GIT_INDEX_FILE`, which would answer for the committing worktree
/// whatever directory the command runs in. Only for a thread that ends with its
/// read, because nothing restores it.
pub(crate) fn drop_inherited_git_environment_on_this_thread() {
    DROP_INHERITED_GIT_ENVIRONMENT.with(|flag| flag.set(true));
}

pub(crate) fn remove_git_environment(command: &mut Command) {
    for (key, _) in std::env::vars_os() {
        if is_git_environment_key(&key) {
            command.env_remove(key);
        }
    }
}
