//! Recognising a command that runs tests or builds.

use crate::primary_checkout::shell_reading::segments;

/// Programs that are a test runner or a build whatever their arguments.
const RUNNERS: &[&str] = &[
    "pytest",
    "vitest",
    "jest",
    "tox",
    "nox",
    "tsc",
    "xcodebuild",
    "webpack",
    "turbo",
    "nx",
    "gradle",
    "gradlew",
    "mvn",
    "bazel",
    "parallel",
];

/// Words that only introduce the command that really runs.
const PREFIXES: &[&str] = &[
    "env",
    "nice",
    "time",
    "timeout",
    "gtimeout",
    "caffeinate",
    "command",
    "exec",
    "nohup",
    "uv",
    "poetry",
    "npx",
    "bunx",
    "run",
    "do",
    "then",
    "else",
    "if",
    "while",
    "!",
    "{",
];

/// Whether any simple command in `command` runs tests or builds outside the
/// host's queue. A script with a neutral name is not recognised; the watcher
/// covers what it starts.
pub(super) fn is_heavy(command: &str) -> bool {
    segments(command, None).iter().any(|segment| {
        let words: Vec<&str> = segment
            .words
            .iter()
            .map(|word| word.as_deref().unwrap_or(""))
            .collect();
        heavy_words(&words)
    })
}

fn heavy_words(words: &[&str]) -> bool {
    let is_prefix = |word: &str| {
        word.is_empty()
            || word.starts_with('-')
            || word.contains('=')
            || PREFIXES.contains(&word)
            // `nice -n 15`, `timeout 10m`
            || word.starts_with(|c: char| c.is_ascii_digit())
    };
    let Some(at) = words.iter().position(|word| !is_prefix(word)) else {
        return false;
    };
    let name = words[at].rsplit('/').next().unwrap_or(words[at]);
    let rest = &words[at + 1..];
    let first = rest.iter().find(|word| !word.starts_with(['-', '+']));
    let first_is = |known: &[&str]| first.is_some_and(|word| known.contains(word));
    match name {
        "bash" | "sh" | "zsh" => {
            let inline = rest
                .iter()
                .position(|word| word.starts_with('-') && word.ends_with('c'));
            inline.map_or_else(
                || first.is_some_and(|script| names_tests(script)),
                |flag| rest.get(flag + 1).is_some_and(|text| is_heavy(text)),
            )
        }
        "cargo" => first_is(&[
            "build", "b", "test", "t", "nextest", "clippy", "check", "c", "doc", "run", "r",
            "bench", "install",
        ]),
        "go" | "swift" => first_is(&["build", "test"]),
        "playwright" => first_is(&["test"]),
        "npm" | "pnpm" | "yarn" | "bun" => rest
            .iter()
            .filter(|word| !word.starts_with('-') && !matches!(**word, "run" | "exec"))
            .take(1)
            .any(|word| {
                RUNNERS.contains(word)
                    || ["test", "build", "typecheck"]
                        .iter()
                        .any(|kind| word.starts_with(kind))
            }),
        "xargs" => runs_in_parallel(rest),
        _ if name.starts_with("python") => match rest.iter().position(|word| *word == "-m") {
            Some(flag) => rest
                .get(flag + 1)
                .is_some_and(|module| matches!(*module, "pytest" | "unittest")),
            None => first.is_some_and(|script| names_tests(script)),
        },
        _ => RUNNERS.contains(&name) || names_tests(name),
    }
}

/// A script whose own name says it runs tests, such as `control_tests.py`.
fn names_tests(script: &str) -> bool {
    let name = script.rsplit('/').next().unwrap_or(script);
    let (stem, extension) = name.rsplit_once('.').unwrap_or((name, ""));
    matches!(extension, "py" | "sh" | "js" | "ts" | "mjs")
        && stem
            .split(['_', '-', '.'])
            .any(|part| matches!(part, "test" | "tests"))
}

/// `xargs -P 4`, `-P4` or `--max-procs=4`, more than one at a time.
fn runs_in_parallel(words: &[&str]) -> bool {
    words.iter().enumerate().any(|(at, word)| {
        let count = word
            .strip_prefix("--max-procs=")
            .or_else(|| word.strip_prefix("-P").filter(|count| !count.is_empty()))
            .or_else(|| {
                (*word == "-P")
                    .then(|| words.get(at + 1).copied())
                    .flatten()
            });
        count.is_some_and(|count| count != "1")
    })
}
