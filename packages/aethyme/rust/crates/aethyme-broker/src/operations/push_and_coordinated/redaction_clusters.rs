//! Bundled short flags of gh commands: `-if token=x` is `-i -f token=x`.

/// The command and subcommand of `args`, past a leading repository flag.
fn command_words(args: &[String]) -> (&str, &str) {
    let mut words = Vec::with_capacity(2);
    let mut index = 0;
    while let Some(arg) = args.get(index).filter(|_| words.len() < 2) {
        if arg == "-R" || arg == "--repo" {
            index += 1;
        } else if !arg.starts_with('-') {
            words.push(arg.as_str());
        }
        index += 1;
    }
    (
        words.first().copied().unwrap_or_default(),
        words.get(1).copied().unwrap_or_default(),
    )
}

/// Whether `args` is a `gh api` call, whose `-H` is a header. Under
/// `gh pr create` the same flag names the head branch.
pub(super) fn is_api(args: &[String]) -> bool {
    command_words(args).0 == "api"
}

/// The short flags that take no value under the command of `args`, among
/// those that can be bundled before one carrying text.
fn switches(args: &[String]) -> &'static str {
    match command_words(args) {
        ("api", _) => "i",
        ("pr", "create") => "defw",
        ("pr", "merge") => "dmrs",
        ("pr", "review") => "acr",
        ("pr" | "issue", "comment") | ("issue", "create") => "ew",
        ("release", "create") => "dp",
        ("gist", "create") => "pw",
        _ => "",
    }
}

/// `arg` split after its leading switches: `-if` is `("-i", "-f")`, and a
/// flag that is only switches leaves nothing. `None` when it starts with none.
pub(super) fn leading_switches(args: &[String], arg: &str) -> Option<(String, String)> {
    let letters = arg
        .strip_prefix('-')
        .filter(|rest| !rest.starts_with('-'))?;
    let rest = letters.trim_start_matches(|letter| switches(args).contains(letter));
    if rest.len() == letters.len() {
        return None;
    }
    let taken = format!("-{}", &letters[..letters.len() - rest.len()]);
    let left = if rest.is_empty() {
        String::new()
    } else {
        format!("-{rest}")
    };
    Some((taken, left))
}
