//! Git global options and subcommands.

use super::*;

/// The subset of Git's global options that can appear before its subcommand.
/// Unknown leading options stay unclassified so a mutating command cannot be
/// treated as a definitely local failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum GitGlobalOption {
    Flag,
    Value,
    Directory,
}

fn git_global_option(arg: &str) -> Option<GitGlobalOption> {
    match arg {
        "-C" => Some(GitGlobalOption::Directory),
        "-c" | "--exec-path" | "--git-dir" | "--work-tree" | "--namespace" | "--super-prefix"
        | "--config-env" => Some(GitGlobalOption::Value),
        "--paginate"
        | "--no-pager"
        | "--no-replace-objects"
        | "--no-lazy-fetch"
        | "--no-optional-locks"
        | "--no-advice"
        | "--literal-pathspecs"
        | "--glob-pathspecs"
        | "--noglob-pathspecs"
        | "--icase-pathspecs"
        | "--html-path"
        | "--man-path"
        | "--info-path"
        | "-p"
        | "-P" => Some(GitGlobalOption::Flag),
        _ if arg.starts_with("-C") && arg.len() > 2 => Some(GitGlobalOption::Directory),
        _ if arg.starts_with("-c") && arg.len() > 2 => Some(GitGlobalOption::Value),
        _ if arg.starts_with("--exec-path=")
            || arg.starts_with("--git-dir=")
            || arg.starts_with("--work-tree=")
            || arg.starts_with("--namespace=")
            || arg.starts_with("--super-prefix=")
            || arg.starts_with("--config-env=") =>
        {
            Some(GitGlobalOption::Value)
        }
        _ => None,
    }
}

pub(super) fn git_subcommand_index(args: &[String]) -> Option<usize> {
    let mut index = 0;
    while let Some(arg) = args.get(index) {
        if arg == "--" {
            return args.get(index + 1).map(|_| index + 1);
        }
        if arg == "--version" {
            return Some(index);
        }
        match git_global_option(arg) {
            Some(GitGlobalOption::Flag) => index += 1,
            Some(kind @ (GitGlobalOption::Value | GitGlobalOption::Directory)) => {
                let has_inline_value = match kind {
                    GitGlobalOption::Value => {
                        arg.starts_with("-c") && arg.len() > 2 || arg.contains('=')
                    }
                    GitGlobalOption::Directory => arg.starts_with("-C") && arg.len() > 2,
                    GitGlobalOption::Flag => false,
                };
                if has_inline_value {
                    index += 1;
                } else if args.get(index + 1).is_some_and(|value| !value.is_empty()) {
                    index += 2;
                } else {
                    return None;
                }
            }
            None if arg.starts_with('-') => return None,
            None => return Some(index),
        }
    }
    None
}

pub(super) fn git_subcommand_args(args: &[String]) -> Option<&[String]> {
    git_subcommand_index(args).and_then(|index| args.get(index..))
}

pub(super) fn git_explicit_directory(
    args: &[String],
    cwd: &Path,
) -> Result<Option<PathBuf>, BrokerOpError> {
    let mut index = 0;
    let mut directory = cwd.to_path_buf();
    let mut explicit = false;
    while let Some(arg) = args.get(index) {
        if arg == "--" {
            break;
        }
        match git_global_option(arg) {
            Some(GitGlobalOption::Directory) => {
                let path = if arg.len() > 2 {
                    &arg[2..]
                } else {
                    args.get(index + 1).ok_or_else(|| {
                        BrokerOpError::InvalidCoordinatedOperation {
                            reason: "git -C requires a non-empty checkout path".into(),
                        }
                    })?
                };
                if path.is_empty() {
                    return Err(BrokerOpError::InvalidCoordinatedOperation {
                        reason: "git -C requires a non-empty checkout path".into(),
                    });
                }
                let path = Path::new(path);
                directory = if path.is_absolute() {
                    path.to_path_buf()
                } else {
                    directory.join(path)
                };
                explicit = true;
                index += if arg.len() > 2 { 1 } else { 2 };
            }
            Some(GitGlobalOption::Flag) => index += 1,
            Some(GitGlobalOption::Value) => {
                let has_inline_value = arg.starts_with("-c") && arg.len() > 2 || arg.contains('=');
                index += if has_inline_value { 1 } else { 2 };
            }
            None => break,
        }
    }
    Ok(explicit.then_some(directory))
}
