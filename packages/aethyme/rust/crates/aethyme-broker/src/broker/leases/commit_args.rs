//! Refusing commit arguments that bypass the session commit checks.

use super::*;

/// Validate arguments after the literal `git commit` command prefix. Global
/// routing switches are refused explicitly, and no option that skips a Git
/// commit hook may pass through this broker lane.
pub(crate) fn validate_session_commit_args(args: &[String]) -> Result<(), String> {
    let option_end = args
        .iter()
        .position(|arg| arg == "--")
        .unwrap_or(args.len());
    let mut index = 0;
    while index < option_end {
        let arg = args[index].as_str();
        let blocked_long = ["--no-verify", "--no-post-rewrite"];
        let hook_bypass = arg == "-n"
            || (arg.starts_with("--")
                && blocked_long.iter().any(|blocked| {
                    arg == *blocked
                        || arg.starts_with(&format!("{blocked}="))
                        || blocked.starts_with(arg)
                }))
            || (arg.starts_with('-')
                && !arg.starts_with("--")
                && short_option_cluster_has_hook_bypass(arg));
        if hook_bypass {
            return Err("hook-bypass options are not allowed".into());
        }
        let blocked_long = [
            "--git-dir",
            "--work-tree",
            "--namespace",
            "--config-env",
            "--config",
            "--exec-path",
            "--super-prefix",
            "--no-replace-objects",
            "--literal-pathspecs",
            "--no-optional-locks",
        ];
        if arg.starts_with("--") && ("--amend" == arg || "--amend".starts_with(arg)) {
            return Err("history-rewriting --amend is not supported by broker commit".into());
        }
        if arg.starts_with("--")
            && blocked_long.iter().any(|blocked| {
                arg == *blocked
                    || arg.starts_with(&format!("{blocked}="))
                    || blocked.starts_with(arg)
            })
        {
            return Err("repository-routing or Git configuration options are not allowed".into());
        }

        if matches!(
            arg,
            "-m" | "--message"
                | "-F"
                | "--file"
                | "-C"
                | "--reuse-message"
                | "-c"
                | "--reedit-message"
                | "-t"
                | "--template"
                | "--author"
                | "--date"
                | "--cleanup"
                | "--trailer"
                | "--fixup"
                | "--squash"
                | "--pathspec-from-file"
        ) {
            index = index.saturating_add(2);
        } else {
            index += 1;
        }
    }
    Ok(())
}

fn short_option_cluster_has_hook_bypass(arg: &str) -> bool {
    let Some(cluster) = arg.strip_prefix('-') else {
        return false;
    };
    for option in cluster.bytes() {
        if option == b'n' {
            return true;
        }
        // These options take an attached or following value. The remainder of
        // the cluster is their value, not more switches (so `-mn` is a
        // message whose contents are `n`, not the hook-bypass `-n`).
        if matches!(option, b'm' | b'F' | b'C' | b'c' | b't' | b'A') {
            return false;
        }
    }
    false
}
