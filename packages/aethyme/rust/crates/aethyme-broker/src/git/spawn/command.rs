//! The `Command` every Git child starts from.

use super::*;

/// A [`Command`] for the `git` this process proved, rather than the one the
/// ambient PATH happens to offer.
///
/// Use this for a direct spawn, including one whose subcommand no known
/// wrapper touches (a few older sites still name `git`). Routing only the sites that a
/// wrapper is observed to intercept would be a list to maintain against
/// wrappers nobody has written yet, and #178 is what that list costs when it
/// falls behind: three call sites kept `Command::new("git")` after #176
/// resolved an honest binary, and one of them authorized discarding work.
/// The probe already answers "which binary"; the cheap invariant is that no
/// call site answers it again.
pub(crate) fn git_command() -> Command {
    let mut command = Command::new(&git_program().program);
    if git_is_hardened() {
        // A process that reads repositories an unsandboxed hub does not
        // control: no repository-configured fsmonitor, hook, pager or
        // external helper runs, and system and global configuration are not
        // read. Command-line `-c` outranks the repository's own config.
        let hooks_off = format!("core.hooksPath={NO_HOOKS_PATH}");
        command
            .args([
                "-c",
                "core.fsmonitor=false",
                "-c",
                &hooks_off,
                "-c",
                "core.untrackedCache=false",
                "-c",
                "core.pager=cat",
                "-c",
                "core.sshCommand=false",
                "-c",
                "protocol.ext.allow=never",
                "-c",
                "core.attributesFile=/dev/null",
            ])
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_ATTR_NOSYSTEM", "1")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_EXTERNAL_DIFF", "")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_COMMON_DIR");
    }
    if graph_verification_git_enabled() {
        configure_isolated_graph_git_command(&mut command);
    } else if DROP_INHERITED_GIT_ENVIRONMENT.with(std::cell::Cell::get) {
        remove_git_environment(&mut command);
    }
    command
}

/// Before spawning a Git child of a process at `IOPOL_THROTTLE` (the
/// detached worker, throttled to pace its deletions): no Git child starts
/// automatic maintenance (`gc.auto=0`, `maintenance.auto=false`, through
/// Git's environment configuration), and only a read-only one
/// ([`git_subcommand_is_read_only`]) runs at an ordinary process's disk
/// priority. On the busiest repository the worker's status proofs took
/// 16.1 s each (70) and its cleanup status checks 9.9 s (114), while the
/// same status in the retirement lane, at an ordinary priority, took a
/// median 0.87 s. Everything else keeps the throttle.
#[cfg_attr(not(unix), allow(unused_variables))]
pub(crate) fn prepare_git_child_io(command: &mut Command) {
    if crate::gc::current_io_policy() != "throttle" {
        return;
    }
    if !command
        .get_envs()
        .any(|(key, _)| key == std::ffi::OsStr::new("GIT_CONFIG_COUNT"))
    {
        command
            .env("GIT_CONFIG_COUNT", "2")
            .env("GIT_CONFIG_KEY_0", "gc.auto")
            .env("GIT_CONFIG_VALUE_0", "0")
            .env("GIT_CONFIG_KEY_1", "maintenance.auto")
            .env("GIT_CONFIG_VALUE_1", "false");
    }
    let args = command
        .get_args()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    let args = args.iter().map(String::as_str).collect::<Vec<_>>();
    if !crate::gc::git_child_wants_ordinary_io(
        crate::gc::current_io_policy(),
        !git_subcommand_is_read_only(&args),
    ) {
        crate::phase_telemetry::add("git_child_kept_throttle", Duration::ZERO);
        return;
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: the hook runs in the child between fork and exec and only
        // makes integer-only system calls on that child, which are
        // async-signal-safe; it allocates nothing and takes no lock.
        unsafe {
            command.pre_exec(|| {
                crate::gc::raise_git_child_before_exec();
                Ok(())
            });
        }
        crate::phase_telemetry::add("git_child_ordinary_io", Duration::ZERO);
    }
}
