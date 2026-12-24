//! File arguments of gh commands.

use super::*;

/// The files a `gh` command will read itself, as `(flag, path)` pairs.
///
/// `--body-file` and `--notes-file` read a file in every command that has
/// them; `-F` is that same flag only under the `pr`, `issue` and `release`
/// actions that take a body (see [`gh_short_flag_is_body_file`]). Under
/// `api`, `--input` names a file; under `api` and `workflow`, `-F key=@path`
/// reads one while `-F key=value` does not. `-` means standard input.
///
/// The scan is position-aware: the value of a value-taking flag
/// ([`GH_VALUE_FLAGS`]) is skipped, so `--title -F` names no file, and nothing
/// after `--` is a flag.
pub(super) fn gh_file_arguments(args: &[String]) -> Vec<(String, String)> {
    let subcommand = gh_subcommand(args);
    let command = subcommand.map(|(command, _)| command);
    let api = args.first().is_some_and(|first| first == "api") || command == Some("api");
    let typed_fields = api || command == Some("workflow");
    let short_body_file = !typed_fields && gh_short_flag_is_body_file(subcommand);
    let mut files = Vec::new();
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == "--" {
            break;
        }
        let (flag, inline) = match arg.split_once('=') {
            Some((flag, value)) if flag.starts_with("--") => (flag, Some(value.to_owned())),
            // pflag's attached shorthand, `-Fbody.md` or `-F=body.md`.
            _ if arg.len() > 2 && arg.starts_with("-F") => {
                let value = &arg[2..];
                (
                    "-F",
                    Some(value.strip_prefix('=').unwrap_or(value).to_owned()),
                )
            }
            _ => (arg.as_str(), None),
        };
        let field = match flag {
            "--body-file" | "--notes-file" => false,
            "--input" if api => false,
            "-F" | "--field" if typed_fields => true,
            "-F" if short_body_file => false,
            _ => {
                if inline.is_none() && gh_flag_takes_value(flag, typed_fields, subcommand) {
                    iter.next();
                }
                continue;
            }
        };
        let Some(value) = inline.or_else(|| iter.next().cloned()) else {
            break;
        };
        let path = if field {
            match value.split_once("=@") {
                Some((_, path)) => path.to_owned(),
                None => continue,
            }
        } else {
            value
        };
        if path != "-" {
            files.push((flag.to_owned(), path));
        }
    }
    files
}

/// Refuse a GitHub write whose file argument is missing, a directory or an
/// empty regular file, before anything is journaled. `gh` reads these files
/// itself and exits 1 when one is missing -- the same status it uses after an
/// API error that may follow a partial write -- so the broker cannot tell
/// the two apart afterwards, and such a typo used to be journaled
/// `outcome_unknown` and write-block the repository. Pipes and other special
/// files (process substitution, `/dev/stdin`) are accepted unread.
pub(super) fn validate_gh_file_arguments(args: &[String], cwd: &Path) -> Result<(), BrokerOpError> {
    for (flag, path) in gh_file_arguments(args) {
        let problem = match std::fs::metadata(cwd.join(&path)) {
            Err(error) => Some(format!("cannot be read ({error})")),
            Ok(metadata) if metadata.is_dir() => Some("is a directory".to_owned()),
            Ok(metadata) if metadata.is_file() && metadata.len() == 0 => {
                Some("is empty".to_owned())
            }
            Ok(_) => None,
        };
        if let Some(problem) = problem {
            return Err(BrokerOpError::InvalidCoordinatedOperation {
                reason: format!(
                    "{flag} {path:?} {problem}; nothing was journaled or sent to GitHub. Write the file, then run the same command again"
                ),
            });
        }
    }
    Ok(())
}
