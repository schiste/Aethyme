//! Finding the endpoint of a `gh api` call.

use super::*;

pub(super) fn gh_api_endpoint(args: &[String]) -> Result<Option<&str>, GithubTargetError> {
    if args.first().map(String::as_str) != Some("api") {
        return Ok(None);
    }
    let mut index = 1;
    while index < args.len() {
        let argument = args[index].as_str();
        if argument == "--" {
            return Ok(args.get(index + 1).map(String::as_str));
        }
        if !argument.starts_with('-') || argument == "-" {
            return Ok(Some(argument));
        }
        let option = argument.split('=').next().unwrap_or(argument);
        if api_option_takes_value(option) {
            if argument.contains('=') || short_option_has_attached_value(argument) {
                index += 1;
            } else {
                index += 2;
            }
            continue;
        }
        if api_option_is_flag(option) {
            index += 1;
            continue;
        }
        return Err(GithubTargetError::UnsupportedApiOption {
            option: option.into(),
        });
    }
    Ok(None)
}

fn api_option_takes_value(option: &str) -> bool {
    matches!(
        option,
        "--cache"
            | "--field"
            | "--header"
            | "--input"
            | "--jq"
            | "--method"
            | "--preview"
            | "--raw-field"
            | "--template"
            | "-F"
            | "-H"
            | "-X"
            | "-f"
            | "-p"
            | "-q"
            | "-t"
    )
}

fn short_option_has_attached_value(argument: &str) -> bool {
    ["-F", "-H", "-X", "-f", "-p", "-q", "-t"]
        .iter()
        .any(|option| argument.starts_with(option) && argument.len() > option.len())
}

fn api_option_is_flag(option: &str) -> bool {
    matches!(
        option,
        "--allow-escape-sequences"
            | "--help"
            | "--include"
            | "--paginate"
            | "--silent"
            | "--slurp"
            | "--verbose"
            | "-i"
    )
}
