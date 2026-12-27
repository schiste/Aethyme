//! Redacting the values of gh commands that long flags do not cover.

/// Flags of `gh secret set` and `gh variable set` whose value says where the
/// setting goes, not what it is.
const SETTING_TARGET_FLAGS: &[&str] = &[
    "-R",
    "--repo",
    "-e",
    "--env",
    "-o",
    "--org",
    "-a",
    "--app",
    "-v",
    "--visibility",
    "-r",
    "--repos",
];

/// Their flags that take no value.
const SETTING_SWITCHES: &[&str] = &["-u", "--user", "--no-store", "--no-repos-selected"];

/// The journaled arguments of `gh secret set` and `gh variable set`, or `None`
/// for any other command. Only the setting's name, its target and the flag
/// names are kept: whatever is not recognised may be the value.
pub(super) fn redacted_setting(args: &[String]) -> Option<Vec<String>> {
    let command = args.first()?;
    if !matches!(command.as_str(), "secret" | "variable") {
        return None;
    }
    let set = args.iter().position(|arg| arg == "set")?;
    let mut redacted = Vec::with_capacity(args.len());
    let mut named = false;
    let mut index = 0;
    while let Some(arg) = args.get(index) {
        index += 1;
        if SETTING_SWITCHES.contains(&arg.as_str()) {
            redacted.push(arg.clone());
        } else if arg.len() > 1 && arg.starts_with('-') {
            let (flag, attached) = split_flag(arg);
            let keep = SETTING_TARGET_FLAGS.contains(&flag);
            if attached.is_empty() {
                redacted.push(arg.clone());
                if let Some(value) = args.get(index) {
                    redacted.push(if keep { value.as_str() } else { "[REDACTED]" }.to_string());
                    index += 1;
                }
            } else if keep {
                redacted.push(arg.clone());
            } else {
                redacted.push(hidden_value(flag, attached));
            }
        } else if index <= set + 1 {
            redacted.push(arg.clone());
        } else if named {
            redacted.push("[REDACTED]".into());
        } else {
            named = true;
            redacted.push(arg.clone());
        }
    }
    Some(redacted)
}

/// The short flag of `arg` that carries text, and whatever is attached to it:
/// `-b text`, `-btext`, `-b=text`. `-n` and `-d` are switches under most
/// commands, so they count only where they take text.
pub(super) fn short_text_flag<'a>(args: &[String], arg: &'a str) -> Option<(&'a str, &'a str)> {
    if arg.starts_with("--") {
        return None;
    }
    let (flag, attached) = split_flag(arg);
    let command = args.first().map(String::as_str);
    let writes = matches!(args.get(1).map(String::as_str), Some("create" | "edit"));
    let carries_text = match flag {
        "-b" | "-t" => true,
        "-f" | "-F" | "-m" => !attached.is_empty(),
        "-n" => writes && command == Some("release"),
        "-d" => writes && matches!(command, Some("label" | "repo" | "gist" | "project")),
        _ => false,
    };
    carries_text.then_some((flag, attached))
}

/// `flag` with its attached value hidden, keeping a separating `=`.
pub(super) fn hidden_value(flag: &str, attached: &str) -> String {
    let separator = if attached.starts_with('=') { "=" } else { "" };
    format!("{flag}{separator}[REDACTED]")
}

/// A flag and the value attached to it, which is empty when there is none.
fn split_flag(arg: &str) -> (&str, &str) {
    if arg.starts_with("--") {
        return arg.split_at(arg.find('=').unwrap_or(arg.len()));
    }
    let end = arg.char_indices().nth(2).map_or(arg.len(), |(end, _)| end);
    arg.split_at(end)
}
