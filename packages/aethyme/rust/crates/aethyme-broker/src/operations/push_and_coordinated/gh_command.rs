//! Building the GitHub command.

use super::*;

/// The invoking user's home directory from the passwd database, not `HOME`,
/// so a relocated `HOME` cannot supply gh or git configuration.
fn passwd_home() -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt as _;
    let mut buffer = vec![0_u8; 16 * 1024];
    // SAFETY: `passwd` is a plain C struct of pointers and integers, for which
    // all-zero bytes are a valid (empty) value; getpwuid_r overwrites it.
    let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
    let mut result: *mut libc::passwd = std::ptr::null_mut();
    // SAFETY: `getpwuid_r` writes only into `entry` and `buffer`, both owned
    // here and sized as passed; `result` is null or points at `entry`.
    let status = unsafe {
        libc::getpwuid_r(
            libc::getuid(),
            &mut entry,
            buffer.as_mut_ptr().cast(),
            buffer.len(),
            &mut result,
        )
    };
    if status != 0 || result.is_null() || entry.pw_dir.is_null() {
        return None;
    }
    // SAFETY: `pw_dir` points into `buffer`, NUL-terminated by getpwuid_r.
    let dir = unsafe { std::ffi::CStr::from_ptr(entry.pw_dir) };
    Some(PathBuf::from(std::ffi::OsStr::from_bytes(dir.to_bytes())))
}

pub(crate) fn github_command() -> Command {
    let program = gh_program()
        .cloned()
        .unwrap_or_else(|| PathBuf::from("/nonexistent/gh"));
    let mut command = Command::new(&program);
    command.env_clear();
    for (key, value) in std::env::vars_os() {
        let name = key.to_string_lossy();
        if GH_INHERITED_ENV.contains(&name.as_ref()) || name.starts_with("AETHYME_") {
            command.env(&key, &value);
        }
    }
    // gh finds git, and anything else it starts, only in the trusted
    // directories.
    command.env("PATH", TRUSTED_TOOL_DIRS.join(":"));
    if let Some(home) = passwd_home() {
        command.env("HOME", home);
    }
    // gh's settings may name a browser, editor or pager command; the
    // environment overrides them. The git gh starts reads no system or
    // global configuration, and the repository's own cannot name a hook
    // directory, an ssh command or an fsmonitor to run.
    command
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("GH_PAGER", "cat")
        .env("GH_BROWSER", "false")
        .env("GH_EDITOR", "false")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        // An empty `credential.helper` resets the helper list, so a helper
        // the repository's config names never runs. `include.path` cannot be
        // switched off this way; it is a known limit.
        .env("GIT_CONFIG_COUNT", "5")
        .env("GIT_CONFIG_KEY_0", "core.hooksPath")
        .env("GIT_CONFIG_VALUE_0", "/dev/null")
        .env("GIT_CONFIG_KEY_1", "core.sshCommand")
        .env("GIT_CONFIG_VALUE_1", "ssh")
        .env("GIT_CONFIG_KEY_2", "core.fsmonitor")
        .env("GIT_CONFIG_VALUE_2", "false")
        .env("GIT_CONFIG_KEY_3", "credential.helper")
        .env("GIT_CONFIG_VALUE_3", "")
        .env("GIT_CONFIG_KEY_4", "protocol.file.allow")
        .env("GIT_CONFIG_VALUE_4", "never");
    command
}

/// Do not let inherited command-scope Git config change what a coordinated
/// pre-push hook check verifies relative to the real push.
pub(in super::super) fn remove_inherited_git_config_overrides(command: &mut Command) {
    command
        .env_remove("GIT_CONFIG_PARAMETERS")
        .env_remove("GIT_CONFIG_COUNT");
}
