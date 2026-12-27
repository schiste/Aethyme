//! Parsing a `repo` subcommand's arguments.

use super::*;

/// Click-style parse: `flag_names` are boolean switches, `option_names`
/// take a value (`--opt value` or `--opt=value`), anything else starting
/// with `--` is unknown. Options may appear before or after positionals.
pub(in crate::repo_cli) fn parse_args(
    rest: &[String],
    flag_names: &[&str],
    option_names: &[&str],
) -> Result<ParsedArgs, String> {
    let mut parsed = ParsedArgs {
        positionals: Vec::new(),
        flags: Vec::new(),
        options: Vec::new(),
    };
    let mut i = 0usize;
    while i < rest.len() {
        let arg = &rest[i];
        if let Some(body) = arg.strip_prefix("--") {
            let (name, inline_value) = match body.split_once('=') {
                Some((name, value)) => (name, Some(value.to_string())),
                None => (body, None),
            };
            let dashed = format!("--{name}");
            if flag_names.contains(&dashed.as_str()) {
                if inline_value.is_some() {
                    return Err(format!("Option '{dashed}' does not take a value."));
                }
                parsed.flags.push(dashed);
                i += 1;
            } else if option_names.contains(&dashed.as_str()) {
                let value = match inline_value {
                    Some(value) => value,
                    None => {
                        let Some(value) = rest.get(i + 1) else {
                            return Err(format!("Option '{dashed}' requires an argument."));
                        };
                        i += 1;
                        value.clone()
                    }
                };
                parsed.options.push((dashed, value));
                i += 1;
            } else {
                return Err(format!("No such option: {arg}"));
            }
        } else {
            parsed.positionals.push(arg.clone());
            i += 1;
        }
    }
    Ok(parsed)
}

impl ParsedArgs {
    pub(in crate::repo_cli) fn has_flag(&self, name: &str) -> bool {
        self.flags.iter().any(|f| f == name)
    }

    pub(in crate::repo_cli) fn option_values(&self, name: &str) -> Vec<&str> {
        self.options
            .iter()
            .filter(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
            .collect()
    }

    pub(in crate::repo_cli) fn last_option(&self, name: &str) -> Option<&str> {
        self.option_values(name).last().copied()
    }
}
