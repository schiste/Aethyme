//! A short, safe name for a process.

/// Programs whose next word is the interesting one.
const MANAGERS: &[&str] = &["pnpm", "npm", "yarn", "bun", "npx", "cargo", "go", "make"];

/// The program and script behind a command line, such as `python named.py`
/// or `pnpm db:scratch`. `None` for a process that only starts another.
/// Anything else on the line is left out: it can hold paths or secrets.
pub(super) fn label(command: &str) -> Option<String> {
    // macOS shows an ended process that nobody has waited for as `(name)`.
    if command.starts_with('(') {
        return None;
    }
    // The process table does not quote, and many paths on a Mac lead through
    // this folder.
    let command = command.replace("/Application Support/", "/Application-Support/");
    let mut words = command.split_whitespace();
    let name = base(words.next()?).trim_start_matches('-');
    let words: Vec<&str> = words.collect();
    let script = || {
        words
            .iter()
            .find(|word| !word.starts_with('-'))
            .map(|word| base(word))
            .filter(|word| is_plain(word))
    };
    let lower = name.to_ascii_lowercase();
    match lower.as_str() {
        "sh" | "bash" | "zsh" | "dash" | "fish" => {
            let inline = words
                .first()
                .is_some_and(|word| word.starts_with('-') && word.ends_with('c'));
            script()
                .filter(|name| !inline && *name != "with-host-capacity.sh")
                .map(str::to_owned)
        }
        "timeout" | "gtimeout" | "nice" | "env" | "time" | "caffeinate" | "uv" | "sudo" => None,
        _ if lower.starts_with("aethyme") => None,
        _ if lower.starts_with("python") => Some(interpreter("python", &words, &script)),
        "node" | "ruby" | "perl" | "deno" => match script() {
            // A tool installed as a script is known by its own name.
            Some(tool) if MANAGERS.contains(&tool.trim_end_matches(".cjs")) => {
                let at = words.iter().position(|word| base(word) == tool)?;
                label(&words[at..].join(" "))
            }
            _ => Some(interpreter(&lower, &words, &script)),
        },
        _ if MANAGERS.contains(&name) => Some(
            words
                .iter()
                .find(|word| !word.starts_with('-') && !matches!(**word, "run" | "exec"))
                .filter(|word| is_plain(word))
                .map_or_else(|| name.to_owned(), |word| format!("{name} {word}")),
        ),
        _ if is_plain(name) => Some(name.to_owned()),
        _ => Some("a program".to_owned()),
    }
}

/// `python -m pytest` is `pytest`; inline code has no name to show.
fn interpreter<'a>(name: &str, words: &[&'a str], script: &dyn Fn() -> Option<&'a str>) -> String {
    for (at, word) in words.iter().enumerate() {
        match *word {
            "-m" => {
                return words
                    .get(at + 1)
                    .filter(|module| is_plain(module))
                    .map_or_else(|| name.to_owned(), |module| (*module).to_owned());
            }
            "-c" | "-e" | "-" | "--eval" => return format!("{name} (inline code)"),
            word if word.starts_with('-') => {}
            _ => break,
        }
    }
    script().map_or_else(|| name.to_owned(), |script| format!("{name} {script}"))
}

fn base(word: &str) -> &str {
    word.rsplit('/').next().unwrap_or(word)
}

/// Looks like a file, target or subcommand name.
fn is_plain(word: &str) -> bool {
    (1..=48).contains(&word.len())
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | ':'))
}
