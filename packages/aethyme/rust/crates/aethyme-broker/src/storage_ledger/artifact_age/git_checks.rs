//! Asking Git whether a path is untracked and ignored.

use super::*;

/// Variables that route Git to another repository, index or configuration.
/// The detached worker inherits the environment of the command that spawned
/// it, which may run inside a Git hook of another repository.
const GIT_ROUTING_VARIABLES: [&str; 11] = [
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
];

/// Run one bounded Git query in `dir`; its exit code, `None` when it did not
/// complete. `inherited` is added to the environment first (tests model a
/// hook's environment with it); every routing variable is then dropped and
/// no file-system monitor is asked. `ls-files` gets literal pathspecs;
/// `check-ignore` refuses that magic (it takes paths).
fn git_exit_code_inheriting(dir: &Path, args: &[&str], inherited: &[(&str, &str)]) -> Option<i32> {
    let mut command = crate::git::git_command();
    command.envs(inherited.iter().copied());
    for variable in GIT_ROUTING_VARIABLES {
        command.env_remove(variable);
    }
    if args.first() == Some(&"ls-files") {
        command.arg("--literal-pathspecs");
    }
    command
        .args(["-c", "core.fsmonitor=false", "-C"])
        .arg(dir)
        .args(args)
        .current_dir(dir);
    match crate::bounded_output::output_limited(&mut command, crate::git::git_timeout(), 4096) {
        Ok(crate::bounded_output::LimitedOutput::Completed(output)) => output.status.code(),
        _ => None,
    }
}

/// Whether `relative` in the checkout at `checkout` holds no tracked file
/// and is ignored: `Some(true)`; `Some(false)` when it is tracked or not
/// ignored; `None` when Git could not tell.
pub(super) fn untracked_and_ignored(checkout: &Path, relative: &str) -> Option<bool> {
    untracked_and_ignored_inheriting(checkout, relative, &[])
}

pub(super) fn untracked_and_ignored_inheriting(
    checkout: &Path,
    relative: &str,
    inherited: &[(&str, &str)],
) -> Option<bool> {
    let git = |args: &[&str]| git_exit_code_inheriting(checkout, args, inherited);
    match git(&["ls-files", "--error-unmatch", "--", relative])? {
        0 => return Some(false),
        1 => {}
        _ => return None,
    }
    match git(&["check-ignore", "-q", "--", relative])? {
        0 => Some(true),
        1 => Some(false),
        _ => None,
    }
}
