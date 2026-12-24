use super::*;

/// Parsed `connect` arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectArgs {
    pub name: String,
    pub from_worktree: bool,
    pub fallback: Option<Fallback>,
}

/// The command to run when `connect` cannot start the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fallback {
    pub command: Vec<String>,
    pub cwd: Option<PathBuf>,
}

/// Find `--fallback ... -- <command...>` without parsing anything else, so a
/// usage error elsewhere on the line still runs the fallback.
pub fn scan_fallback(args: &[String]) -> Option<Fallback> {
    let separator = args.iter().position(|arg| arg == "--")?;
    let options = &args[..separator];
    if !options.iter().any(|arg| arg == "--fallback") {
        return None;
    }
    let command = args[separator + 1..].to_vec();
    if command.is_empty() {
        return None;
    }
    let cwd = options
        .iter()
        .position(|arg| arg == "--fallback-cwd")
        .and_then(|index| options.get(index + 1))
        .map(PathBuf::from);
    Some(Fallback { command, cwd })
}

pub(super) fn entry_name(args: &[String]) -> String {
    let mut words = args.iter().take_while(|arg| *arg != "--");
    let mut name = String::new();
    while let Some(word) = words.next() {
        if word == "--fallback-cwd" {
            words.next();
        } else if !word.starts_with('-') {
            name = word.clone();
            break;
        }
    }
    name
}

/// `connect <name> [--from-worktree] [--fallback-cwd <dir>] [--fallback -- <command...>]`.
pub fn parse_args(args: &[String]) -> Result<ConnectArgs, String> {
    let mut name = None;
    let mut from_worktree = false;
    let mut fallback_requested = false;
    let mut caller_requested = false;
    let mut index = 0;
    while index < args.len() {
        let word = args[index].as_str();
        match word {
            "--from-worktree" => from_worktree = true,
            "--fallback" => fallback_requested = true,
            "--fallback-cwd" => {
                index += 1;
                if args.get(index).is_none() {
                    return Err("--fallback-cwd needs a directory".into());
                }
            }
            // Caller arguments (see `super::caller`).
            "--caller-args" | "--caller-package" => {
                caller_requested = true;
                index += 1;
                if args.get(index).is_none() {
                    return Err(format!("{word} needs a value"));
                }
            }
            "--" => {
                if !fallback_requested && caller_requested {
                    break;
                }
                if !fallback_requested {
                    return Err("`--` is only accepted after --fallback".into());
                }
                if args.len() == index + 1 {
                    return Err("--fallback -- needs a command".into());
                }
                break;
            }
            option if option.starts_with('-') => {
                return Err(format!("unknown option {option}"));
            }
            value => {
                if name.is_some() {
                    return Err(format!("unexpected argument {value}"));
                }
                name = Some(value.to_string());
            }
        }
        index += 1;
    }
    let fallback = scan_fallback(args);
    if fallback_requested && fallback.is_none() {
        return Err("--fallback needs `-- <command...>`".into());
    }
    let Some(name) = name else {
        return Err("connect needs an entry name".into());
    };
    Ok(ConnectArgs {
        name,
        from_worktree,
        fallback,
    })
}
