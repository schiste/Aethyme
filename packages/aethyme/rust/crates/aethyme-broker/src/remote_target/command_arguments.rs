//! Finding the remote argument of a Git command.

use super::*;

pub(super) fn command_name(command: &str) -> Result<&'static str, RemoteTargetError> {
    match command {
        "fetch" => Ok("fetch"),
        "pull" => Ok("pull"),
        "push" => Ok("push"),
        "ls-remote" => Ok("ls-remote"),
        _ => Err(RemoteTargetError::UnsupportedRemoteCommand {
            command: command.into(),
        }),
    }
}

pub(super) fn command_remote_argument(
    command: &str,
    args: &[String],
) -> Result<(Option<String>, RemoteCommandSelectionEvidence), RemoteTargetError> {
    let command = command_name(command)?;
    let mut index = 0;
    while index < args.len() {
        let argument = &args[index];
        if argument == "--" {
            return Ok((
                args.get(index + 1).cloned(),
                RemoteCommandSelectionEvidence::ExplicitArgument,
            ));
        }
        if !argument.starts_with('-') || argument == "-" {
            return Ok((
                Some(argument.clone()),
                RemoteCommandSelectionEvidence::ExplicitArgument,
            ));
        }
        if command == "fetch" && matches!(argument.as_str(), "--all" | "--multiple") {
            return Err(RemoteTargetError::MultipleCommandRemotes { command });
        }
        if command == "push" {
            if let Some(remote) = argument.strip_prefix("--repo=") {
                return Ok((
                    Some(remote.into()),
                    RemoteCommandSelectionEvidence::GitPushRepositoryOption,
                ));
            }
            if argument == "--repo" {
                let remote = args.get(index + 1).cloned().ok_or_else(|| {
                    RemoteTargetError::UnsupportedCommandOption {
                        command,
                        option: "--repo without a value".into(),
                    }
                })?;
                return Ok((
                    Some(remote),
                    RemoteCommandSelectionEvidence::GitPushRepositoryOption,
                ));
            }
        }

        let option = argument.split('=').next().unwrap_or(argument);
        if option_takes_value(command, option) && !argument.contains('=') {
            if args.get(index + 1).is_none() {
                return Err(RemoteTargetError::UnsupportedCommandOption {
                    command,
                    option: format!("{option} without a value"),
                });
            }
            index += 2;
            continue;
        }
        if option_takes_value(command, option) || option_is_flag(command, option) {
            index += 1;
            continue;
        }
        return Err(RemoteTargetError::UnsupportedCommandOption {
            command,
            option: option.into(),
        });
    }
    Ok((None, RemoteCommandSelectionEvidence::ExplicitArgument))
}

fn option_takes_value(command: &str, option: &str) -> bool {
    match command {
        "fetch" => matches!(
            option,
            "--depth"
                | "--deepen"
                | "--shallow-since"
                | "--shallow-exclude"
                | "--negotiation-tip"
                | "--refmap"
                | "--recurse-submodules"
                | "--jobs"
                | "--upload-pack"
                | "--server-option"
                | "--filter"
                | "-j"
        ),
        "pull" => matches!(
            option,
            "--cleanup"
                | "--depth"
                | "--deepen"
                | "--shallow-since"
                | "--shallow-exclude"
                | "--negotiation-tip"
                | "--recurse-submodules"
                | "--jobs"
                | "--upload-pack"
                | "--server-option"
                | "--filter"
                | "--strategy"
                | "--strategy-option"
                | "-j"
                | "-s"
                | "-X"
        ),
        "push" => matches!(option, "--receive-pack" | "--exec" | "--push-option"),
        "ls-remote" => matches!(option, "--upload-pack" | "--server-option" | "--sort"),
        _ => false,
    }
}
