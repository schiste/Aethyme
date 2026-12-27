//! Refusing options that execute code.

use super::*;

/// Config keys that make Git run a program or reinterpret a command name.
/// Set inline for a coordinated operation, they would run arbitrary code or
/// disguise a push as an unrecognized command.
const CODE_EXECUTING_CONFIG_PREFIXES: &[&str] = &["alias.", "includeif.", "filter.", "credential."];

const CODE_EXECUTING_CONFIG_KEYS: &[&str] = &[
    "core.hookspath",
    "core.sshcommand",
    "core.fsmonitor",
    "core.pager",
    "core.editor",
    "core.askpass",
    "sequence.editor",
    "include.path",
    "gpg.program",
    "diff.external",
    "uploadpack.packobjectshook",
];

fn config_key_executes_code(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    CODE_EXECUTING_CONFIG_PREFIXES
        .iter()
        .any(|prefix| key.starts_with(prefix))
        || CODE_EXECUTING_CONFIG_KEYS.contains(&key.as_str())
}

/// Accept the common `broker advanced git -- git push` spelling. Strip
/// only the provider's own program token, before any routing, safety checks,
/// classification, journaling or execution use the arguments.
pub(crate) fn normalize_repeated_program_name(provider: OperationProvider, args: &mut Vec<String>) {
    let (program, index) = match provider {
        OperationProvider::Git => ("git", git_subcommand_index(args)),
        OperationProvider::Github => ("gh", (!args.is_empty()).then_some(0)),
    };
    if let Some(index) = index
        && args.get(index).is_some_and(|arg| arg == program)
    {
        args.remove(index);
    }
}

/// Refuse global options that change what a coordinated Git command executes.
pub(crate) fn refuse_code_executing_git_options(args: &[String]) -> Result<(), BrokerOpError> {
    refuse_code_executing_git_options_with_env(args, |name| std::env::var_os(name).is_some())
}

pub(super) fn refuse_code_executing_git_options_with_env(
    args: &[String],
    mut env_present: impl FnMut(&str) -> bool,
) -> Result<(), BrokerOpError> {
    let refuse = |what: &str| {
        Err(BrokerOpError::InvalidCoordinatedOperation {
            reason: format!(
                "{what} is refused for coordinated git: it can make git run another program \
                 or treat a push as an unrecognized command"
            ),
        })
    };
    let end = git_subcommand_index(args).unwrap_or(args.len());
    let maintenance = args
        .get(end)
        .is_some_and(|command| command == "maintenance");
    if maintenance
        && git_scopes::GIT_REPOSITORY_ROUTING_ENV_NAMES
            .iter()
            .any(|name| env_present(name))
    {
        return Err(BrokerOpError::InvalidCoordinatedOperation {
            reason: "coordinated Git maintenance refuses ambient repository-routing overrides"
                .into(),
        });
    }
    let mut index = 0;
    while index < end {
        let arg = args[index].as_str();
        if maintenance
            && ["--git-dir", "--work-tree", "--namespace", "--super-prefix"]
                .iter()
                .any(|option| arg == *option || arg.starts_with(&format!("{option}=")))
        {
            return Err(BrokerOpError::InvalidCoordinatedOperation {
                reason: "coordinated Git maintenance must remain bound to the owning repository; repository-routing options are refused".into(),
            });
        }
        let (key, consumed) = if arg == "-c" || arg == "--config-env" {
            (args.get(index + 1).map(String::as_str).unwrap_or(""), 2)
        } else if let Some(inline) = arg.strip_prefix("--config-env=") {
            (inline, 1)
        } else if let Some(inline) = arg.strip_prefix("-c") {
            (inline, 1)
        } else if arg == "--exec-path" || arg.starts_with("--exec-path=") {
            return refuse("--exec-path");
        } else {
            index += 1;
            continue;
        };
        let key = key.split('=').next().unwrap_or("");
        if config_key_executes_code(key) {
            return refuse(&format!("config key `{key}`"));
        }
        index += consumed;
    }
    Ok(())
}
